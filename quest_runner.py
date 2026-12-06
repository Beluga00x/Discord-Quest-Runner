import glob
import json
import os
import socket
import subprocess
import threading
import time
import urllib.request
import winreg
import tkinter as tk
from tkinter import messagebox, ttk

# Install dependency first: pip install websocket-client
import websocket

APPDATA = os.getenv("APPDATA", "")
LOCALAPPDATA = os.getenv("LOCALAPPDATA", "")
CANDIDATE_PORTS = [9222, 9223, 9229, 9333, 9444]
ACTIVE_DEBUG_PORT = 9222

DISCORD_VARIANTS = [
    {
        "name": "Discord",
        "exe": "Discord.exe",
        "reg_key": r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Discord",
        "settings": os.path.join(APPDATA, "discord", "settings.json"),
        "base_dir": os.path.join(LOCALAPPDATA, "Discord"),
    },
    {
        "name": "Discord PTB",
        "exe": "DiscordPTB.exe",
        "reg_key": r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DiscordPTB",
        "settings": os.path.join(APPDATA, "discordptb", "settings.json"),
        "base_dir": os.path.join(LOCALAPPDATA, "DiscordPTB"),
    },
    {
        "name": "Discord Canary",
        "exe": "DiscordCanary.exe",
        "reg_key": r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DiscordCanary",
        "settings": os.path.join(APPDATA, "discordcanary", "settings.json"),
        "base_dir": os.path.join(LOCALAPPDATA, "DiscordCanary"),
    },
]

EMBEDDED_QUEST_SCRIPT = r"""
(() => {
    const sendUI = (status, questName, percent, completed, total, detail = "") => {
        console.log("[QUEST_UI]" + JSON.stringify({
            status,
            questName,
            percent: Math.min(100, Math.max(0, Number(Number(percent || 0).toFixed(1)))),
            completed: completed || 0,
            total: total || 0,
            detail
        }));
    };

    try {
        if (window.__questRunnerActive) {
            sendUI("INFO", "Already Running", 0, 0, 0, "Quest runner is already active in background.");
            return;
        }
        window.__questRunnerActive = true;
        window.__questRunnerCancelled = false;
        window.__questCleanupFns = [];

        window.__stopQuestRunner = () => {
            window.__questRunnerCancelled = true;
            window.__questRunnerActive = false;
            while (window.__questCleanupFns.length > 0) {
                const fn = window.__questCleanupFns.pop();
                try { fn(); } catch (_) {}
            }
            sendUI("STOPPED", "Stopped", 0, 0, 0, "Stopped and restored Discord state.");
        };

        delete window.$;
        if (typeof webpackChunkdiscord_app === "undefined") {
            window.__questRunnerActive = false;
            sendUI("ERROR", "Load Error", 0, 0, 0, "Discord app modules not ready yet. Wait 5 seconds and try again.");
            return;
        }

        let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
        webpackChunkdiscord_app.pop();
        const modules = Object.values(wpRequire.c);

        const findExport = (predicate) => {
            for (const m of modules) {
                if (!m || !m.exports) continue;
                for (const key of Object.keys(m.exports)) {
                    const val = m.exports[key];
                    if (val && predicate(val)) return val;
                }
            }
            return null;
        };

        let ApplicationStreamingStore = findExport(x => x?.__proto__?.getStreamerActiveStreamMetadata);
        let RunningGameStore = findExport(x => x?.getRunningGames && x?.getGameForPID);
        let QuestsStore = findExport(x => x?.__proto__?.getQuest && x?.quests);
        let ChannelStore = findExport(x => x?.__proto__?.getAllThreadsForParent || x?.getSortedPrivateChannels);
        let GuildChannelStore = findExport(x => x?.__proto__?.getSFWDefaultChannel || x?.getAllGuilds);
        let FluxDispatcher = findExport(x => x?.__proto__?.flushWaitQueue && x?.dispatch && x?.subscribe);

        // Find the module that exports getAPIBaseURL alongside the REST client (get, post, put, patch, del)
        let api = null;
        for (const m of modules) {
            if (!m || !m.exports) continue;
            const vals = Object.values(m.exports);
            const hasBaseUrlFn = vals.some(v => typeof v === "function" && v.name === "getAPIBaseURL") ||
                                 Object.keys(m.exports).some(k => {
                                     try { return String(m.exports[k]).includes("/api/v"); } catch (_) { return false; }
                                 });
            if (hasBaseUrlFn) {
                const client = vals.find(v => v && typeof v === "object" && typeof v.get === "function" && typeof v.post === "function" && typeof v.del === "function");
                if (client) {
                    api = client;
                    break;
                }
            }
        }
        if (!api) {
            api = modules.find(x => x?.exports?.Bo?.get && x?.exports?.Bo?.post)?.exports?.Bo
                ?? findExport(x => typeof x === "object" && typeof x?.get === "function" && typeof x?.post === "function" && typeof x?.patch === "function" && typeof x?.put === "function" && typeof x?.del === "function");
        }

        if (!QuestsStore || !FluxDispatcher || !api) {
            window.__questRunnerActive = false;
            sendUI("ERROR", "Module Error", 0, 0, 0, "Could not locate Discord internal stores. Restart Discord and retry.");
            return;
        }

        const supportedTasks = ["WATCH_VIDEO", "PLAY_ON_DESKTOP", "STREAM_ON_DESKTOP", "PLAY_ACTIVITY", "WATCH_VIDEO_ON_MOBILE"];
        let quests = [...QuestsStore.quests.values()].filter(
            x => x.userStatus?.enrolledAt &&
                 !x.userStatus?.completedAt &&
                 new Date(x.config.expiresAt).getTime() > Date.now() &&
                 supportedTasks.find(y => Object.keys((x.config.taskConfig ?? x.config.taskConfigV2).tasks).includes(y))
        );

        let isApp = typeof DiscordNative !== "undefined";
        const totalQuests = quests.length;
        let completedQuests = 0;

        const fmtTime = (sec) => {
            const s = Math.max(0, Math.floor(sec));
            const m = Math.floor(s / 60);
            const rem = s % 60;
            return `${String(m).padStart(2, "0")}:${String(rem).padStart(2, "0")}`;
        };

        const reportUI = (status, questName, percent, detail = "") => {
            if (window.__questRunnerCancelled && status !== "STOPPED") return;
            sendUI(status, questName, percent, completedQuests, totalQuests, detail);
        };

        if (totalQuests === 0) {
            window.__questRunnerActive = false;
            reportUI("EMPTY", "None", 0, "No active accepted quests found.");
            return;
        }

        let doJob = function() {
            if (window.__questRunnerCancelled) return;

            const quest = quests.pop();
            if (!quest) {
                window.__questRunnerActive = false;
                reportUI("ALL_DONE", "All Quests Completed", 100, "Finished all accepted quests.");
                return;
            }

            const pid = Math.floor(Math.random() * 30000) + 1000;
            const questName = quest.config.messages.questName;
            const taskConfig = quest.config.taskConfig ?? quest.config.taskConfigV2;
            const taskName = supportedTasks.find(x => taskConfig.tasks[x] != null);
            const taskData = taskConfig.tasks[taskName];
            const applicationId = quest.config.application?.id ?? taskData.applications?.[0]?.id;
            const secondsNeeded = taskData.target;
            let secondsDone = quest.userStatus?.progress?.[taskName]?.value ?? 0;

            reportUI("RUNNING", questName, (secondsDone / secondsNeeded) * 100, `${fmtTime(secondsDone)} / ${fmtTime(secondsNeeded)} (${taskName})`);

            if (taskName === "WATCH_VIDEO" || taskName === "WATCH_VIDEO_ON_MOBILE") {
                const speed = 7;
                let completed = false;
                let fn = async () => {
                    try {
                        while (!window.__questRunnerCancelled) {
                            const remaining = Math.min(speed, secondsNeeded - secondsDone);
                            await new Promise(resolve => setTimeout(resolve, remaining * 1000));
                            if (window.__questRunnerCancelled) return;

                            const timestamp = secondsDone + speed;
                            const res = await api.post({
                                url: `/quests/${quest.id}/video-progress`,
                                body: { timestamp: Math.min(secondsNeeded, timestamp + Math.random()) }
                            });
                            if (window.__questRunnerCancelled) return;

                            completed = res.body.completed_at != null;
                            secondsDone = Math.min(secondsNeeded, timestamp);

                            reportUI("RUNNING", questName, (secondsDone / secondsNeeded) * 100, `Video: ${fmtTime(secondsDone)} / ${fmtTime(secondsNeeded)}`);

                            if (timestamp >= secondsNeeded) break;
                        }
                        if (window.__questRunnerCancelled) return;
                        if (!completed) {
                            await api.post({
                                url: `/quests/${quest.id}/video-progress`,
                                body: { timestamp: secondsNeeded }
                            });
                        }
                        completedQuests++;
                        reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                        doJob();
                    } catch (err) {
                        reportUI("ERROR", questName, (secondsDone / secondsNeeded) * 100, `Video error: ${err?.message || err}`);
                    }
                };
                fn();
            } else if (taskName === "PLAY_ON_DESKTOP") {
                if (!isApp || !RunningGameStore) {
                    reportUI("ERROR", questName, 0, "Requires Discord Desktop App.");
                    doJob();
                } else {
                    Promise.resolve(api.get({ url: `/applications/public?application_ids=${applicationId}` })).then(res => {
                        if (window.__questRunnerCancelled) return;

                        const appData = res.body[0];
                        const exeName = appData.executables?.find(x => x.os === "win32")?.name?.replace(">", "") ?? appData.name.replace(/[\/\\:*?"<>|]/g, "");

                        const fakeGame = {
                            cmdLine: `C:\\Program Files\\${appData.name}\\${exeName}`,
                            exeName,
                            exePath: `c:/program files/${appData.name.toLowerCase()}/${exeName}`,
                            hidden: false,
                            isLauncher: false,
                            id: applicationId,
                            name: appData.name,
                            pid: pid,
                            pidPath: [pid],
                            processName: appData.name,
                            start: Date.now(),
                        };
                        const realGames = RunningGameStore.getRunningGames();
                        const fakeGames = [fakeGame];
                        const realGetRunningGames = RunningGameStore.getRunningGames;
                        const realGetGameForPID = RunningGameStore.getGameForPID;
                        RunningGameStore.getRunningGames = () => fakeGames;
                        RunningGameStore.getGameForPID = (p) => fakeGames.find(x => x.pid === p);
                        FluxDispatcher.dispatch({ type: "RUNNING_GAMES_CHANGE", removed: realGames, added: [fakeGame], games: fakeGames });

                        let lastSyncedSeconds = secondsDone;
                        let lastSyncTimestamp = Date.now();
                        let finished = false;

                        const cleanup = () => {
                            if (finished) return;
                            finished = true;
                            clearInterval(pollTimer);
                            RunningGameStore.getRunningGames = realGetRunningGames;
                            RunningGameStore.getGameForPID = realGetGameForPID;
                            FluxDispatcher.dispatch({ type: "RUNNING_GAMES_CHANGE", removed: [fakeGame], added: [], games: [] });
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

                        let onHeartbeat = data => {
                            if (window.__questRunnerCancelled) {
                                cleanup();
                                return;
                            }
                            const liveQuest = QuestsStore.getQuest(quest.id);
                            const val = readProgress(data?.userStatus) || readProgress(liveQuest?.userStatus);
                            if (val > lastSyncedSeconds) {
                                lastSyncedSeconds = val;
                                lastSyncTimestamp = Date.now();
                            }
                            if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                                cleanup();
                                completedQuests++;
                                reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                                doJob();
                            }
                        };
                        FluxDispatcher.subscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHeartbeat);

                        const pollTimer = setInterval(() => {
                            if (window.__questRunnerCancelled) {
                                cleanup();
                                return;
                            }
                            const liveQuest = QuestsStore.getQuest(quest.id);
                            const storeVal = readProgress(liveQuest?.userStatus);
                            if (storeVal > lastSyncedSeconds) {
                                lastSyncedSeconds = storeVal;
                                lastSyncTimestamp = Date.now();
                            }

                            if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                                cleanup();
                                completedQuests++;
                                reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                                doJob();
                                return;
                            }

                            const elapsedSinceSync = Math.min(60, (Date.now() - lastSyncTimestamp) / 1000);
                            const estimatedSeconds = Math.min(secondsNeeded - 1, lastSyncedSeconds + elapsedSinceSync);
                            const pct = (estimatedSeconds / secondsNeeded) * 100;
                            reportUI("RUNNING", questName, pct, `Playing ${appData.name}: ${fmtTime(estimatedSeconds)} / ${fmtTime(secondsNeeded)}`);
                        }, 1000);
                    }).catch(err => {
                        reportUI("ERROR", questName, 0, `API error: ${err?.message || err}`);
                    });
                }
            } else if (taskName === "STREAM_ON_DESKTOP") {
                if (!isApp || !ApplicationStreamingStore) {
                    reportUI("ERROR", questName, 0, "Requires Discord Desktop App.");
                    doJob();
                } else {
                    let realFunc = ApplicationStreamingStore.getStreamerActiveStreamMetadata;
                    ApplicationStreamingStore.getStreamerActiveStreamMetadata = () => ({
                        id: applicationId,
                        pid,
                        sourceName: null
                    });

                    let lastSyncedSeconds = secondsDone;
                    let lastSyncTimestamp = Date.now();
                    let finished = false;

                    const cleanup = () => {
                        if (finished) return;
                        finished = true;
                        clearInterval(pollTimer);
                        ApplicationStreamingStore.getStreamerActiveStreamMetadata = realFunc;
                        FluxDispatcher.unsubscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHeartbeat);
                    };
                    window.__questCleanupFns.push(cleanup);

                    const readProgress = (statusObj) => {
                        if (!statusObj) return lastSyncedSeconds;
                        if (quest.config.configVersion === 1) {
                            return statusObj.streamProgressSeconds ?? lastSyncedSeconds;
                        }
                        return statusObj.progress?.STREAM_ON_DESKTOP?.value ?? lastSyncedSeconds;
                    };

                    let onHeartbeat = data => {
                        if (window.__questRunnerCancelled) {
                            cleanup();
                            return;
                        }
                        const liveQuest = QuestsStore.getQuest(quest.id);
                        const val = readProgress(data?.userStatus) || readProgress(liveQuest?.userStatus);
                        if (val > lastSyncedSeconds) {
                            lastSyncedSeconds = val;
                            lastSyncTimestamp = Date.now();
                        }
                        if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                            cleanup();
                            completedQuests++;
                            reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                            doJob();
                        }
                    };
                    FluxDispatcher.subscribe("QUESTS_SEND_HEARTBEAT_SUCCESS", onHeartbeat);

                    const pollTimer = setInterval(() => {
                        if (window.__questRunnerCancelled) {
                            cleanup();
                            return;
                        }
                        const liveQuest = QuestsStore.getQuest(quest.id);
                        const storeVal = readProgress(liveQuest?.userStatus);
                        if (storeVal > lastSyncedSeconds) {
                            lastSyncedSeconds = storeVal;
                            lastSyncTimestamp = Date.now();
                        }

                        if (lastSyncedSeconds >= secondsNeeded || liveQuest?.userStatus?.completedAt) {
                            cleanup();
                            completedQuests++;
                            reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                            doJob();
                            return;
                        }

                        const elapsedSinceSync = Math.min(60, (Date.now() - lastSyncTimestamp) / 1000);
                        const estimatedSeconds = Math.min(secondsNeeded - 1, lastSyncedSeconds + elapsedSinceSync);
                        const pct = (estimatedSeconds / secondsNeeded) * 100;
                        reportUI("RUNNING", questName, pct, `Streaming (need 1+ viewer): ${fmtTime(estimatedSeconds)} / ${fmtTime(secondsNeeded)}`);
                    }, 1000);
                }
            } else if (taskName === "PLAY_ACTIVITY") {
                const channelId = ChannelStore?.getSortedPrivateChannels?.()[0]?.id ??
                    Object.values(GuildChannelStore?.getAllGuilds?.() || {}).find(x => x != null && x.VOCAL?.length > 0)?.VOCAL?.[0]?.channel?.id;
                const streamKey = `call:${channelId}:1`;

                let fn = async () => {
                    try {
                        while (!window.__questRunnerCancelled) {
                            const res = await api.post({
                                url: `/quests/${quest.id}/heartbeat`,
                                body: { stream_key: streamKey, terminal: false }
                            });
                            if (window.__questRunnerCancelled) return;

                            const progress = res.body.progress.PLAY_ACTIVITY.value;
                            reportUI("RUNNING", questName, (progress / secondsNeeded) * 100, `Activity: ${fmtTime(progress)} / ${fmtTime(secondsNeeded)}`);

                            await new Promise(resolve => setTimeout(resolve, 20 * 1000));
                            if (window.__questRunnerCancelled) return;

                            if (progress >= secondsNeeded) {
                                await api.post({
                                    url: `/quests/${quest.id}/heartbeat`,
                                    body: { stream_key: streamKey, terminal: true }
                                });
                                break;
                            }
                        }
                        if (window.__questRunnerCancelled) return;
                        completedQuests++;
                        reportUI("QUEST_DONE", questName, 100, "Quest completed!");
                        doJob();
                    } catch (err) {
                        reportUI("ERROR", questName, 0, `Activity error: ${err?.message || err}`);
                    }
                };
                fn();
            }
        };
        doJob();
    } catch (fatalErr) {
        window.__questRunnerActive = false;
        sendUI("ERROR", "Script Error", 0, 0, 0, fatalErr?.message || String(fatalErr));
    }
})();
"""


def get_running_process_path(exe_name: str):
    try:
        ps_cmd = (
            f"Get-Process -Name '{os.path.splitext(exe_name)[0]}' -ErrorAction SilentlyContinue "
            "| Select-Object -First 1 -ExpandProperty Path"
        )
        out = subprocess.check_output(
            ["powershell", "-NoProfile", "-Command", ps_cmd],
            creationflags=subprocess.CREATE_NO_WINDOW,
            text=True,
            timeout=3,
        ).strip()
        if out and os.path.exists(out):
            return out
    except Exception:
        pass
    return None


def get_registry_install_dir(reg_key: str):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, reg_key) as key:
            val, _ = winreg.QueryValueEx(key, "InstallLocation")
            if val and os.path.exists(val):
                return val
    except Exception:
        pass
    return None


def find_latest_discord_exe(base_dir: str, exe_name: str):
    if not base_dir or not os.path.exists(base_dir):
        return None
    app_dirs = sorted(glob.glob(os.path.join(base_dir, "app-*")), reverse=True)
    for folder in app_dirs:
        candidate = os.path.join(folder, exe_name)
        if os.path.exists(candidate):
            return candidate
    direct = os.path.join(base_dir, exe_name)
    return direct if os.path.exists(direct) else None


def detect_discord_install():
    for v in DISCORD_VARIANTS:
        if is_process_running(v["exe"]):
            running_path = get_running_process_path(v["exe"])
            if running_path:
                parent_dir = os.path.dirname(os.path.dirname(running_path))
                latest = find_latest_discord_exe(parent_dir, v["exe"])
                return v, (latest or running_path)

            exe_path = find_latest_discord_exe(v["base_dir"], v["exe"])
            if exe_path:
                return v, exe_path

    for v in DISCORD_VARIANTS:
        exe_path = find_latest_discord_exe(v["base_dir"], v["exe"])
        if exe_path:
            return v, exe_path

        reg_dir = get_registry_install_dir(v["reg_key"])
        if reg_dir:
            exe_path = find_latest_discord_exe(reg_dir, v["exe"])
            if exe_path:
                return v, exe_path

    return DISCORD_VARIANTS[0], None


def ensure_devtools_setting(settings_path: str) -> bool:
    os.makedirs(os.path.dirname(settings_path), exist_ok=True)
    data = {}

    if os.path.exists(settings_path):
        try:
            with open(settings_path, "r", encoding="utf-8") as f:
                data = json.load(f)
        except (json.JSONDecodeError, OSError):
            data = {}

    key = "DANGEROUS_ENABLE_DEVTOOLS_ONLY_ENABLE_IF_YOU_KNOW_WHAT_YOURE_DOING"
    if data.get(key) is True:
        return False

    data[key] = True
    with open(settings_path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
    return True


def is_process_running(exe_name: str) -> bool:
    try:
        output = subprocess.check_output(
            ["tasklist", "/FI", f"IMAGENAME eq {exe_name}"],
            creationflags=subprocess.CREATE_NO_WINDOW,
            text=True,
        )
        return exe_name.lower() in output.lower()
    except Exception:
        return False


def is_any_discord_running() -> bool:
    return any(is_process_running(v["exe"]) for v in DISCORD_VARIANTS)


def find_ready_discord_ws_url():
    global ACTIVE_DEBUG_PORT
    ports_to_check = [ACTIVE_DEBUG_PORT] + [p for p in CANDIDATE_PORTS if p != ACTIVE_DEBUG_PORT]
    for port in ports_to_check:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=0.8) as resp:
                if resp.status == 200:
                    targets = json.loads(resp.read().decode("utf-8"))
                    for t in targets:
                        url = t.get("url", "")
                        if t.get("type") == "page" and "discord.com" in url and t.get("webSocketDebuggerUrl"):
                            ACTIVE_DEBUG_PORT = port
                            return t.get("webSocketDebuggerUrl")
        except Exception:
            continue
    return None


def pick_free_port() -> int:
    for port in CANDIDATE_PORTS:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
            if s.connect_ex(("127.0.0.1", port)) != 0:
                return port
    return 9222


def send_stop_signal_to_discord():
    try:
        ws_url = find_ready_discord_ws_url()
        if not ws_url:
            return
        ws = websocket.create_connection(ws_url, timeout=2, suppress_origin=True)
        try:
            ws.send(
                json.dumps(
                    {
                        "id": 999,
                        "method": "Runtime.evaluate",
                        "params": {
                            "expression": "if (typeof window.__stopQuestRunner === 'function') { window.__stopQuestRunner(); }",
                            "userGesture": True,
                            "awaitPromise": False,
                        },
                    }
                )
            )
            ws.recv()
        finally:
            ws.close()
    except Exception:
        pass


def launch_detached_process(cmd: list, cwd: str = None):
    DETACHED_PROCESS = 0x00000008
    CREATE_NEW_PROCESS_GROUP = 0x00000200
    CREATE_BREAKAWAY_FROM_JOB = 0x01000000

    env = os.environ.copy()
    for var in ["_MEIPASS2", "TCL_LIBRARY", "TK_LIBRARY", "PYTHONHOME", "PYTHONPATH"]:
        env.pop(var, None)

    subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        close_fds=True,
        creationflags=DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB,
    )


def restart_discord_with_debug():
    global ACTIVE_DEBUG_PORT
    variant, direct_exe = detect_discord_install()
    ensure_devtools_setting(variant["settings"])

    for v in DISCORD_VARIANTS:
        subprocess.run(
            ["taskkill", "/F", "/T", "/IM", v["exe"]],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )

    for _ in range(20):
        if not is_any_discord_running():
            break
        time.sleep(0.5)
    time.sleep(1.5)

    lockfile = os.path.join(os.path.dirname(variant["settings"]), "lockfile")
    if os.path.exists(lockfile):
        try:
            os.remove(lockfile)
        except OSError:
            pass

    port = pick_free_port()
    ACTIVE_DEBUG_PORT = port

    if direct_exe and os.path.exists(direct_exe):
        launch_detached_process(
            [
                direct_exe,
                f"--remote-debugging-port={port}",
                "--remote-allow-origins=*",
            ],
            cwd=os.path.dirname(direct_exe),
        )
    else:
        updater = os.path.join(variant["base_dir"], "Update.exe")
        if not os.path.exists(updater):
            raise FileNotFoundError(
                "Discord installation could not be found on this PC. Please open Discord manually first and try again."
            )
        launch_detached_process(
            [
                updater,
                "--processStart",
                variant["exe"],
                f"--process-start-args=--remote-debugging-port={port} --remote-allow-origins=*",
            ],
            cwd=variant["base_dir"],
        )


class QuestRunnerApp(tk.Tk):
    def __init__(self):
        super().__init__()
        self.title("Discord Quest Auto Runner")
        self.geometry("450x325")
        self.resizable(False, False)
        self.configure(bg="#1e1f22")

        self.is_running = False
        self.is_restarting = False
        self.active_ws = None

        self._build_ui()
        self.protocol("WM_DELETE_WINDOW", self._on_close)
        self.after(250, self._check_first_time_setup)

    def _build_ui(self):
        tk.Label(
            self,
            text="Discord Quest Auto Runner",
            font=("Segoe UI", 16, "bold"),
            fg="#ffffff",
            bg="#1e1f22",
        ).pack(pady=(18, 6))

        tk.Label(
            self,
            text="Accept your quests in Discord first, then click START below.",
            font=("Segoe UI", 10),
            fg="#b5bac1",
            bg="#1e1f22",
            justify="center",
        ).pack(pady=(0, 14))

        self.start_btn = tk.Button(
            self,
            text="START",
            font=("Segoe UI", 12, "bold"),
            fg="#ffffff",
            bg="#5865f2",
            activebackground="#4752c4",
            activeforeground="#ffffff",
            relief="flat",
            cursor="hand2",
            width=24,
            height=2,
            command=self._on_start_click,
        )
        self.start_btn.pack(pady=(0, 14))

        status_frame = tk.Frame(self, bg="#2b2d31", padx=14, pady=10)
        status_frame.pack(fill="x", padx=24)

        self.quest_name_var = tk.StringVar(value="Active Quest: Idle")
        tk.Label(
            status_frame,
            textvariable=self.quest_name_var,
            font=("Segoe UI", 10, "bold"),
            fg="#23a55a",
            bg="#2b2d31",
            anchor="w",
        ).pack(fill="x")

        self.progress_info_var = tk.StringVar(value="Progress: 0%   |   Completed: 0 / 0")
        tk.Label(
            status_frame,
            textvariable=self.progress_info_var,
            font=("Segoe UI", 9, "bold"),
            fg="#23a55a",
            bg="#2b2d31",
            anchor="w",
        ).pack(fill="x", pady=(4, 6))

        style = ttk.Style(self)
        style.theme_use("clam")
        style.configure(
            "Green.Horizontal.TProgressbar",
            troughcolor="#1e1f22",
            background="#23a55a",
            bordercolor="#1e1f22",
            lightcolor="#23a55a",
            darkcolor="#23a55a",
        )

        self.progress_bar = ttk.Progressbar(
            status_frame,
            style="Green.Horizontal.TProgressbar",
            orient="horizontal",
            length=370,
            mode="determinate",
            maximum=100,
        )
        self.progress_bar.pack(fill="x")

        self.detail_var = tk.StringVar(value="Ready.")
        tk.Label(
            self,
            textvariable=self.detail_var,
            font=("Segoe UI", 9),
            fg="#949ba4",
            bg="#1e1f22",
            wraplength=410,
        ).pack(pady=(10, 0))

    def _on_close(self):
        self.is_running = False
        self.detail_var.set("Stopping active quests...")
        self.update_idletasks()

        if self.active_ws:
            try:
                self.active_ws.close()
            except Exception:
                pass
            self.active_ws = None

        send_stop_signal_to_discord()
        self.destroy()

    def _check_first_time_setup(self):
        try:
            variant, _ = detect_discord_install()
            modified = ensure_devtools_setting(variant["settings"])
            ws_url = find_ready_discord_ws_url()

            if modified or not ws_url:
                self.detail_var.set(
                    "settings.json updated. Discord restart required."
                    if modified
                    else "Discord restart required."
                )
                prompt_msg = (
                    "Discord needs to restart to apply settings. Restart Discord now?"
                    if is_any_discord_running()
                    else "Discord is not running. Launch Discord now?"
                )
                if messagebox.askyesno("Restart Discord", prompt_msg):
                    self._restart_discord_async(auto_start_after=False)
            else:
                self.detail_var.set("Ready. Accept your quests in Discord and press START.")
        except Exception as e:
            self.detail_var.set(f"Setup error: {e}")

    def _restart_discord_async(self, auto_start_after: bool = False):
        if self.is_restarting:
            return
        self.is_restarting = True
        self.start_btn.config(state="disabled", text="RESTARTING...")
        self.detail_var.set("Restarting Discord, please wait...")

        def worker():
            try:
                restart_discord_with_debug()
                time.sleep(4)

                ws_url = None
                for i in range(45):
                    ws_url = find_ready_discord_ws_url()
                    if ws_url:
                        break
                    if i == 8:
                        self.after(
                            0,
                            lambda: self.detail_var.set("Waiting for Discord main window to load..."),
                        )
                    time.sleep(1)

                if ws_url:
                    time.sleep(2)
                    self.is_restarting = False
                    if auto_start_after:
                        self.after(0, self._begin_quest_execution)
                    else:
                        self.after(
                            0,
                            lambda: self.detail_var.set(
                                "Discord is ready! Accept your quests and press START."
                            ),
                        )
                        self.after(0, lambda: self.start_btn.config(state="normal", text="START"))
                else:
                    self.is_restarting = False
                    self.after(0, lambda: self.start_btn.config(state="normal", text="START"))
                    self.after(
                        0,
                        lambda: self.detail_var.set(
                            "Discord took too long to load. Wait until Discord opens, then click START."
                        ),
                    )
            except Exception as e:
                self.is_restarting = False
                self.after(0, lambda: messagebox.showerror("Error", str(e)))
                self.after(0, lambda: self.detail_var.set("Failed to restart Discord."))
                self.after(0, lambda: self.start_btn.config(state="normal", text="START"))

        threading.Thread(target=worker, daemon=True).start()

    def _update_quest_ui(self, payload: dict):
        status = payload.get("status", "")
        quest_name = payload.get("questName", "Unknown")
        percent = payload.get("percent", 0)
        completed = payload.get("completed", 0)
        total = payload.get("total", 0)
        detail = payload.get("detail", "")

        if status == "EMPTY":
            self.quest_name_var.set("Active Quest: None")
            self.progress_info_var.set("Progress: 0%   |   Completed: 0 / 0")
            self.progress_bar["value"] = 0
            self.detail_var.set("No accepted uncompleted quests found in Discord.")
        elif status == "ALL_DONE":
            self.quest_name_var.set("Active Quest: All Quests Completed!")
            self.progress_info_var.set(f"Progress: 100%   |   Completed: {completed} / {total}")
            self.progress_bar["value"] = 100
            self.detail_var.set("All quests finished! Claim your rewards in Discord.")
        elif status == "INFO":
            self.detail_var.set(detail)
        elif status == "ERROR":
            self.quest_name_var.set(f"Active Quest: {quest_name}")
            self.detail_var.set(detail)
        else:
            self.quest_name_var.set(f"Active Quest: {quest_name}")
            self.progress_info_var.set(f"Progress: {percent}%   |   Completed: {completed} / {total}")
            self.progress_bar["value"] = percent
            self.detail_var.set(detail)

    def _on_start_click(self):
        if self.is_running or self.is_restarting:
            return

        if not find_ready_discord_ws_url():
            self._restart_discord_async(auto_start_after=True)
            return

        self._begin_quest_execution()

    def _begin_quest_execution(self):
        if self.is_running:
            return

        self.is_running = True
        self.start_btn.config(state="disabled", text="RUNNING...")
        self.detail_var.set("Detecting accepted quests...")

        def worker():
            try:
                ws_url = find_ready_discord_ws_url()
                if not ws_url:
                    raise RuntimeError("Discord main window is still loading. Try again in a few seconds.")

                ws = websocket.create_connection(ws_url, timeout=5, suppress_origin=True)
                self.active_ws = ws
                ws.settimeout(1.0)

                ws.send(json.dumps({"id": 1, "method": "Runtime.enable"}))
                ws.send(
                    json.dumps(
                        {
                            "id": 2,
                            "method": "Runtime.evaluate",
                            "params": {
                                "expression": EMBEDDED_QUEST_SCRIPT,
                                "userGesture": True,
                                "awaitPromise": False,
                            },
                        }
                    )
                )

                while self.is_running:
                    try:
                        raw = ws.recv()
                        msg = json.loads(raw)
                        if msg.get("method") == "Runtime.consoleAPICalled":
                            args = msg.get("params", {}).get("args", [])
                            for arg in args:
                                val = str(arg.get("value", ""))
                                if val.startswith("[QUEST_UI]"):
                                    data = json.loads(val[len("[QUEST_UI]"):])
                                    self.after(0, lambda d=data: self._update_quest_ui(d))
                                    if data.get("status") in ("EMPTY", "ALL_DONE", "ERROR"):
                                        self.is_running = False
                    except websocket.WebSocketTimeoutException:
                        continue
                    except Exception:
                        break
            except Exception as e:
                if self.is_running:
                    self.after(0, lambda: messagebox.showerror("Error", str(e)))
                    self.after(0, lambda: self.detail_var.set("Execution failed."))
            finally:
                self.is_running = False
                if self.active_ws:
                    try:
                        self.active_ws.close()
                    except Exception:
                        pass
                    self.active_ws = None
                try:
                    self.after(0, lambda: self.start_btn.config(state="normal", text="START"))
                except Exception:
                    pass

        threading.Thread(target=worker, daemon=True).start()


if __name__ == "__main__":
    app = QuestRunnerApp()
    app.mainloop()
