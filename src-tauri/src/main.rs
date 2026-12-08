#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const GAME_STUB_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/game_stub.exe"));

const CANDIDATE_PORTS: [u16; 5] = [9222, 9223, 9229, 9333, 9444];
const CREATE_NO_WINDOW: u32 = 0x08000000;
const DETACHED_PROCESS: u32 = 0x00000008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x01000000;

struct AppState {
    dummy_proc: Mutex<Option<Child>>,
    dummy_dir: Mutex<Option<PathBuf>>,
    active_port: Mutex<u16>,
    is_running: Mutex<bool>,
    run_generation: Mutex<u64>,
    github_etag: Mutex<Option<String>>,
    github_cached_json: Mutex<Option<Value>>,
}

#[derive(Serialize)]
struct ConnectionStatus {
    connected: bool,
    port: u16,
}

#[derive(Clone, Serialize, Deserialize)]
struct StudioEvent {
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    quests: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<Value>,
    #[serde(rename = "questId", skip_serializing_if = "Option::is_none")]
    quest_id: Option<String>,
    #[serde(rename = "appId", skip_serializing_if = "Option::is_none")]
    app_id: Option<String>,
    #[serde(rename = "appName", skip_serializing_if = "Option::is_none")]
    app_name: Option<String>,
    #[serde(rename = "exePath", skip_serializing_if = "Option::is_none")]
    exe_path: Option<String>,
    #[serde(rename = "procStatus", skip_serializing_if = "Option::is_none")]
    proc_status: Option<String>,
    #[serde(rename = "secondsDone", skip_serializing_if = "Option::is_none")]
    seconds_done: Option<f64>,
    #[serde(rename = "remainingCount", skip_serializing_if = "Option::is_none")]
    remaining_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enrolled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claimed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    running: Option<bool>,
    #[serde(rename = "stateLabel", skip_serializing_if = "Option::is_none")]
    state_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    connected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log: Option<String>,
}

const SCRIPT_READ_QUESTS: &str = r#"
(() => {
    try {
        if (typeof webpackChunkdiscord_app === "undefined") {
            return JSON.stringify({ ok: false, loading: true, error: "Discord webpack still loading" });
        }
        delete window.$;
        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
        webpackChunkdiscord_app.pop();

        let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
        if (!QuestsStore || !QuestsStore.quests) {
            return JSON.stringify({ ok: false, loading: true, error: "QuestsStore still loading" });
        }

        const supportedTasks = ["WATCH_VIDEO", "WATCH_VIDEO_ON_MOBILE", "PLAY_ON_DESKTOP", "STREAM_ON_DESKTOP", "PLAY_ACTIVITY"];
        const now = Date.now();
        const list = [];

        for (const q of QuestsStore.quests.values()) {
            const taskConfig = q.config?.taskConfig ?? q.config?.taskConfigV2;
            if (!taskConfig?.tasks) continue;
            const taskType = supportedTasks.find(t => taskConfig.tasks[t] != null);
            if (!taskType) continue;

            const taskData = taskConfig.tasks[taskType];
            const appId = String(q.config?.application?.id ?? taskData.applications?.[0]?.id ?? "");
            const appName = q.config?.application?.name ?? q.config?.messages?.questName ?? "Game";
            const rewardObj = q.config?.rewardsConfig?.rewards?.[0] ?? q.config?.rewards?.[0];
            const rewardName = rewardObj?.messages?.name ?? rewardObj?.messages?.nameWithArticle ?? "Discord Reward";
            const description = q.config?.messages?.questDescription ?? q.config?.messages?.taskDescription ?? "";
            const secondsNeeded = Number(taskData.target ?? 0);

            // Read progress across all Discord schema versions (v1 streamProgressSeconds + v2 progress map)
            let secondsDone = Number(q.userStatus?.progress?.[taskType]?.value ?? 0);
            if (secondsDone === 0 && q.userStatus?.progress) {
                const firstProg = Object.values(q.userStatus.progress)[0];
                if (firstProg && typeof firstProg.value === "number") {
                    secondsDone = Number(firstProg.value);
                }
            }
            if (secondsDone === 0 && typeof q.userStatus?.streamProgressSeconds === "number") {
                secondsDone = Number(q.userStatus.streamProgressSeconds);
            }

            const expiresMs = new Date(q.config?.expiresAt).getTime();
            const expired = expiresMs <= now;
            const enrolled = Boolean(q.userStatus?.enrolledAt);
            const completed = Boolean(q.userStatus?.completedAt) || (secondsNeeded > 0 && secondsDone >= secondsNeeded);
            const claimed = Boolean(q.userStatus?.claimedAt);

            let expiresLabel = "";
            try {
                expiresLabel = new Date(expiresMs).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
            } catch (_) {}

            list.push({
                id: String(q.id),
                questName: q.config?.messages?.questName ?? appName,
                appId,
                appName,
                rewardName,
                description,
                taskType,
                secondsNeeded,
                secondsDone,
                enrolled,
                completed,
                claimed,
                expired,
                expiresLabel,
                isRunning: false
            });
        }

        let currentUser = null;
        for (const modWrap of Object.values(wpRequire.c)) {
            try {
                const ex = modWrap?.exports;
                if (!ex) continue;
                for (const cand of [ex.default, ex.A, ex.Z, ex.Ay, ex]) {
                    if (cand && typeof cand.getCurrentUser === "function" && typeof cand.getUser === "function") {
                        const u = cand.getCurrentUser();
                        if (u && (u.username || u.globalName)) {
                            currentUser = u;
                            break;
                        }
                    }
                }
                if (currentUser) break;
            } catch (_) {}
        }
        if (!currentUser) {
            for (const modWrap of Object.values(wpRequire.c)) {
                try {
                    const ex = modWrap?.exports;
                    if (!ex) continue;
                    for (const cand of [ex.default, ex.A, ex.Z, ex.Ay, ex]) {
                        if (cand && typeof cand.getCurrentUser === "function") {
                            const u = cand.getCurrentUser();
                            if (u && u.id && (u.username || u.globalName)) {
                                currentUser = u;
                                break;
                            }
                        }
                    }
                    if (currentUser) break;
                } catch (_) {}
            }
        }
        const userInfo = currentUser ? {
            username: currentUser.globalName || currentUser.username || "",
            handle: currentUser.username || "",
            id: String(currentUser.id || ""),
            avatar: currentUser.avatar ? String(currentUser.avatar) : ""
        } : null;

        return JSON.stringify({ ok: true, quests: list, user: userInfo });
    } catch (e) {
        return JSON.stringify({ ok: false, loading: true, error: e?.message || String(e) });
    }
})()
"#;

const SCRIPT_CLAIM_HELPER: &str = r#"
window.__studioClaimQuest = async (q, api, wpRequire) => {
    const qId = String(q.id);
    let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
    let FluxDispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue)?.exports?.h;

    if (QuestsStore?.getQuest(qId)?.userStatus?.claimedAt) {
        return { ok: true, method: "already_claimed" };
    }

    const rewards = q.config?.rewardsConfig?.rewards ?? q.config?.rewards ?? [];
    const platforms = rewards[0]?.platforms ?? q.config?.rewardsConfig?.platforms ?? [0];
    const plat = Array.isArray(platforms) && platforms.length > 0 ? platforms[0] : 0;

    const bodies = [
        { platform: plat, location: 11 },
        { platform: 0, location: 11 },
        { platform: 0, location: 1 },
        { platform: 0 }
    ];

    let lastErr = "";
    for (const body of bodies) {
        try {
            const res = await api.post({
                url: `/quests/${qId}/claim-reward`,
                body
            });
            if (res?.body?.user_status && FluxDispatcher) {
                FluxDispatcher.dispatch({
                    type: "QUESTS_USER_STATUS_UPDATE",
                    user_status: res.body.user_status
                });
            }
            await new Promise(r => setTimeout(r, 400));
            const updated = QuestsStore?.getQuest(qId);
            if (res?.body?.user_status?.claimed_at || updated?.userStatus?.claimedAt) {
                return { ok: true, method: "api" };
            }
        } catch (e) {
            lastErr = e?.body?.message || e?.message || String(e);
        }
    }

    try {
        if (FluxDispatcher) {
            FluxDispatcher.dispatch({ type: "QUESTS_SELECT_QUEST", questId: qId });
        }
        window.location.hash = `#/quests/${qId}`;
    } catch (_) {}

    return { ok: false, reason: lastErr || "Interactive confirmation required in Discord" };
};
"#;

const SCRIPT_CLAIM_QUESTS: &str = r#"
(async (targetId) => {
    try {
        delete window.$;
        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
        webpackChunkdiscord_app.pop();

        let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
        let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get)?.exports?.Bo;
        if (!QuestsStore || !api) return JSON.stringify({ ok: false, message: "Modules not ready" });

        const targets = [...QuestsStore.quests.values()].filter(q => {
            if (targetId && String(q.id) !== String(targetId)) return false;
            return q.userStatus?.completedAt && !q.userStatus?.claimedAt;
        });

        if (targets.length === 0) {
            return JSON.stringify({ ok: true, claimedIds: [], message: "No unclaimed completed quests found." });
        }

        let claimedIds = [];
        let openedDetails = [];
        for (const q of targets) {
            const res = await window.__studioClaimQuest(q, api, wpRequire);
            if (res.ok) {
                claimedIds.push(String(q.id));
            } else {
                const name = q.config?.messages?.questName || String(q.id);
                openedDetails.push(`${name} (${res.reason})`);
            }
        }

        const msg = claimedIds.length > 0
            ? `Verified & claimed ${claimedIds.length} reward(s)!`
            : `Opened in Discord to complete claim: ${openedDetails.join("; ")}`;
        return JSON.stringify({ ok: claimedIds.length > 0, claimedIds, message: msg });
    } catch (e) {
        return JSON.stringify({ ok: false, message: e?.message || String(e) });
    }
})
"#;

fn build_runner_js(target_quest_id: Option<&str>, auto_claim: bool) -> String {
    let target_lit = match target_quest_id {
        Some(id) => format!("\"{}\"", id.replace('"', "")),
        None => "null".to_string(),
    };
    let claim_lit = if auto_claim { "true" } else { "false" };

    format!(
        r#"
{SCRIPT_CLAIM_HELPER}
(async () => {{
    const TARGET_ID = {target_lit};
    const AUTO_CLAIM = {claim_lit};

    // Always clear stale event queue before starting so old Stop events never replay!
    window.__studioEventQueue = [];
    const emitStudio = (payload) => {{
        if (!Array.isArray(window.__studioEventQueue)) window.__studioEventQueue = [];
        window.__studioEventQueue.push(payload);
    }};

    if (typeof window.__stopStudioRunner === "function") {{
        try {{ window.__stopStudioRunner(); }} catch (_) {{}}
    }}
    const RUN_TOKEN = String(Date.now()) + "_" + String(Math.random());
    window.__studioRunToken = RUN_TOKEN;
    window.__studioRunnerActive = true;
    window.__studioCancelled = false;
    window.__studioActiveCleanup = null;

    window.__stopStudioRunner = () => {{
        window.__studioCancelled = true;
        if (window.__studioRunToken === RUN_TOKEN) {{ window.__studioRunnerActive = false; }}
        if (typeof window.__studioActiveCleanup === "function") {{
            try {{ window.__studioActiveCleanup(); }} catch (_) {{}}
            window.__studioActiveCleanup = null;
        }}
        window.__studioEventQueue = [];
    }};

    try {{
        delete window.$;
        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {{}}, r => r]);
        webpackChunkdiscord_app.pop();

        let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
        let RunningGameStore = Object.values(wpRequire.c).find(x => x?.exports?.Ay?.getRunningGames)?.exports?.Ay;
        let ChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getAllThreadsForParent)?.exports?.A;
        let GuildChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getSFWDefaultChannel)?.exports?.A;
        let ApplicationStreamingStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getStreamerActiveStreamMetadata)?.exports?.A;
        let FluxDispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue)?.exports?.h;
        let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get)?.exports?.Bo;

        if (!QuestsStore || !FluxDispatcher || !api) {{
            if (window.__studioRunToken === RUN_TOKEN) {{ window.__studioRunnerActive = false; }}
            emitStudio({{ kind: "STATE", running: false, stateLabel: "Error", remainingCount: 0, detail: "Discord modules not ready. Wait 3 seconds and try again.", log: "Discord modules not ready yet." }});
            return;
        }}

        const supportedTasks = ["WATCH_VIDEO", "WATCH_VIDEO_ON_MOBILE", "PLAY_ON_DESKTOP", "STREAM_ON_DESKTOP", "PLAY_ACTIVITY"];
        const isVideoQuestObj = (q) => {{
            const tc = q.config?.taskConfig ?? q.config?.taskConfigV2;
            return tc?.tasks?.WATCH_VIDEO != null || tc?.tasks?.WATCH_VIDEO_ON_MOBILE != null;
        }};
        const queue = [...QuestsStore.quests.values()].filter(q => {{
            if (TARGET_ID && String(q.id) !== TARGET_ID) return false;
            if (!TARGET_ID && !q.userStatus?.enrolledAt && !isVideoQuestObj(q)) return false;
            if (q.userStatus?.completedAt) return false;
            if (new Date(q.config.expiresAt).getTime() <= Date.now()) return false;
            const tc = q.config.taskConfig ?? q.config.taskConfigV2;
            return supportedTasks.some(t => tc?.tasks?.[t] != null);
        }});

        if (queue.length === 0) {{
            if (window.__studioRunToken === RUN_TOKEN) {{ window.__studioRunnerActive = false; }}
            emitStudio({{ kind: "STATE", running: false, stateLabel: "Idle", remainingCount: 0, detail: "No runnable quests in queue. Accept a game/stream quest in Discord first.", log: "No eligible quests found." }});
            return;
        }}

        emitStudio({{ kind: "STATE", running: true, stateLabel: "Running", remainingCount: queue.length, detail: `Queued ${{queue.length}} quest(s)...`, log: `Queued ${{queue.length}} quest(s).` }});

        const claimReward = async (questObj, questName) => {{
            if (!AUTO_CLAIM) return;
            try {{
                const liveQ = QuestsStore.getQuest(questObj.id) || questObj;
                const res = await window.__studioClaimQuest(liveQ, api, wpRequire);
                if (res.ok) {{
                    emitStudio({{ kind: "PROGRESS", questId: String(questObj.id), completed: true, claimed: true, log: `Claimed reward for: ${{questName}}` }});
                }} else {{
                    emitStudio({{ kind: "PROGRESS", questId: String(questObj.id), completed: true, claimed: false, log: `Completed ${{questName}} — opened in Discord (${{res.reason}}).` }});
                }}
            }} catch (_) {{
                emitStudio({{ kind: "PROGRESS", questId: String(questObj.id), completed: true, claimed: false, log: `Completed ${{questName}} (claim manually in Discord).` }});
            }}
        }};

        for (let idx = 0; idx < queue.length; idx++) {{
            if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) break;

            const quest = queue[idx];
            const remainingCount = queue.length - idx;
            const questId = String(quest.id);
            const questName = quest.config.messages.questName;
            const tc = quest.config.taskConfig ?? quest.config.taskConfigV2;
            const taskType = supportedTasks.find(t => tc.tasks[t] != null);
            const taskData = tc.tasks[taskType];
            const appId = String(quest.config.application?.id ?? taskData.applications?.[0]?.id ?? "");
            const appName = quest.config.application?.name ?? questName;
            const secondsNeeded = Number(taskData.target);

            const readQuestSeconds = (st) => {{
                if (!st) return 0;
                let v = Number(st.progress?.[taskType]?.value ?? 0);
                if (v === 0 && st.progress) {{
                    const first = Object.values(st.progress)[0];
                    if (first && typeof first.value === "number") v = Number(first.value);
                }}
                if (v === 0 && typeof st.streamProgressSeconds === "number") {{
                    v = Number(st.streamProgressSeconds);
                }}
                return v;
            }};

            let secondsDone = readQuestSeconds(quest.userStatus);

            emitStudio({{
                kind: "PROGRESS",
                questId,
                secondsDone,
                remainingCount,
                completed: false,
                detail: secondsDone > 0
                    ? `Resuming ${{questName}} from ${{secondsDone}}s / ${{secondsNeeded}}s...`
                    : `Starting quest ${{idx + 1}} of ${{queue.length}}: ${{questName}}...`
            }});

            try {{
                if (taskType === "PLAY_ON_DESKTOP") {{
                    window.__nativeGamePid = null;
                    window.__nativeGameExe = null;
                    emitStudio({{
                        kind: "SPAWN_NATIVE_GAME",
                        questId,
                        appId,
                        appName,
                        secondsDone,
                        log: `Starting native Win32 process for ${{appName}} (ID: ${{appId}})...`
                    }});

                    for (let w = 0; w < 24; w++) {{
                        if (window.__nativeGamePid || window.__studioCancelled) break;
                        await new Promise(r => setTimeout(r, 500));
                    }}

                    if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) break;

                    let restoreGameStore = null;
                    if (RunningGameStore && typeof DiscordNative !== "undefined") {{
                        try {{
                            let exeName = window.__nativeGameExe || `${{appName.replace(/[\/\\:*?"<>|]/g, "")}}.exe`;
                            try {{
                                const pubRes = await api.get({{ url: `/applications/public?application_ids=${{appId}}` }});
                                const winExe = pubRes?.body?.[0]?.executables?.find(x => x.os === "win32" && !x.is_launcher)?.name
                                    ?? pubRes?.body?.[0]?.executables?.find(x => x.os === "win32")?.name;
                                if (winExe) exeName = winExe.replace(/^>/, "").trim();
                            }} catch (_) {{}}

                            const realPid = Number(window.__nativeGamePid) || (Math.floor(Math.random() * 20000) + 4000);
                            const fakeGame = {{
                                cmdLine: `C:\\Program Files\\${{appName}}\\${{exeName}}`,
                                exeName,
                                exePath: `c:/program files/${{appName.toLowerCase()}}/${{exeName}}`,
                                hidden: false,
                                isLauncher: false,
                                id: appId,
                                name: appName,
                                pid: realPid,
                                pidPath: [realPid],
                                processName: appName,
                                start: Date.now(),
                            }};
                            const prevGames = RunningGameStore.getRunningGames();
                            const nextGames = [...prevGames.filter(g => String(g.id) !== appId), fakeGame];
                            const origGetRunning = RunningGameStore.getRunningGames;
                            const origGetForPid = RunningGameStore.getGameForPID;
                            RunningGameStore.getRunningGames = () => nextGames;
                            RunningGameStore.getGameForPID = (p) => nextGames.find(x => x.pid === p);
                            FluxDispatcher.dispatch({{
                                type: "RUNNING_GAMES_CHANGE",
                                removed: [],
                                added: [fakeGame],
                                games: nextGames
                            }});
                            restoreGameStore = () => {{
                                RunningGameStore.getRunningGames = origGetRunning;
                                RunningGameStore.getGameForPID = origGetForPid;
                                FluxDispatcher.dispatch({{
                                    type: "RUNNING_GAMES_CHANGE",
                                    removed: [fakeGame],
                                    added: [],
                                    games: prevGames
                                }});
                            }};
                        }} catch (_) {{}}
                    }}

                    await new Promise((resolve) => {{
                        let done = false;
                        const cleanup = () => {{
                            if (done) return;
                            done = true;
                            clearInterval(checkTimer);
                            FluxDispatcher.unsubscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHb);
                            FluxDispatcher.unsubscribe("QUESTS_USER_STATUS_UPDATE", onStatus);
                            if (restoreGameStore) {{
                                try {{ restoreGameStore(); }} catch (_) {{}}
                            }}
                            window.__studioActiveCleanup = null;
                            resolve();
                        }};
                        window.__studioActiveCleanup = cleanup;

                        const syncFromDiscord = (statusObj) => {{
                            if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) {{ cleanup(); return; }}
                            const live = QuestsStore.getQuest(quest.id);
                            const serverVal = Math.max(readQuestSeconds(statusObj), readQuestSeconds(live?.userStatus));
                            if (serverVal > secondsDone) {{
                                secondsDone = serverVal;
                            }}
                            const isDone = secondsDone >= secondsNeeded || Boolean(live?.userStatus?.completedAt);
                            emitStudio({{
                                kind: "PROGRESS",
                                questId,
                                secondsDone: isDone ? secondsNeeded : secondsDone,
                                remainingCount,
                                completed: isDone,
                                detail: isDone
                                    ? `Completed ${{questName}}!`
                                    : `Playing ${{appName}} • Server synced: ${{secondsDone}}s / ${{secondsNeeded}}s`
                            }});
                            if (isDone) {{
                                cleanup();
                            }}
                        }};

                        const onHb = (d) => {{
                            const hbId = d?.questId ?? d?.quest_id ?? d?.userStatus?.quest_id ?? d?.userStatus?.questId;
                            if (hbId && String(hbId) !== questId) return;
                            syncFromDiscord(d?.userStatus);
                        }};
                        const onStatus = (d) => {{
                            const st = d?.user_status ?? d?.userStatus;
                            const stId = st?.quest_id ?? st?.questId ?? d?.questId;
                            if (stId && String(stId) !== questId) return;
                            syncFromDiscord(st);
                        }};
                        FluxDispatcher.subscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHb);
                        FluxDispatcher.subscribe("QUESTS_USER_STATUS_UPDATE", onStatus);

                        const checkTimer = setInterval(() => syncFromDiscord(null), 2000);
                    }});

                    emitStudio({{ kind: "STOP_NATIVE_GAME", questId, log: `Stopped native process for ${{appName}}.` }});
                    if (!window.__studioCancelled && window.__studioRunToken === RUN_TOKEN) {{
                        await claimReward(quest, questName);
                    }}

                }} else if (taskType === "STREAM_ON_DESKTOP") {{
                    let restoreStreamStore = null;
                    if (ApplicationStreamingStore) {{
                        try {{
                            const realFn = ApplicationStreamingStore.getStreamerActiveStreamMetadata;
                            ApplicationStreamingStore.getStreamerActiveStreamMetadata = () => ({{
                                id: appId,
                                pid: Math.floor(Math.random() * 20000) + 4000,
                                sourceName: null
                            }});
                            restoreStreamStore = () => {{
                                ApplicationStreamingStore.getStreamerActiveStreamMetadata = realFn;
                            }};
                        }} catch (_) {{}}
                    }}

                    await new Promise((resolve) => {{
                        let done = false;
                        const cleanup = () => {{
                            if (done) return;
                            done = true;
                            clearInterval(checkTimer);
                            FluxDispatcher.unsubscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHb);
                            FluxDispatcher.unsubscribe("QUESTS_USER_STATUS_UPDATE", onStatus);
                            if (restoreStreamStore) {{
                                try {{ restoreStreamStore(); }} catch (_) {{}}
                            }}
                            window.__studioActiveCleanup = null;
                            resolve();
                        }};
                        window.__studioActiveCleanup = cleanup;

                        const syncFromDiscord = (statusObj) => {{
                            if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) {{ cleanup(); return; }}
                            const live = QuestsStore.getQuest(quest.id);
                            const serverVal = Math.max(readQuestSeconds(statusObj), readQuestSeconds(live?.userStatus));
                            if (serverVal > secondsDone) {{
                                secondsDone = serverVal;
                            }}
                            const isDone = secondsDone >= secondsNeeded || Boolean(live?.userStatus?.completedAt);
                            emitStudio({{
                                kind: "PROGRESS",
                                questId,
                                secondsDone: isDone ? secondsNeeded : secondsDone,
                                remainingCount,
                                completed: isDone,
                                detail: isDone
                                    ? `Completed ${{questName}}!`
                                    : `Streaming ${{appName}} • Server synced: ${{secondsDone}}s / ${{secondsNeeded}}s`
                            }});
                            if (isDone) {{
                                cleanup();
                            }}
                        }};

                        const onHb = (d) => {{
                            const hbId = d?.questId ?? d?.quest_id ?? d?.userStatus?.quest_id ?? d?.userStatus?.questId;
                            if (hbId && String(hbId) !== questId) return;
                            syncFromDiscord(d?.userStatus);
                        }};
                        const onStatus = (d) => {{
                            const st = d?.user_status ?? d?.userStatus;
                            const stId = st?.quest_id ?? st?.questId ?? d?.questId;
                            if (stId && String(stId) !== questId) return;
                            syncFromDiscord(st);
                        }};
                        FluxDispatcher.subscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHb);
                        FluxDispatcher.subscribe("QUESTS_USER_STATUS_UPDATE", onStatus);

                        const checkTimer = setInterval(() => syncFromDiscord(null), 2000);
                    }});

                    if (!window.__studioCancelled && window.__studioRunToken === RUN_TOKEN) {{
                        await claimReward(quest, questName);
                    }}

                }} else if (taskType === "WATCH_VIDEO" || taskType === "WATCH_VIDEO_ON_MOBILE") {{
                    let enrolledAtMs = quest.userStatus?.enrolledAt ? new Date(quest.userStatus.enrolledAt).getTime() : 0;
                    if (!enrolledAtMs) {{
                        emitStudio({{
                            kind: "PROGRESS",
                            questId,
                            secondsDone,
                            remainingCount,
                            completed: false,
                            detail: `Auto-accepting video quest: ${{questName}}...`,
                            log: `Auto-accepting video quest: ${{questName}}`
                        }});

                        const enrollBodies = [
                            {{ location: 11, is_targeted: false }},
                            {{ location: 11 }},
                            {{ location: 1 }},
                            {{}}
                        ];
                        let enrolledOk = false;
                        let lastEnrollErr = "";
                        for (const body of enrollBodies) {{
                            try {{
                                const eRes = await api.post({{
                                    url: `/quests/${{questId}}/enroll`,
                                    body
                                }});
                                const userStatus = eRes?.body?.user_status ?? eRes?.body;
                                if (userStatus && FluxDispatcher) {{
                                    FluxDispatcher.dispatch({{
                                        type: "QUESTS_USER_STATUS_UPDATE",
                                        user_status: userStatus
                                    }});
                                }}
                                const enrolledIso = userStatus?.enrolled_at || QuestsStore.getQuest(questId)?.userStatus?.enrolledAt;
                                if (enrolledIso) {{
                                    enrolledAtMs = new Date(enrolledIso).getTime();
                                    enrolledOk = true;
                                    break;
                                }}
                            }} catch (err) {{
                                lastEnrollErr = err?.body?.message || err?.message || String(err);
                            }}
                        }}

                        if (!enrolledOk) {{
                            await new Promise(r => setTimeout(r, 400));
                            const liveQ = QuestsStore.getQuest(questId);
                            if (liveQ?.userStatus?.enrolledAt) {{
                                enrolledAtMs = new Date(liveQ.userStatus.enrolledAt).getTime();
                                enrolledOk = true;
                            }} else {{
                                throw new Error(lastEnrollErr || "Could not auto-accept video quest");
                            }}
                        }}

                        emitStudio({{
                            kind: "PROGRESS",
                            questId,
                            secondsDone,
                            remainingCount,
                            enrolled: true,
                            completed: false,
                            detail: `Auto-accepted ${{questName}}. Completing video...`,
                            log: `Auto-accepted video quest: ${{questName}}`
                        }});
                    }}

                    const speed = 7;
                    const maxFuture = 10;
                    const enrolledAt = enrolledAtMs || Date.now();
                    let completed = false;

                    while (!window.__studioCancelled && secondsDone < secondsNeeded) {{
                        const maxAllowed = Math.floor((Date.now() - enrolledAt) / 1000) + maxFuture;
                        const diff = maxAllowed - secondsDone;
                        const timestamp = Math.min(secondsNeeded, secondsDone + speed);

                        if (diff >= speed || timestamp >= secondsNeeded) {{
                            try {{
                                const res = await api.post({{
                                    url: `/quests/${{questId}}/video-progress`,
                                    body: {{ timestamp: Math.min(secondsNeeded, timestamp + Math.random() * 0.5) }}
                                }});
                                if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) break;
                                completed = res.body?.completed_at != null;
                                secondsDone = timestamp;
                                emitStudio({{
                                    kind: "PROGRESS",
                                    questId,
                                    secondsDone,
                                    remainingCount,
                                    completed: completed || secondsDone >= secondsNeeded,
                                    detail: `Watching video • Server verified: ${{secondsDone}}s / ${{secondsNeeded}}s`
                                }});
                            }} catch (_) {{
                                await new Promise(r => setTimeout(r, 3000));
                            }}
                        }}
                        if (secondsDone >= secondsNeeded) break;
                        await new Promise(r => setTimeout(r, 1000));
                    }}

                    if (!window.__studioCancelled) {{
                        if (!completed) {{
                            try {{
                                await api.post({{
                                    url: `/quests/${{questId}}/video-progress`,
                                    body: {{ timestamp: secondsNeeded }}
                                }});
                            }} catch (_) {{}}
                        }}
                        emitStudio({{
                            kind: "PROGRESS",
                            questId,
                            secondsDone: secondsNeeded,
                            remainingCount,
                            completed: true,
                            detail: `Completed video quest: ${{questName}}!`,
                            log: `Completed video quest: ${{questName}}`
                        }});
                        await claimReward(quest, questName);
                    }}

                }} else if (taskType === "PLAY_ACTIVITY") {{
                    const channelId = ChannelStore?.getSortedPrivateChannels?.()[0]?.id ??
                        Object.values(GuildChannelStore?.getAllGuilds?.() || {{}}).find(x => x != null && x.VOCAL?.length > 0)?.VOCAL?.[0]?.channel?.id;
                    const streamKey = `call:${{channelId}}:1`;

                    while (!window.__studioCancelled && secondsDone < secondsNeeded) {{
                        try {{
                            const res = await api.post({{
                                url: `/quests/${{questId}}/heartbeat`,
                                body: {{ stream_key: streamKey, terminal: false }}
                            }});
                            if (window.__studioCancelled || window.__studioRunToken !== RUN_TOKEN) break;
                            secondsDone = Number(res.body?.progress?.PLAY_ACTIVITY?.value ?? secondsDone);
                            const isDone = secondsDone >= secondsNeeded;
                            emitStudio({{
                                kind: "PROGRESS",
                                questId,
                                secondsDone: isDone ? secondsNeeded : secondsDone,
                                remainingCount,
                                completed: isDone,
                                detail: `Activity quest • Server verified: ${{secondsDone}}s / ${{secondsNeeded}}s`
                            }});
                            if (isDone) {{
                                await api.post({{
                                    url: `/quests/${{questId}}/heartbeat`,
                                    body: {{ stream_key: streamKey, terminal: true }}
                                }});
                                break;
                            }}
                        }} catch (_) {{}}
                        await new Promise(r => setTimeout(r, 20000));
                    }}

                    if (!window.__studioCancelled) {{
                        emitStudio({{
                            kind: "PROGRESS",
                            questId,
                            secondsDone: secondsNeeded,
                            remainingCount,
                            completed: true,
                            detail: `Completed activity quest: ${{questName}}!`,
                            log: `Completed activity quest: ${{questName}}`
                        }});
                        await claimReward(quest, questName);
                    }}
                }}
            }} catch (questErr) {{
                emitStudio({{
                    kind: "LOG_ONLY",
                    log: `Quest ${{questName}} error: ${{questErr?.message || questErr}}`
                }});
            }}

            if (!window.__studioCancelled && idx + 1 < queue.length) {{
                await new Promise(r => setTimeout(r, 1500));
            }}
        }}

        if (window.__studioRunToken === RUN_TOKEN) {{ window.__studioRunnerActive = false; }}
        if (!window.__studioCancelled) {{
            emitStudio({{
                kind: "STATE",
                running: false,
                stateLabel: "Completed",
                remainingCount: 0,
                detail: "All accepted quests finished!",
                log: "All accepted quests finished!"
            }});
        }}
    }} catch (fatal) {{
        if (window.__studioRunToken === RUN_TOKEN) {{ window.__studioRunnerActive = false; }}
        emitStudio({{
            kind: "STATE",
            running: false,
            stateLabel: "Error",
            remainingCount: 0,
            detail: "Error running quests. Click Sync and try again.",
            log: fatal?.message || String(fatal)
        }});
    }}
}})();
"#
    )
}

struct DiscordInstall {
    exe_name: &'static str,
    settings_path: PathBuf,
    base_dir: PathBuf,
    direct_exe: Option<PathBuf>,
}

fn find_latest_exe(base_dir: &Path, exe_name: &str) -> Option<PathBuf> {
    if !base_dir.exists() {
        return None;
    }
    let mut app_dirs: Vec<PathBuf> = fs::read_dir(base_dir)
        .ok()?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.starts_with("app-"))
                    .unwrap_or(false)
        })
        .collect();
    app_dirs.sort_by(|a, b| b.cmp(a));
    for dir in app_dirs {
        let candidate = dir.join(exe_name);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    let direct = base_dir.join(exe_name);
    if direct.exists() {
        Some(direct)
    } else {
        None
    }
}

fn detect_discord() -> DiscordInstall {
    let appdata = std::env::var("APPDATA").unwrap_or_default();
    let localappdata = std::env::var("LOCALAPPDATA").unwrap_or_default();

    let variants = [
        ("Discord.exe", "discord", "Discord", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Discord"),
        ("DiscordPTB.exe", "discordptb", "DiscordPTB", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DiscordPTB"),
        ("DiscordCanary.exe", "discordcanary", "DiscordCanary", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DiscordCanary"),
    ];

    for (exe_name, cfg_folder, dir_name, reg_path) in variants {
        let mut base = PathBuf::from(&localappdata).join(dir_name);
        if !base.exists() {
            if let Ok(hkcu) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(reg_path) {
                if let Ok(loc) = hkcu.get_value::<String, _>("InstallLocation") {
                    base = PathBuf::from(loc);
                }
            }
        }
        let direct_exe = find_latest_exe(&base, exe_name);
        if direct_exe.is_some() || base.exists() {
            return DiscordInstall {
                exe_name,
                settings_path: PathBuf::from(&appdata).join(cfg_folder).join("settings.json"),
                base_dir: base,
                direct_exe,
            };
        }
    }

    DiscordInstall {
        exe_name: "Discord.exe",
        settings_path: PathBuf::from(&appdata).join("discord").join("settings.json"),
        base_dir: PathBuf::from(&localappdata).join("Discord"),
        direct_exe: None,
    }
}

fn ensure_devtools_setting(settings_path: &Path) -> bool {
    if let Some(parent) = settings_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut json_obj: Value = fs::read_to_string(settings_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));

    let key = "DANGEROUS_ENABLE_DEVTOOLS_ONLY_ENABLE_IF_YOU_KNOW_WHAT_YOURE_DOING";
    if json_obj.get(key).and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }

    if let Some(map) = json_obj.as_object_mut() {
        map.insert(key.to_string(), Value::Bool(true));
        if let Ok(serialized) = serde_json::to_string_pretty(&json_obj) {
            let _ = fs::write(settings_path, serialized);
        }
    }
    true
}

fn pick_free_port() -> u16 {
    for port in CANDIDATE_PORTS {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
    9222
}

async fn find_ready_discord_ws(preferred_port: u16) -> Option<(u16, String)> {
    let client = reqwest::Client::builder()
        .no_proxy().timeout(Duration::from_secs(2))
        .build()
        .ok()?;

    let mut ports = vec![preferred_port];
    for p in CANDIDATE_PORTS {
        if p != preferred_port {
            ports.push(p);
        }
    }

    for port in ports {
        let url = format!("http://127.0.0.1:{}/json", port);
        if let Ok(resp) = client.get(&url).send().await {
            if let Ok(targets) = resp.json::<Vec<Value>>().await {
                for t in targets {
                    let page_type = t.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    let page_url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    let ws = t.get("webSocketDebuggerUrl").and_then(|v| v.as_str());
                    if page_type == "page" && page_url.contains("discord.com") {
                        if let Some(ws_url) = ws {
                            return Some((port, ws_url.to_string()));
                        }
                    }
                }
            }
        }
    }
    None
}

fn cleanup_dummy(state: &State<'_, AppState>) {
    if let Ok(mut guard) = state.dummy_proc.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    if let Ok(mut dir_guard) = state.dummy_dir.lock() {
        if let Some(dir) = dir_guard.take() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn pick_win32_exe_from_app_obj(app_obj: &Value) -> Option<String> {
    let exes = app_obj.get("executables")?.as_array()?;
    let non_launcher = exes.iter().find(|e| {
        e.get("os").and_then(|o| o.as_str()) == Some("win32")
            && !e.get("is_launcher").and_then(|l| l.as_bool()).unwrap_or(false)
            && e.get("name").and_then(|n| n.as_str()).is_some()
    });
    let any_win = exes.iter().find(|e| {
        e.get("os").and_then(|o| o.as_str()) == Some("win32")
            && e.get("name").and_then(|n| n.as_str()).is_some()
    });
    non_launcher
        .or(any_win)
        .and_then(|c| c.get("name").and_then(|n| n.as_str()))
        .map(|s| s.trim_start_matches('>').trim().to_string())
}

async fn fetch_exe_online(app_id: &str, fallback_name: &str) -> String {
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) BELUGA/6.0")
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap_or_default();

    let pub_url = format!(
        "https://discord.com/api/v9/applications/public?application_ids={}",
        app_id
    );
    if let Ok(resp) = client.get(&pub_url).send().await {
        if let Ok(apps) = resp.json::<Vec<Value>>().await {
            if let Some(first) = apps.first() {
                if let Some(exe) = pick_win32_exe_from_app_obj(first) {
                    return exe;
                }
            }
        }
    }

    if let Ok(resp) = client
        .get("https://discord.com/api/v9/applications/detectable")
        .send()
        .await
    {
        if let Ok(all_games) = resp.json::<Vec<Value>>().await {
            for game in all_games {
                if game.get("id").and_then(|v| v.as_str()) == Some(app_id) {
                    if let Some(exe) = pick_win32_exe_from_app_obj(&game) {
                        return exe;
                    }
                }
            }
        }
    }

    let safe: String = fallback_name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '_' || *c == '-')
        .collect();
    let trimmed = safe.trim();
    if trimmed.is_empty() {
        "Game.exe".to_string()
    } else {
        format!("{}.exe", trimmed)
    }
}

fn spawn_silent_native_game(app_id: &str, rel_exe: &str) -> Result<(Child, PathBuf, String, u32), String> {
    let mut clean_rel = rel_exe.replace('/', "\\").trim_start_matches('\\').to_string();
    if !clean_rel.to_lowercase().ends_with(".exe") {
        clean_rel.push_str(".exe");
    }

    let base_temp = std::env::temp_dir()
        .join("BELUGANative").join(format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()))
        .join(app_id);
    let target_exe = base_temp.join(&clean_rel);

    if let Some(parent) = target_exe.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    fs::write(&target_exe, GAME_STUB_BYTES).map_err(|e| e.to_string())?;

    let cwd = target_exe.parent().unwrap_or(&base_temp);
    let child = Command::new(&target_exe)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;

    let pid = child.id();
    let display_name = target_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Game.exe")
        .to_string();
    Ok((child, base_temp, display_name, pid))
}

async fn eval_and_get_str(ws_url: &str, expr: &str, await_promise: bool) -> Result<String, String> {
    let (mut ws, _) = connect_async(ws_url)
        .await
        .map_err(|e| format!("WebSocket error: {}", e))?;

    let cmd = json!({
        "id": 101,
        "method": "Runtime.evaluate",
        "params": {
            "expression": expr,
            "userGesture": true,
            "awaitPromise": await_promise,
            "returnByValue": true
        }
    });
    ws.send(Message::Text(cmd.to_string()))
        .await
        .map_err(|e| e.to_string())?;

    let mut result = String::new();
    if let Ok(Some(Ok(Message::Text(raw)))) = tokio::time::timeout(Duration::from_secs(12), ws.next()).await {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            if let Some(val_str) = parsed.pointer("/result/result/value").and_then(|v| v.as_str()) {
                result = val_str.to_string();
            }
        }
    }
    let _ = ws.close(None).await;
    Ok(result)
}

fn patch_discord_shortcuts(port: u16) {
    let ps = format!(
        r#"$paths = @("$env:USERPROFILE\Desktop\Discord.lnk", "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Discord Inc\Discord.lnk"); $ws = New-Object -ComObject WScript.Shell; foreach ($p in $paths) {{ if (Test-Path $p) {{ $s = $ws.CreateShortcut($p); if ($s.Arguments -notmatch 'remote-debugging-port') {{ $s.Arguments = ($s.Arguments + ' --remote-debugging-port={} --remote-allow-origins=*').Trim(); $s.Save() }} }} }}"#,
        port
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[tauri::command]
async fn check_discord_connection(state: State<'_, AppState>) -> Result<ConnectionStatus, String> {
    let preferred = *state.active_port.lock().unwrap();
    if let Some((port, _)) = find_ready_discord_ws(preferred).await {
        *state.active_port.lock().unwrap() = port;
        Ok(ConnectionStatus {
            connected: true,
            port,
        })
    } else {
        Ok(ConnectionStatus {
            connected: false,
            port: preferred,
        })
    }
}

#[tauri::command]
async fn restart_discord_with_debug(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    *state.is_running.lock().unwrap() = false;
    cleanup_dummy(&state);

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "CONNECTION".into(),
            connected: Some(false),
            label: Some("Restarting Discord...".into()),
            log: Some("Permission granted. Restarting Discord with debug bridge...".into()),
            quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
            proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
            running: None, state_label: None, detail: None, port: None,
        },
    );

    let install = detect_discord();
    ensure_devtools_setting(&install.settings_path);

    for exe in ["Discord.exe", "DiscordPTB.exe", "DiscordCanary.exe"] {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/IM", exe])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    tokio::time::sleep(Duration::from_secs(2)).await;

    if let Some(parent) = install.settings_path.parent() {
        let _ = fs::remove_file(parent.join("lockfile"));
    }

    let port = pick_free_port();
    patch_discord_shortcuts(port);
    *state.active_port.lock().unwrap() = port;

    if let Some(direct_exe) = install.direct_exe {
        let cwd = direct_exe.parent().unwrap_or(&install.base_dir);
        Command::new(&direct_exe)
            .args([
                format!("--remote-debugging-port={}", port),
                "--remote-allow-origins=*".to_string(),
            ])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .map_err(|e| format!("Failed to launch Discord: {}", e))?;
    } else {
        let updater = install.base_dir.join("Update.exe");
        Command::new(&updater)
            .args([
                "--processStart",
                install.exe_name,
                &format!("--process-start-args=--remote-debugging-port={} --remote-allow-origins=*", port),
            ])
            .current_dir(&install.base_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
            .map_err(|e| format!("Failed to launch Discord updater: {}", e))?;
    }

    tokio::time::sleep(Duration::from_secs(4)).await;
    for _ in 0..45 {
        if let Some((found_port, _)) = find_ready_discord_ws(port).await {
            *state.active_port.lock().unwrap() = found_port;
            let _ = app.emit(
                "studio-event",
                StudioEvent {
                    kind: "CONNECTION".into(),
                    connected: Some(true),
                    port: Some(found_port),
                    log: Some(format!("Connected to Discord on port {}. Syncing quests...", found_port)),
                    quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
                    proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
                    running: None, state_label: None, detail: None, label: None,
                },
            );
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    Err("Discord took too long to load. Wait until Discord opens, then click Sync.".into())
}

#[tauri::command]
async fn refresh_quests(app: AppHandle, state: State<'_, AppState>, silent: Option<bool>) -> Result<(), String> {
    let preferred = *state.active_port.lock().unwrap();
    let (port, ws_url) = find_ready_discord_ws(preferred)
        .await
        .ok_or_else(|| "Discord debug bridge not found. Click 'Restart'.".to_string())?;
    let is_silent = silent.unwrap_or(false);

    for attempt in 0..15 {
        if let Ok(raw) = eval_and_get_str(&ws_url, SCRIPT_READ_QUESTS, false).await {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                if parsed.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                    let quests = parsed.get("quests").cloned().unwrap_or_else(|| json!([]));
                    let user = parsed.get("user").cloned();
                    let count = quests.as_array().map(|a| a.len()).unwrap_or(0);
                    if count > 0 || attempt >= 5 {
                        let _ = app.emit(
                            "studio-event",
                            StudioEvent {
                                kind: "QUEST_LIST".into(),
                                quests: Some(quests),
                                user,
                                connected: Some(true),
                                port: Some(port),
                                log: if is_silent { None } else { Some(format!("Synced {} quest(s) from Discord.", count)) },
                                quest_id: None, app_id: None, app_name: None, exe_path: None,
                                proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
                                running: None, state_label: None, detail: None, label: None,
                            },
                        );
                        return Ok(());
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    Err("Discord is still loading quests. Please click '↻ Sync' again in a few seconds.".into())
}

#[tauri::command]
async fn open_quest_in_discord(state: State<'_, AppState>, quest_id: String) -> Result<(), String> {
    let preferred = *state.active_port.lock().unwrap();
    let clean_id: String = quest_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();

    if let Some((_, ws_url)) = find_ready_discord_ws(preferred).await {
        let expr = if clean_id.is_empty() {
            r#"(() => {
                try {
                    window.location.hash = "\x23/quests";
                } catch (_) {}
            })()"#
                .to_string()
        } else {
            format!(
                r#"(() => {{
                    try {{
                        delete window.$;
                        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {{}}, r => r]);
                        webpackChunkdiscord_app.pop();
                        let Dispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue)?.exports?.h;
                        if (Dispatcher) Dispatcher.dispatch({{ type: "QUESTS_SELECT_QUEST", questId: "{}" }});
                        window.location.hash = "\x23/quests/{}";
                    }} catch (_) {{}}
                }})()"#,
                clean_id, clean_id
            )
        };
        let _ = eval_and_get_str(&ws_url, &expr, false).await;
    }

    // Bring Discord window to foreground and load the quest/claim view
    let deep_link = if clean_id.is_empty() {
        "discord://-/quests".to_string()
    } else {
        format!("discord://-/quests/{}", clean_id)
    };
    let _ = Command::new("cmd")
        .args(["/C", "start", "", &deep_link])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    Ok(())
}

#[tauri::command]
async fn accept_quest(
    app: AppHandle,
    state: State<'_, AppState>,
    quest_id: String,
    skip_refresh: Option<bool>,
) -> Result<Value, String> {
    let preferred = *state.active_port.lock().unwrap();
    let (_, ws_url) = find_ready_discord_ws(preferred)
        .await
        .ok_or_else(|| "Discord is not connected.".to_string())?;

    let clean_id = quest_id.replace('"', "");
    let skip_fallback = skip_refresh.unwrap_or(false);
    let expr = format!(
        r#"(async () => {{
            try {{
                delete window.$;
                let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {{}}, r => r]);
                webpackChunkdiscord_app.pop();

                let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
                let FluxDispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue)?.exports?.h;
                let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get)?.exports?.Bo;

                if (!QuestsStore || !api) {{
                    return JSON.stringify({{ ok: false, message: "Discord modules not ready yet." }});
                }}

                const qId = "{0}";
                const skipFallback = {1};
                const existing = QuestsStore.getQuest(qId);
                if (existing?.userStatus?.enrolledAt) {{
                    return JSON.stringify({{ ok: true, message: "Quest is already accepted." }});
                }}

                const bodies = [
                    {{ location: 11, is_targeted: false }},
                    {{ location: 11 }},
                    {{ location: 1 }},
                    {{}}
                ];
                let lastErr = "";
                let hitRateLimit = false;

                for (const body of bodies) {{
                    for (let attempt = 0; attempt < 2; attempt++) {{
                        try {{
                            const res = await api.post({{
                                url: `/quests/${{qId}}/enroll`,
                                body
                            }});
                            const userStatus = res?.body?.user_status ?? res?.body;
                            if (userStatus && FluxDispatcher) {{
                                FluxDispatcher.dispatch({{
                                    type: "QUESTS_USER_STATUS_UPDATE",
                                    user_status: userStatus
                                }});
                            }}
                            await new Promise(r => setTimeout(r, 250));
                            const updated = QuestsStore.getQuest(qId);
                            if (userStatus?.enrolled_at || updated?.userStatus?.enrolledAt) {{
                                return JSON.stringify({{ ok: true, message: "Quest accepted!" }});
                            }}
                            break;
                        }} catch (err) {{
                            const status = err?.status || err?.body?.code;
                            const retryAfter = Number(err?.body?.retry_after || 0);
                            if (status === 429 || retryAfter > 0) {{
                                hitRateLimit = true;
                                const waitMs = Math.min(12000, Math.max(1500, Math.ceil((retryAfter || 2) * 1000) + 400));
                                await new Promise(r => setTimeout(r, waitMs));
                                continue;
                            }}
                            lastErr = err?.body?.message || err?.message || String(err);
                            break;
                        }}
                    }}
                    if (hitRateLimit) break;
                }}

                if (!skipFallback) {{
                    try {{
                        if (FluxDispatcher) FluxDispatcher.dispatch({{ type: "QUESTS_SELECT_QUEST", questId: qId }});
                        window.location.hash = "\x23/quests/" + qId;
                    }} catch (_) {{}}
                }}

                return JSON.stringify({{
                    ok: false,
                    rateLimited: hitRateLimit,
                    fallbackOpened: !skipFallback,
                    message: hitRateLimit
                        ? "Rate limited by Discord — paused briefly."
                        : (lastErr ? `Needs confirmation in Discord (${{lastErr}})` : "Needs confirmation in Discord.")
                }});
            }} catch (e) {{
                return JSON.stringify({{ ok: false, message: e?.message || String(e) }});
            }}
        }})()"#,
        clean_id,
        if skip_fallback { "true" } else { "false" }
    );

    let raw = eval_and_get_str(&ws_url, &expr, true).await?;
    let parsed: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({ "ok": false, "message": raw }));
    let msg = parsed
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Accept check finished.")
        .to_string();

    if !skip_fallback {
        let _ = app.emit(
            "studio-event",
            StudioEvent {
                kind: "LOG_ONLY".into(),
                log: Some(msg),
                quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
                proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
                running: None, state_label: None, detail: None, connected: None, port: None, label: None,
            },
        );
        let _ = refresh_quests(app, state, Some(true)).await;
    }

    Ok(parsed)
}

#[tauri::command]
async fn claim_rewards(
    app: AppHandle,
    state: State<'_, AppState>,
    target_quest_id: Option<String>,
) -> Result<(), String> {
    let preferred = *state.active_port.lock().unwrap();
    let (_, ws_url) = find_ready_discord_ws(preferred)
        .await
        .ok_or_else(|| "Discord is not connected.".to_string())?;

    let arg = match &target_quest_id {
        Some(id) => format!("\"{}\"", id.replace('"', "")),
        None => "null".to_string(),
    };
    let expr = format!("{}\n({})({})", SCRIPT_CLAIM_HELPER, SCRIPT_CLAIM_QUESTS, arg);
    let raw = eval_and_get_str(&ws_url, &expr, true).await?;
    let parsed: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    let msg = parsed
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Claim check finished.")
        .to_string();

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "LOG_ONLY".into(),
            log: Some(msg),
            quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
            proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
            running: None, state_label: None, detail: None, connected: None, port: None, label: None,
        },
    );

    refresh_quests(app, state, Some(false)).await?;
    Ok(())
}

#[tauri::command]
async fn stop_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut gen = state.run_generation.lock().unwrap();
        *gen = gen.wrapping_add(1);
    }
    *state.is_running.lock().unwrap() = false;
    cleanup_dummy(&state);

    let preferred = *state.active_port.lock().unwrap();
    if let Some((_, ws_url)) = find_ready_discord_ws(preferred).await {
        let _ = eval_and_get_str(
            &ws_url,
            "if (typeof window.__stopStudioRunner === 'function') { window.__stopStudioRunner(); } window.__studioRunnerActive = false; window.__studioCancelled = true; window.__studioEventQueue = [];",
            false,
        )
        .await;
    }

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "STATE".into(),
            running: Some(false),
            state_label: Some("Stopped".into()),
            remaining_count: Some(0),
            detail: Some("Stopped by user.".into()),
            log: Some("Stopped all active quests & processes.".into()),
            quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
            proc_status: None, seconds_done: None, completed: None, enrolled: None, claimed: None,
            connected: None, port: None, label: None,
        },
    );
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "ENGINE_INFO".into(),
            proc_status: Some("Stopped".into()),
            quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
            seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
            running: None, state_label: None, detail: None, connected: None, port: None, label: None, log: None,
        },
    );
    Ok(())
}

#[tauri::command]
async fn run_quests(
    app: AppHandle,
    state: State<'_, AppState>,
    target_quest_id: Option<String>,
    auto_claim: bool,
) -> Result<(), String> {
    if *state.is_running.lock().unwrap() {
        return Ok(());
    }
    let my_gen = {
        let mut gen = state.run_generation.lock().unwrap();
        *gen = gen.wrapping_add(1);
        *gen
    };
    *state.is_running.lock().unwrap() = true;

    let preferred = *state.active_port.lock().unwrap();
    let (_, ws_url) = match find_ready_discord_ws(preferred).await {
        Some(found) => found,
        None => {
            *state.is_running.lock().unwrap() = false;
            return Err("Discord is not connected. Click 'Restart' first.".into());
        }
    };

    let _ = eval_and_get_str(
        &ws_url,
        "if (typeof window.__stopStudioRunner === 'function') { window.__stopStudioRunner(); } window.__studioCancelled = true; window.__studioEventQueue = [];",
        false,
    )
    .await;

    let runner_js = build_runner_js(target_quest_id.as_deref(), auto_claim);
    let app_clone = app.clone();

    tauri::async_runtime::spawn(async move {
        let state_handle = app_clone.state::<AppState>();
        let conn = connect_async(&ws_url).await;
        let (mut ws, _) = match conn {
            Ok(c) => c,
            Err(e) => {
                *state_handle.is_running.lock().unwrap() = false;
                let _ = app_clone.emit(
                    "studio-event",
                    StudioEvent {
                        kind: "STATE".into(),
                        running: Some(false),
                        state_label: Some("Error".into()),
                        detail: Some("WebSocket connection failed".into()),
                        log: Some(e.to_string()),
                        quests: None, user: None, quest_id: None, app_id: None, app_name: None, exe_path: None,
                        proc_status: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
                        connected: None, port: None, label: None,
                    },
                );
                return;
            }
        };

        // Start the runner script (uses window.__studioEventQueue instead of console.log so CDP never replays old events!)
        let eval_cmd = json!({
            "id": 1,
            "method": "Runtime.evaluate",
            "params": {
                "expression": runner_js,
                "userGesture": true,
                "awaitPromise": false
            }
        });
        let _ = ws.send(Message::Text(eval_cmd.to_string())).await;

        let mut msg_id: u64 = 10;
        while *state_handle.is_running.lock().unwrap() && *state_handle.run_generation.lock().unwrap() == my_gen {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !*state_handle.is_running.lock().unwrap() || *state_handle.run_generation.lock().unwrap() != my_gen {
                break;
            }

            msg_id += 1;
            let poll_cmd = json!({
                "id": msg_id,
                "method": "Runtime.evaluate",
                "params": {
                    "expression": "JSON.stringify((window.__studioEventQueue || []).splice(0))",
                    "returnByValue": true
                }
            });
            if ws.send(Message::Text(poll_cmd.to_string())).await.is_err() {
                break;
            }

            // Read responses until we get our poll_cmd reply
            let mut batch_json = String::new();
            while let Ok(Some(Ok(Message::Text(raw)))) = tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
                if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                    if parsed.get("id").and_then(|v| v.as_u64()) == Some(msg_id) {
                        if let Some(val_str) = parsed.pointer("/result/result/value").and_then(|v| v.as_str()) {
                            batch_json = val_str.to_string();
                        }
                        break;
                    }
                }
            }

            if batch_json.is_empty() || batch_json == "[]" {
                continue;
            }

            if let Ok(events) = serde_json::from_str::<Vec<StudioEvent>>(&batch_json) {
                for evt in events {
                    if *state_handle.run_generation.lock().unwrap() != my_gen {
                        break;
                    }
                    if !*state_handle.is_running.lock().unwrap() {
                        break;
                    }

                    if evt.kind == "SPAWN_NATIVE_GAME" {
                        if let Some(app_id) = &evt.app_id {
                            let app_name = evt.app_name.clone().unwrap_or_else(|| "Game".into());
                            let rel_exe = fetch_exe_online(app_id, &app_name).await;
                            cleanup_dummy(&state_handle);
                            match spawn_silent_native_game(app_id, &rel_exe) {
                                Ok((child, dir, exe_name, pid)) => {
                                    *state_handle.dummy_proc.lock().unwrap() = Some(child);
                                    *state_handle.dummy_dir.lock().unwrap() = Some(dir);

                                    msg_id += 1;
                                    let set_pid_js = format!(
                                        "window.__nativeGamePid = {}; window.__nativeGameExe = {:?};",
                                        pid, exe_name
                                    );
                                    let _ = ws.send(Message::Text(json!({
                                        "id": msg_id,
                                        "method": "Runtime.evaluate",
                                        "params": { "expression": set_pid_js }
                                    }).to_string())).await;

                                    let _ = app_clone.emit(
                                        "studio-event",
                                        StudioEvent {
                                            kind: "ENGINE_INFO".into(),
                                            app_id: Some(app_id.clone()),
                                            exe_path: Some(format!("{} (PID: {})", exe_name, pid)),
                                            proc_status: Some("Active".into()),
                                            log: Some(format!("Running native process {} (PID: {}) for {}", exe_name, pid, app_name)),
                                            quests: None, user: None, quest_id: evt.quest_id.clone(), app_name: None,
                                            seconds_done: None, remaining_count: None, completed: None, enrolled: None, claimed: None,
                                            running: None, state_label: None, detail: None,
                                            connected: None, port: None, label: None,
                                        },
                                    );
                                }
                                Err(e) => {
                                    let _ = app_clone.emit(
                                        "studio-event",
                                        StudioEvent {
                                            kind: "LOG_ONLY".into(),
                                            log: Some(format!("Native process error: {}", e)),
                                            quests: None, user: None, quest_id: None, app_id: None, app_name: None,
                                            exe_path: None, proc_status: None, seconds_done: None, remaining_count: None,
                                            completed: None, enrolled: None, claimed: None, running: None,
                                            state_label: None, detail: None, connected: None,
                                            port: None, label: None,
                                        },
                                    );
                                }
                            }
                        }
                    } else if evt.kind == "STOP_NATIVE_GAME" {
                        cleanup_dummy(&state_handle);
                        let _ = app_clone.emit(
                            "studio-event",
                            StudioEvent {
                                kind: "ENGINE_INFO".into(),
                                proc_status: Some("Idle".into()),
                                quests: None, user: None, quest_id: None, app_id: None, app_name: None,
                                exe_path: None, seconds_done: None, remaining_count: None, completed: None, enrolled: None,
                                claimed: None, running: None, state_label: None,
                                detail: None, connected: None, port: None, label: None, log: None,
                            },
                        );
                    }

                    let finished = evt.kind == "STATE" && evt.running == Some(false);
                    let _ = app_clone.emit("studio-event", evt);
                    if finished {
                        if *state_handle.run_generation.lock().unwrap() == my_gen {
                            *state_handle.is_running.lock().unwrap() = false;
                        }
                        break;
                    }
                }
            }
        }

        if *state_handle.run_generation.lock().unwrap() == my_gen {
            cleanup_dummy(&state_handle);
            *state_handle.is_running.lock().unwrap() = false;
        }
        let _ = ws.close(None).await;
    });

    Ok(())
}

#[derive(Serialize)]
struct UpdateInfo {
    #[serde(rename = "updateAvailable")]
    update_available: bool,
    #[serde(rename = "currentVersion")]
    current_version: String,
    #[serde(rename = "latestVersion")]
    latest_version: String,
    #[serde(rename = "releaseUrl")]
    release_url: String,
    #[serde(rename = "downloadUrl")]
    download_url: String,
    notes: String,
}

fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches('v').trim_start_matches('V');
    let parts: Vec<u32> = clean
        .split('.')
        .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u32>().unwrap_or(0))
        .collect();
    (
        *parts.first().unwrap_or(&0),
        *parts.get(1).unwrap_or(&0),
        *parts.get(2).unwrap_or(&0),
    )
}

async fn fetch_latest_release_via_redirect(client: &reqwest::Client) -> Option<(String, String)> {
    let resp = client
        .get("https://github.com/Beluga00x/Discord-Quest-Runner/releases/latest")
        .send()
        .await
        .ok()?;
    let final_url = resp.url().as_str().to_string();
    let tag = final_url.rsplit("/releases/tag/").next()?.trim();
    if tag.is_empty() || final_url == "https://github.com/Beluga00x/Discord-Quest-Runner/releases" {
        return None;
    }
    Some((tag.to_string(), final_url))
}

async fn fetch_latest_commit_via_atom(client: &reqwest::Client) -> Option<(String, String)> {
    let body = client
        .get("https://github.com/Beluga00x/Discord-Quest-Runner/commits/main.atom")
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    let entry_start = body.find("<entry>")?;
    let entry = &body[entry_start..];
    let sha = entry
        .split("Grit::Commit/")
        .nth(1)
        .map(|s| s.chars().take_while(|c| c.is_ascii_hexdigit()).take(7).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string());

    let msg = entry
        .split("<title>")
        .nth(1)
        .and_then(|s| s.split("</title>").next())
        .map(|s| {
            s.trim()
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .chars()
                .take(70)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Connected to repository".to_string());

    Some((sha, msg))
}

#[tauri::command]
async fn check_github_update() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .user_agent("BELUGA-Updater/6.0")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let api_url = "https://api.github.com/repos/Beluga00x/Discord-Quest-Runner/releases/latest";
    if let Ok(resp) = client.get(api_url).send().await {
        if resp.status().is_success() {
            if let Ok(data) = resp.json::<Value>().await {
                let tag = data.get("tag_name").and_then(|v| v.as_str()).unwrap_or(&current);
                let latest_clean = tag.trim().trim_start_matches('v').trim_start_matches('V').to_string();
                let release_url = data
                    .get("html_url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("https://github.com/Beluga00x/Discord-Quest-Runner/releases")
                    .to_string();
                let notes = data
                    .get("body")
                    .and_then(|v| v.as_str())
                    .unwrap_or("New update available on GitHub.")
                    .chars()
                    .take(220)
                    .collect::<String>();

                let mut download_url = String::new();
                if let Some(assets) = data.get("assets").and_then(|a| a.as_array()) {
                    for asset in assets {
                        let name = asset.get("name").and_then(|n| n.as_str()).unwrap_or("");
                        if name.to_lowercase().ends_with(".exe") {
                            if let Some(url) = asset.get("browser_download_url").and_then(|u| u.as_str()) {
                                download_url = url.to_string();
                                break;
                            }
                        }
                    }
                }

                let is_newer = parse_semver(&latest_clean) > parse_semver(&current);
                return Ok(UpdateInfo {
                    update_available: is_newer,
                    current_version: current,
                    latest_version: latest_clean,
                    release_url,
                    download_url,
                    notes,
                });
            }
        }
    }

    if let Some((tag, release_url)) = fetch_latest_release_via_redirect(&client).await {
        let latest_clean = tag.trim().trim_start_matches('v').trim_start_matches('V').to_string();
        let is_newer = parse_semver(&latest_clean) > parse_semver(&current);
        let download_url = format!(
            "https://github.com/Beluga00x/Discord-Quest-Runner/releases/download/{}/DiscordQuestRunner.exe",
            tag
        );
        return Ok(UpdateInfo {
            update_available: is_newer,
            current_version: current,
            latest_version: latest_clean,
            release_url,
            download_url,
            notes: "New update available on GitHub.".into(),
        });
    }

    Ok(UpdateInfo {
        update_available: false,
        current_version: current.clone(),
        latest_version: current,
        release_url: "https://github.com/Beluga00x/Discord-Quest-Runner/releases".into(),
        download_url: String::new(),
        notes: String::new(),
    })
}

fn update_temp_paths(current_exe: &Path) -> (PathBuf, PathBuf) {
    let parent_dir = current_exe.parent().unwrap_or_else(|| Path::new("."));
    let stem = current_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("DiscordQuestRunner");
    (
        parent_dir.join(format!("{}_new.exe", stem)),
        parent_dir.join(format!("{}_old.exe", stem)),
    )
}

fn cleanup_old_update_files() {
    let Ok(current_exe) = std::env::current_exe() else {
        return;
    };
    let (new_exe, old_exe) = update_temp_paths(&current_exe);
    let _ = fs::remove_file(&new_exe);
    if old_exe.exists() && fs::remove_file(&old_exe).is_err() {
        // Retry briefly in case the previous process is still exiting
        std::thread::spawn(move || {
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(400));
                if fs::remove_file(&old_exe).is_ok() || !old_exe.exists() {
                    break;
                }
            }
        });
    }
}

#[tauri::command]
async fn install_manual_update(app: AppHandle, download_url: String, release_url: String) -> Result<(), String> {
    if download_url.is_empty() {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &release_url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        return Ok(());
    }

    let client = reqwest::Client::builder()
        .user_agent("BELUGA-Updater/6.0")
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let resp = client.get(&download_url).send().await.map_err(|e| format!("Download failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub download error: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (new_exe, old_exe) = update_temp_paths(&current_exe);

    let _ = fs::remove_file(&old_exe);
    fs::write(&new_exe, &bytes).map_err(|e| format!("Failed to write update: {}", e))?;

    // Windows allows renaming a running executable so the new one can take its place
    fs::rename(&current_exe, &old_exe).map_err(|e| format!("Failed to swap old exe: {}", e))?;
    if let Err(e) = fs::rename(&new_exe, &current_exe) {
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("Failed to finalize update: {}", e));
    }

    let _ = Command::new(&current_exe)
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn();

    app.exit(0);
    Ok(())
}

#[derive(Serialize)]
struct GitHubLiveStatus {
    connected: bool,
    #[serde(rename = "repoName")]
    repo_name: String,
    #[serde(rename = "latestCommitMsg")]
    latest_commit_msg: String,
    #[serde(rename = "latestCommitSha")]
    latest_commit_sha: String,
    #[serde(rename = "latestRelease")]
    latest_release: String,
    stars: u64,
    #[serde(rename = "syncedAt")]
    synced_at: String,
}

#[tauri::command]
async fn get_github_live_status(state: State<'_, AppState>) -> Result<GitHubLiveStatus, String> {
    let client = reqwest::Client::builder()
        .user_agent("BELUGA-LiveSync/6.2")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    // Prefer rate-limit-free GitHub web/Atom endpoints first so shared/CGNAT IPs never hit 403
    let atom_commit = fetch_latest_commit_via_atom(&client).await;
    let redirect_rel = fetch_latest_release_via_redirect(&client).await;

    let mut commit_sha = String::from("main");
    let mut commit_msg = String::from("Connected to repository");
    let mut latest_rel = format!("v{}", env!("CARGO_PKG_VERSION"));
    let mut stars: u64 = 0;
    let mut any_connected = false;

    if let Some((sha, msg)) = atom_commit {
        commit_sha = sha;
        commit_msg = msg;
        any_connected = true;
    }
    if let Some((tag, _)) = redirect_rel {
        latest_rel = tag;
        any_connected = true;
    }

    // Fall back to api.github.com if web/Atom endpoints were unavailable
    if !any_connected {
        let mut req = client.get("https://api.github.com/repos/Beluga00x/Discord-Quest-Runner");
        if let Some(etag) = state.github_etag.lock().unwrap().clone() {
            req = req.header("If-None-Match", etag);
        }

        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status();

        let repo_json: Value = if status.as_u16() == 304 {
            state
                .github_cached_json
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| json!({}))
        } else if status.is_success() {
            if let Some(new_etag) = resp.headers().get("etag").and_then(|v| v.to_str().ok()) {
                *state.github_etag.lock().unwrap() = Some(new_etag.to_string());
            }
            let parsed: Value = resp.json().await.map_err(|e| e.to_string())?;
            *state.github_cached_json.lock().unwrap() = Some(parsed.clone());
            parsed
        } else {
            return Err(format!("GitHub HTTP {}", status));
        };

        stars = repo_json.get("stargazers_count").and_then(|v| v.as_u64()).unwrap_or(0);

        if let Ok(c_resp) = client
            .get("https://api.github.com/repos/Beluga00x/Discord-Quest-Runner/commits?per_page=1")
            .send()
            .await
        {
            if let Ok(arr) = c_resp.json::<Vec<Value>>().await {
                if let Some(first) = arr.first() {
                    if let Some(sha) = first.get("sha").and_then(|v| v.as_str()) {
                        commit_sha = sha.chars().take(7).collect();
                    }
                    if let Some(msg) = first.pointer("/commit/message").and_then(|v| v.as_str()) {
                        commit_msg = msg.lines().next().unwrap_or("Updated repository").chars().take(70).collect();
                    }
                }
            }
        }

        if let Ok(r_resp) = client
            .get("https://api.github.com/repos/Beluga00x/Discord-Quest-Runner/releases/latest")
            .send()
            .await
        {
            if r_resp.status().is_success() {
                if let Ok(r_json) = r_resp.json::<Value>().await {
                    if let Some(tag) = r_json.get("tag_name").and_then(|v| v.as_str()) {
                        latest_rel = tag.to_string();
                    }
                }
            }
        }
    }

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    Ok(GitHubLiveStatus {
        connected: true,
        repo_name: "Beluga00x/Discord-Quest-Runner".into(),
        latest_commit_msg: commit_msg,
        latest_commit_sha: commit_sha,
        latest_release: latest_rel,
        stars,
        synced_at: format!("{}", now_secs),
    })
}

fn main() {
    cleanup_old_update_files();

    tauri::Builder::default()
        .manage(AppState {
            dummy_proc: Mutex::new(None),
            dummy_dir: Mutex::new(None),
            active_port: Mutex::new(9222),
            is_running: Mutex::new(false),
            run_generation: Mutex::new(0),
            github_etag: Mutex::new(None),
            github_cached_json: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            check_discord_connection,
            restart_discord_with_debug,
            refresh_quests,
            open_quest_in_discord,
            accept_quest,
            run_quests,
            claim_rewards,
            stop_quests,
            check_github_update,
            install_manual_update,
            get_github_live_status
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                let was_running = *state.is_running.lock().unwrap();
                let preferred = *state.active_port.lock().unwrap();
                *state.is_running.lock().unwrap() = false;
                cleanup_dummy(&state);

                if was_running {
                    api.prevent_close();
                    let app_handle = window.app_handle().clone();
                    let _ = window.hide();
                    tauri::async_runtime::spawn(async move {
                        let _ = tokio::time::timeout(Duration::from_millis(1500), async {
                            if let Some((_, ws_url)) = find_ready_discord_ws(preferred).await {
                                let _ = eval_and_get_str(
                                    &ws_url,
                                    "if (typeof window.__stopStudioRunner === 'function') { window.__stopStudioRunner(); } window.__studioRunnerActive = false; window.__studioCancelled = true;",
                                    false,
                                )
                                .await;
                            }
                        })
                        .await;
                        app_handle.exit(0);
                    });
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
