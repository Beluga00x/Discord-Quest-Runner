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
}

#[derive(Serialize)]
struct SetupStatus {
    ready: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct QuestPayload {
    status: String,
    #[serde(rename = "questName")]
    quest_name: Option<String>,
    #[serde(rename = "appId")]
    app_id: Option<String>,
    #[serde(rename = "appName")]
    app_name: Option<String>,
    percent: Option<f64>,
    completed: Option<u32>,
    total: Option<u32>,
    detail: Option<String>,
}

const EMBEDDED_QUEST_MONITOR: &str = r#"
(() => {
    const sendUI = (payload) => {
        console.log("[QUEST_UI]" + JSON.stringify(payload));
    };

    try {
        if (window.__questMonitorActive) {
            sendUI({ status: "RUNNING", detail: "Quest monitor is already running." });
            return;
        }
        window.__questMonitorActive = true;
        window.__questMonitorCancelled = false;
        window.__questCleanupFns = [];

        window.__stopQuestRunner = () => {
            window.__questMonitorCancelled = true;
            window.__questMonitorActive = false;
            while (window.__questCleanupFns.length > 0) {
                const fn = window.__questCleanupFns.pop();
                try { fn(); } catch (_) {}
            }
            sendUI({ status: "STOPPED", questName: "Stopped", percent: 0, completed: 0, total: 0, detail: "Stopped by user." });
        };

        delete window.$;
        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
        webpackChunkdiscord_app.pop();

        let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
        let ChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getAllThreadsForParent)?.exports?.A;
        let GuildChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getSFWDefaultChannel)?.exports?.A;
        let FluxDispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue)?.exports?.h;
        let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get)?.exports?.Bo;

        if (!QuestsStore || !FluxDispatcher || !api) {
            window.__questMonitorActive = false;
            sendUI({ status: "ERROR", questName: "Module Error", detail: "Discord modules not ready yet. Wait a few seconds and retry." });
            return;
        }

        const supportedTasks = ["WATCH_VIDEO", "WATCH_VIDEO_ON_MOBILE", "PLAY_ON_DESKTOP", "PLAY_ACTIVITY"];
        let quests = [...QuestsStore.quests.values()].filter(
            x => x.userStatus?.enrolledAt &&
                 !x.userStatus?.completedAt &&
                 new Date(x.config.expiresAt).getTime() > Date.now() &&
                 supportedTasks.find(y => Object.keys((x.config.taskConfig ?? x.config.taskConfigV2).tasks).includes(y))
        );

        const totalQuests = quests.length;
        let completedQuests = 0;

        const fmtTime = (sec) => {
            const s = Math.max(0, Math.floor(sec));
            const m = Math.floor(s / 60);
            const rem = s % 60;
            return `${String(m).padStart(2, "0")}:${String(rem).padStart(2, "0")}`;
        };

        if (totalQuests === 0) {
            window.__questMonitorActive = false;
            sendUI({ status: "EMPTY", questName: "None", percent: 0, completed: 0, total: 0, detail: "No accepted uncompleted quests found in Discord." });
            return;
        }

        let doNextQuest = function() {
            if (window.__questMonitorCancelled) return;

            const quest = quests.pop();
            if (!quest) {
                window.__questMonitorActive = false;
                sendUI({
                    status: "ALL_DONE",
                    questName: "All Quests Completed",
                    percent: 100,
                    completed: completedQuests,
                    total: totalQuests,
                    detail: "All quests finished! Click CLAIM below or claim in Discord."
                });
                return;
            }

            const questName = quest.config.messages.questName;
            const taskConfig = quest.config.taskConfig ?? quest.config.taskConfigV2;
            const taskName = supportedTasks.find(x => taskConfig.tasks[x] != null);
            const taskData = taskConfig.tasks[taskName];
            const applicationId = quest.config.application?.id ?? taskData.applications?.[0]?.id ?? "";
            const appName = quest.config.application?.name ?? questName;
            const secondsNeeded = taskData.target;
            let secondsDone = quest.userStatus?.progress?.[taskName]?.value ?? 0;

            if (taskName === "PLAY_ON_DESKTOP") {
                sendUI({
                    status: "NEED_REAL_GAME",
                    questName,
                    appId: String(applicationId),
                    appName,
                    percent: Number(((secondsDone / secondsNeeded) * 100).toFixed(1)),
                    completed: completedQuests,
                    total: totalQuests,
                    detail: `Looking up ${appName} (ID: ${applicationId}) online...`
                });

                let lastSyncedSeconds = secondsDone;
                let lastSyncTimestamp = Date.now();
                let finished = false;

                const cleanup = () => {
                    if (finished) return;
                    finished = true;
                    clearInterval(pollTimer);
                    FluxDispatcher.unsubscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHeartbeat);
                };
                window.__questCleanupFns.push(cleanup);

                const readProgress = (statusObj) => {
                    if (!statusObj) return lastSyncedSeconds;
                    if (quest.config.configVersion === 1) {
                        return statusObj.streamProgressSeconds ?? lastSyncedSeconds;
                    }
                    return statusObj.progress?.PLAY_ON_DESKTOP?.value ?? lastSyncedSeconds;
                };

                const finishCurrentQuest = () => {
                    cleanup();
                    completedQuests++;
                    sendUI({
                        status: "QUEST_DONE",
                        questName,
                        percent: 100,
                        completed: completedQuests,
                        total: totalQuests,
                        detail: "Quest completed! Click CLAIM to collect reward."
                    });
                    doNextQuest();
                };

                let onHeartbeat = data => {
                    if (window.__questMonitorCancelled) { cleanup(); return; }
                    const liveQuest = QuestsStore.getQuest(quest.id);
                    const val = readProgress(data?.userStatus) || readProgress(liveQuest?.userStatus);
                    if (val > lastSyncedSeconds) {
                        lastSyncedSeconds = val;
                        lastSyncTimestamp = Date.now();
                    }
                    if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                        finishCurrentQuest();
                    }
                };
                FluxDispatcher.subscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHeartbeat);

                const pollTimer = setInterval(() => {
                    if (window.__questMonitorCancelled) { cleanup(); return; }
                    const liveQuest = QuestsStore.getQuest(quest.id);
                    const storeVal = readProgress(liveQuest?.userStatus);
                    if (storeVal > lastSyncedSeconds) {
                        lastSyncedSeconds = storeVal;
                        lastSyncTimestamp = Date.now();
                    }
                    if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                        finishCurrentQuest();
                        return;
                    }
                    const elapsedSinceSync = Math.min(60, (Date.now() - lastSyncTimestamp) / 1000);
                    const estimatedSeconds = Math.min(secondsNeeded - 1, lastSyncedSeconds + elapsedSinceSync);
                    const pct = (estimatedSeconds / secondsNeeded) * 100;
                    sendUI({
                        status: "RUNNING",
                        questName,
                        percent: Number(pct.toFixed(1)),
                        completed: completedQuests,
                        total: totalQuests,
                        detail: `Playing ${appName}  •  ${fmtTime(estimatedSeconds)} / ${fmtTime(secondsNeeded)}`
                    });
                }, 1000);

            } else if (taskName === "WATCH_VIDEO" || taskName === "WATCH_VIDEO_ON_MOBILE") {
                const speed = 7;
                const maxFuture = 10;
                const intervalMs = 1000;
                const enrolledAt = new Date(quest.userStatus.enrolledAt).getTime();
                let completed = false;

                sendUI({
                    status: "RUNNING",
                    questName,
                    percent: Number(((secondsDone / secondsNeeded) * 100).toFixed(1)),
                    completed: completedQuests,
                    total: totalQuests,
                    detail: `Watching Video  •  ${fmtTime(secondsDone)} / ${fmtTime(secondsNeeded)}`
                });

                (async () => {
                    try {
                        while (!window.__questMonitorCancelled) {
                            const maxAllowed = Math.floor((Date.now() - enrolledAt) / 1000) + maxFuture;
                            const diff = maxAllowed - secondsDone;
                            const timestamp = secondsDone + speed;

                            if (diff >= speed) {
                                const res = await api.post({
                                    url: `/quests/${quest.id}/video-progress`,
                                    body: { timestamp: Math.min(secondsNeeded, timestamp + Math.random()) }
                                });
                                if (window.__questMonitorCancelled) return;

                                completed = res.body?.completed_at != null;
                                secondsDone = Math.min(secondsNeeded, timestamp);
                                sendUI({
                                    status: "RUNNING",
                                    questName,
                                    percent: Number(((secondsDone / secondsNeeded) * 100).toFixed(1)),
                                    completed: completedQuests,
                                    total: totalQuests,
                                    detail: `Watching Video  •  ${fmtTime(secondsDone)} / ${fmtTime(secondsNeeded)}`
                                });
                            }

                            if (secondsDone >= secondsNeeded) break;
                            await new Promise(resolve => setTimeout(resolve, intervalMs));
                        }

                        if (window.__questMonitorCancelled) return;
                        if (!completed) {
                            await api.post({
                                url: `/quests/${quest.id}/video-progress`,
                                body: { timestamp: secondsNeeded }
                            });
                        }

                        completedQuests++;
                        sendUI({
                            status: "QUEST_DONE",
                            questName,
                            percent: 100,
                            completed: completedQuests,
                            total: totalQuests,
                            detail: "Video quest completed! Click CLAIM to collect reward."
                        });
                        doNextQuest();
                    } catch (err) {
                        sendUI({ status: "ERROR", questName, detail: `Video error: ${err?.message || err}` });
                    }
                })();

            } else if (taskName === "PLAY_ACTIVITY") {
                const channelId = ChannelStore?.getSortedPrivateChannels?.()[0]?.id ??
                    Object.values(GuildChannelStore?.getAllGuilds?.() || {}).find(x => x != null && x.VOCAL?.length > 0)?.VOCAL?.[0]?.channel?.id;
                const streamKey = `call:${channelId}:1`;

                (async () => {
                    try {
                        while (!window.__questMonitorCancelled) {
                            const res = await api.post({
                                url: `/quests/${quest.id}/heartbeat`,
                                body: { stream_key: streamKey, terminal: false }
                            });
                            if (window.__questMonitorCancelled) return;

                            const progress = res.body.progress.PLAY_ACTIVITY.value;
                            sendUI({
                                status: "RUNNING",
                                questName,
                                percent: Number(((progress / secondsNeeded) * 100).toFixed(1)),
                                completed: completedQuests,
                                total: totalQuests,
                                detail: `Activity  •  ${fmtTime(progress)} / ${fmtTime(secondsNeeded)}`
                            });
                            await new Promise(resolve => setTimeout(resolve, 20 * 1000));
                            if (window.__questMonitorCancelled) return;

                            if (progress >= secondsNeeded) {
                                await api.post({
                                    url: `/quests/${quest.id}/heartbeat`,
                                    body: { stream_key: streamKey, terminal: true }
                                });
                                break;
                            }
                        }
                        if (window.__questMonitorCancelled) return;
                        completedQuests++;
                        sendUI({ status: "QUEST_DONE", questName, percent: 100, completed: completedQuests, total: totalQuests, detail: "Activity quest completed! Click CLAIM." });
                        doNextQuest();
                    } catch (err) {
                        sendUI({ status: "ERROR", questName, detail: `Activity error: ${err?.message || err}` });
                    }
                })();
            }
        };

        doNextQuest();
    } catch (fatalErr) {
        window.__questMonitorActive = false;
        sendUI({ status: "ERROR", questName: "Script Error", detail: fatalErr?.message || String(fatalErr) });
    }
})();
"#;

const EMBEDDED_CLAIM_SCRIPT: &str = r#"
(async () => {
    try {
        delete window.$;
        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
        webpackChunkdiscord_app.pop();

        let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest)?.exports?.A;
        let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get)?.exports?.Bo;

        if (!QuestsStore || !api) {
            return JSON.stringify({ ok: false, message: "Discord modules not ready yet." });
        }

        const claimable = [...QuestsStore.quests.values()].filter(
            x => x.userStatus?.completedAt && !x.userStatus?.claimedAt
        );

        if (claimable.length === 0) {
            return JSON.stringify({ ok: true, claimed: 0, message: "No unclaimed completed quests found." });
        }

        let claimedCount = 0;
        let failedNames = [];

        for (const q of claimable) {
            const name = q.config?.messages?.questName || q.id;
            try {
                await api.post({
                    url: `/quests/${q.id}/claim-reward`,
                    body: { platform: 0, location: 11 }
                });
                claimedCount++;
            } catch (_) {
                failedNames.push(name);
            }
        }

        if (failedNames.length > 0 && claimedCount === 0) {
            return JSON.stringify({
                ok: false,
                message: `Could not auto-claim (${failedNames.join(", ")}). Claim manually inside Discord.`
            });
        } else if (failedNames.length > 0) {
            return JSON.stringify({
                ok: true,
                claimed: claimedCount,
                message: `Claimed ${claimedCount} reward(s). Claim remaining (${failedNames.join(", ")}) in Discord.`
            });
        }

        return JSON.stringify({
            ok: true,
            claimed: claimedCount,
            message: `Successfully claimed ${claimedCount} quest reward(s)!`
        });
    } catch (e) {
        return JSON.stringify({ ok: false, message: e?.message || String(e) });
    }
})()
"#;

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
        .timeout(Duration::from_millis(800))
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

async fn fetch_exe_online(app_id: &str, fallback_name: &str) -> String {
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) DiscordQuestRunner/2.0")
        .timeout(Duration::from_secs(8))
        .build()
        .unwrap_or_default();

    let pub_url = format!(
        "https://discord.com/api/v9/applications/public?application_ids={}",
        app_id
    );
    if let Ok(resp) = client.get(&pub_url).send().await {
        if let Ok(apps) = resp.json::<Vec<Value>>().await {
            if let Some(first) = apps.first() {
                if let Some(exes) = first.get("executables").and_then(|v| v.as_array()) {
                    let non_launcher = exes.iter().find(|e| {
                        e.get("os").and_then(|o| o.as_str()) == Some("win32")
                            && !e.get("is_launcher").and_then(|l| l.as_bool()).unwrap_or(false)
                            && e.get("name").and_then(|n| n.as_str()).is_some()
                    });
                    let any_win = exes.iter().find(|e| {
                        e.get("os").and_then(|o| o.as_str()) == Some("win32")
                            && e.get("name").and_then(|n| n.as_str()).is_some()
                    });
                    if let Some(chosen) = non_launcher.or(any_win) {
                        if let Some(name) = chosen.get("name").and_then(|n| n.as_str()) {
                            return name.trim_start_matches('>').trim().to_string();
                        }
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

fn spawn_dummy_game(app_id: &str, rel_exe: &str) -> Result<(Child, PathBuf, String), String> {
    let mut clean_rel = rel_exe.replace('/', "\\").trim_start_matches('\\').to_string();
    if !clean_rel.to_lowercase().ends_with(".exe") {
        clean_rel.push_str(".exe");
    }

    let base_temp = std::env::temp_dir()
        .join("DiscordQuestNative")
        .join(app_id);
    let target_exe = base_temp.join(&clean_rel);

    if let Some(parent) = target_exe.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let ping_exe = PathBuf::from(sys_root).join("System32").join("ping.exe");
    if !target_exe.exists() {
        fs::copy(&ping_exe, &target_exe).map_err(|e| e.to_string())?;
    }

    let cwd = target_exe.parent().unwrap_or(&base_temp);
    let child = Command::new(&target_exe)
        .args(["-n", "99999", "127.0.0.1"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;

    let basename = target_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Game.exe")
        .to_string();

    Ok((child, base_temp, basename))
}

#[tauri::command]
async fn check_setup(state: State<'_, AppState>) -> Result<SetupStatus, String> {
    let install = detect_discord();
    let modified = ensure_devtools_setting(&install.settings_path);
    let preferred = *state.active_port.lock().unwrap();
    let ws = find_ready_discord_ws(preferred).await;
    Ok(SetupStatus {
        ready: !modified && ws.is_some(),
    })
}

#[tauri::command]
async fn claim_rewards(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let preferred = *state.active_port.lock().unwrap();
    let (_, ws_url) = find_ready_discord_ws(preferred)
        .await
        .ok_or_else(|| "Discord is not ready. Click START first so Discord opens with debug support.".to_string())?;

    let (mut ws, _) = connect_async(&ws_url)
        .await
        .map_err(|e| format!("Failed to connect to Discord: {}", e))?;

    let eval_cmd = json!({
        "id": 777,
        "method": "Runtime.evaluate",
        "params": {
            "expression": EMBEDDED_CLAIM_SCRIPT,
            "userGesture": true,
            "awaitPromise": true,
            "returnByValue": true
        }
    });
    ws.send(Message::Text(eval_cmd.to_string()))
        .await
        .map_err(|e| e.to_string())?;

    let mut reply_msg = "Claim request sent.".to_string();
    let mut ok = true;

    if let Ok(Some(Ok(Message::Text(raw)))) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            if let Some(val_str) = parsed.pointer("/result/result/value").and_then(|v| v.as_str()) {
                if let Ok(res_obj) = serde_json::from_str::<Value>(val_str) {
                    ok = res_obj.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
                    if let Some(m) = res_obj.get("message").and_then(|v| v.as_str()) {
                        reply_msg = m.to_string();
                    }
                }
            }
        }
    }

    let _ = ws.close(None).await;

    let _ = app.emit(
        "quest-ui",
        QuestPayload {
            status: if ok { "CLAIMED".into() } else { "ERROR".into() },
            quest_name: None,
            app_id: None,
            app_name: None,
            percent: None,
            completed: None,
            total: None,
            detail: Some(reply_msg),
        },
    );

    Ok(())
}

#[tauri::command]
async fn stop_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    *state.is_running.lock().unwrap() = false;
    cleanup_dummy(&state);

    let preferred = *state.active_port.lock().unwrap();
    if let Some((_, ws_url)) = find_ready_discord_ws(preferred).await {
        if let Ok((mut ws, _)) = connect_async(&ws_url).await {
            let msg = json!({
                "id": 999,
                "method": "Runtime.evaluate",
                "params": {
                    "expression": "if (typeof window.__stopQuestRunner === 'function') { window.__stopQuestRunner(); }",
                    "userGesture": true,
                    "awaitPromise": false
                }
            });
            let _ = ws.send(Message::Text(msg.to_string())).await;
            let _ = ws.close(None).await;
        }
    }

    let _ = app.emit(
        "quest-ui",
        QuestPayload {
            status: "STOPPED".into(),
            quest_name: Some("Stopped".into()),
            app_id: None,
            app_name: None,
            percent: Some(0.0),
            completed: None,
            total: None,
            detail: Some("Stopped active quests. Click START to resume.".into()),
        },
    );
    Ok(())
}

#[tauri::command]
async fn start_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if *state.is_running.lock().unwrap() {
        return Ok(());
    }
    *state.is_running.lock().unwrap() = true;

    let preferred = *state.active_port.lock().unwrap();
    let mut ws_info = find_ready_discord_ws(preferred).await;

    if ws_info.is_none() {
        let _ = app.emit(
            "quest-ui",
            QuestPayload {
                status: "RESTARTING".into(),
                quest_name: Some("Preparing Discord...".into()),
                app_id: None,
                app_name: None,
                percent: Some(0.0),
                completed: Some(0),
                total: Some(0),
                detail: Some("Restarting Discord with debug support, please wait...".into()),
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
            if let Some(found) = find_ready_discord_ws(port).await {
                ws_info = Some(found);
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    let (port, ws_url) = match ws_info {
        Some(info) => info,
        None => {
            *state.is_running.lock().unwrap() = false;
            return Err("Discord took too long to load. Wait until Discord opens, then click START.".into());
        }
    };
    *state.active_port.lock().unwrap() = port;

    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let state_handle = app_clone.state::<AppState>();
        let conn = connect_async(&ws_url).await;
        let (mut ws, _) = match conn {
            Ok(c) => c,
            Err(e) => {
                *state_handle.is_running.lock().unwrap() = false;
                let _ = app_clone.emit(
                    "quest-ui",
                    QuestPayload {
                        status: "ERROR".into(),
                        quest_name: Some("Connection Error".into()),
                        app_id: None,
                        app_name: None,
                        percent: None,
                        completed: None,
                        total: None,
                        detail: Some(e.to_string()),
                    },
                );
                return;
            }
        };

        let _ = ws.send(Message::Text(json!({"id": 1, "method": "Runtime.enable"}).to_string())).await;
        let eval_cmd = json!({
            "id": 2,
            "method": "Runtime.evaluate",
            "params": {
                "expression": EMBEDDED_QUEST_MONITOR,
                "userGesture": true,
                "awaitPromise": false
            }
        });
        let _ = ws.send(Message::Text(eval_cmd.to_string())).await;

        while *state_handle.is_running.lock().unwrap() {
            match tokio::time::timeout(Duration::from_secs(1), ws.next()).await {
                Ok(Some(Ok(Message::Text(raw)))) => {
                    if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                        if msg.get("method").and_then(|m| m.as_str()) == Some("Runtime.consoleAPICalled") {
                            if let Some(args) = msg.pointer("/params/args").and_then(|a| a.as_array()) {
                                for arg in args {
                                    if let Some(val) = arg.get("value").and_then(|v| v.as_str()) {
                                        if let Some(json_str) = val.strip_prefix("[QUEST_UI]") {
                                            if let Ok(payload) = serde_json::from_str::<QuestPayload>(json_str) {
                                                if payload.status == "NEED_REAL_GAME" {
                                                    if let Some(app_id) = &payload.app_id {
                                                        let app_name = payload.app_name.clone().unwrap_or_else(|| "Game".into());
                                                        let rel_exe = fetch_exe_online(app_id, &app_name).await;
                                                        cleanup_dummy(&state_handle);
                                                        if let Ok((child, dir, base)) = spawn_dummy_game(app_id, &rel_exe) {
                                                            *state_handle.dummy_proc.lock().unwrap() = Some(child);
                                                            *state_handle.dummy_dir.lock().unwrap() = Some(dir);
                                                            let mut updated = payload.clone();
                                                            updated.detail = Some(format!("Running native process '{}' for {}...", base, app_name));
                                                            let _ = app_clone.emit("quest-ui", updated);
                                                            continue;
                                                        }
                                                    }
                                                } else if matches!(payload.status.as_str(), "QUEST_DONE" | "EMPTY" | "ALL_DONE" | "ERROR") {
                                                    cleanup_dummy(&state_handle);
                                                }

                                                let done = matches!(payload.status.as_str(), "EMPTY" | "ALL_DONE" | "ERROR" | "STOPPED");
                                                let _ = app_clone.emit("quest-ui", payload);
                                                if done {
                                                    *state_handle.is_running.lock().unwrap() = false;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(_))) | Ok(None) => break,
                Err(_) => continue,
            }
        }

        cleanup_dummy(&state_handle);
        *state_handle.is_running.lock().unwrap() = false;
        let _ = ws.close(None).await;
    });

    Ok(())
}

fn main() {
    tauri::Builder::default()
        .manage(AppState {
            dummy_proc: Mutex::new(None),
            dummy_dir: Mutex::new(None),
            active_port: Mutex::new(9222),
            is_running: Mutex::new(false),
        })
        .invoke_handler(tauri::generate_handler![
            check_setup,
            start_quests,
            claim_rewards,
            stop_quests
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                let state = window.state::<AppState>();
                *state.is_running.lock().unwrap() = false;
                cleanup_dummy(&state);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
