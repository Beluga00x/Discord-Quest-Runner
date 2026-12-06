import json
import os
import subprocess
import threading
import time
import urllib.request
import tkinter as tk
from tkinter import messagebox, ttk

# Install dependency first: pip install websocket-client
import websocket

APPDATA = os.getenv("APPDATA", "")
LOCALAPPDATA = os.getenv("LOCALAPPDATA", "")
DISCORD_SETTINGS_PATH = os.path.join(APPDATA, "discord", "settings.json")
DISCORD_UPDATER_PATH = os.path.join(LOCALAPPDATA, "Discord", "Update.exe")
DEBUG_PORT = 9222

EMBEDDED_QUEST_SCRIPT = r"""
(() => {
    if (window.__questRunnerActive) {
        console.log("[QUEST_UI]" + JSON.stringify({
            status: "INFO",
            questName: "Already Running",
            percent: 0,
            completed: 0,
            total: 0,
            detail: "Quest runner is already active in background."
        }));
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
        console.log("[QUEST_UI]" + JSON.stringify({
            status: "STOPPED",
            questName: "Stopped",
            percent: 0,
            completed: 0,
            total: 0,
            detail: "Stopped and restored Discord state."
        }));
    };

    delete window.$;
    let wpRequire = webpackChunkdiscord_app.push([[Symbol()], {}, r => r]);
    webpackChunkdiscord_app.pop();

    let ApplicationStreamingStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getStreamerActiveStreamMetadata).exports.A;
    let RunningGameStore = Object.values(wpRequire.c).find(x => x?.exports?.Ay?.getRunningGames).exports.Ay;
    let QuestsStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getQuest).exports.A;
    let ChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getAllThreadsForParent).exports.A;
    let GuildChannelStore = Object.values(wpRequire.c).find(x => x?.exports?.A?.__proto__?.getSFWDefaultChannel).exports.A;
    let FluxDispatcher = Object.values(wpRequire.c).find(x => x?.exports?.h?.__proto__?.flushWaitQueue).exports.h;
    let api = Object.values(wpRequire.c).find(x => x?.exports?.Bo?.get).exports.Bo;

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
        console.log("[QUEST_UI]" + JSON.stringify({
            status,
            questName,
            percent: Math.min(100, Math.max(0, Number(percent.toFixed(1)))),
            completed: completedQuests,
            total: totalQuests,
            detail
        }));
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
            };
            fn();
        } else if (taskName === "PLAY_ON_DESKTOP") {
            if (!isApp) {
                reportUI("ERROR", questName, 0, "Requires Discord Desktop App.");
                doJob();
            } else {
                api.get({ url: `/applications/public?application_ids=${applicationId}` }).then(res => {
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
                });
            }
        } else if (taskName === "STREAM_ON_DESKTOP") {
            if (!isApp) {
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
            const channelId = ChannelStore.getSortedPrivateChannels()[0]?.id ??
                Object.values(GuildChannelStore.getAllGuilds()).find(x => x != null && x.VOCAL.length > 0).VOCAL[0].channel.id;
            const streamKey = `call:${channelId}:1`;

            let fn = async () => {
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
            };
            fn();
        }
    };
    doJob();
})();
"""


def ensure_devtools_setting() -> bool:
    os.makedirs(os.path.dirname(DISCORD_SETTINGS_PATH), exist_ok=True)
    data = {}

    if os.path.exists(DISCORD_SETTINGS_PATH):
        try:
            with open(DISCORD_SETTINGS_PATH, "r", encoding="utf-8") as f:
                data = json.load(f)
        except (json.JSONDecodeError, OSError):
            data = {}

    key = "DANGEROUS_ENABLE_DEVTOOLS_ONLY_ENABLE_IF_YOU_KNOW_WHAT_YOURE_DOING"
    if data.get(key) is True:
        return False

    data[key] = True
    with open(DISCORD_SETTINGS_PATH, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
    return True


def is_discord_running() -> bool:
    try:
        output = subprocess.check_output(
            ["tasklist", "/FI", "IMAGENAME eq Discord.exe"],
            creationflags=subprocess.CREATE_NO_WINDOW,
            text=True,
        )
        return "Discord.exe" in output
    except Exception:
        return False


def is_debug_port_open() -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{DEBUG_PORT}/json", timeout=1) as resp:
            return resp.status == 200
    except Exception:
        return False


def get_discord_ws_url():
    with urllib.request.urlopen(f"http://127.0.0.1:{DEBUG_PORT}/json", timeout=2) as resp:
        targets = json.loads(resp.read().decode("utf-8"))
    return next(
        (
            t.get("webSocketDebuggerUrl")
            for t in targets
            if t.get("type") == "page" and "discord.com" in t.get("url", "")
        ),
        None,
    )


def send_stop_signal_to_discord():
    """Sends window.__stopQuestRunner() over CDP so all hooks and timers clean up immediately."""
    try:
        ws_url = get_discord_ws_url()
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


def restart_discord_with_debug():
    subprocess.run(
        ["taskkill", "/F", "/IM", "Discord.exe"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    time.sleep(2)

    if not os.path.exists(DISCORD_UPDATER_PATH):
        raise FileNotFoundError(f"Discord executable not found at: {DISCORD_UPDATER_PATH}")

    subprocess.Popen(
        [
            DISCORD_UPDATER_PATH,
            "--processStart",
            "Discord.exe",
            f"--process-start-args=--remote-debugging-port={DEBUG_PORT} --remote-allow-origins=*",
        ],
        creationflags=subprocess.CREATE_NO_WINDOW,
    )


class QuestRunnerApp(tk.Tk):
    def __init__(self):
        super().__init__()
        self.title("Discord Quest Auto Runner")
        self.geometry("450x315")
        self.resizable(False, False)
        self.configure(bg="#1e1f22")

        self.is_running = False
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
        ).pack(pady=(20, 6))

        tk.Label(
            self,
            text="Accept your quests in Discord first, then click START below.",
            font=("Segoe UI", 10),
            fg="#b5bac1",
            bg="#1e1f22",
            justify="center",
        ).pack(pady=(0, 16))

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
        self.start_btn.pack(pady=(0, 16))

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
        ).pack(pady=(8, 0))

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
            modified = ensure_devtools_setting()
            if modified or not is_debug_port_open():
                self.detail_var.set(
                    "settings.json updated. Discord restart required."
                    if modified
                    else "Discord restart required."
                )
                prompt_msg = (
                    "Discord needs to restart to apply settings. Restart Discord now?"
                    if is_discord_running()
                    else "Discord is not running. Launch Discord now?"
                )
                if messagebox.askyesno("Restart Discord", prompt_msg):
                    self._restart_discord_async()
            else:
                self.detail_var.set("Ready. Accept your quests in Discord and press START.")
        except Exception as e:
            self.detail_var.set(f"Setup error: {e}")

    def _restart_discord_async(self):
        self.start_btn.config(state="disabled")
        self.detail_var.set("Restarting Discord...")

        def worker():
            try:
                restart_discord_with_debug()
                for _ in range(20):
                    if is_debug_port_open():
                        break
                    time.sleep(1)
                self.after(
                    0,
                    lambda: self.detail_var.set(
                        "Discord restarted! Accept your quests and press START."
                    ),
                )
            except Exception as e:
                self.after(0, lambda: messagebox.showerror("Error", str(e)))
                self.after(0, lambda: self.detail_var.set("Failed to restart Discord."))
            finally:
                self.after(0, lambda: self.start_btn.config(state="normal"))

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
        else:
            self.quest_name_var.set(f"Active Quest: {quest_name}")
            self.progress_info_var.set(f"Progress: {percent}%   |   Completed: {completed} / {total}")
            self.progress_bar["value"] = percent
            self.detail_var.set(detail)

    def _on_start_click(self):
        if not is_debug_port_open():
            if messagebox.askyesno(
                "Restart Discord",
                "Discord is not ready yet. Restart Discord now to apply settings?",
            ):
                self._restart_discord_async()
            return

        if self.is_running:
            return

        self.is_running = True
        self.start_btn.config(state="disabled", text="RUNNING...")
        self.detail_var.set("Detecting accepted quests...")

        def worker():
            try:
                ws_url = get_discord_ws_url()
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
                                    if data.get("status") in ("EMPTY", "ALL_DONE"):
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
