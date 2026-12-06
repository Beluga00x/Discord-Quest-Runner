<div align="center">

# Discord Quest Auto Runner

A lightweight Windows desktop utility that automatically detects and completes accepted Discord Quests in the background with real-time progress tracking.

[![Download Latest Release](https://img.shields.io/badge/Download-DiscordQuestRunner.exe-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://github.com/Beluga00x/Discord-Quest-Runner/releases/latest/download/DiscordQuestRunner.exe)

</div>

---

## How to Use

1. **Download:** Click the **[Download DiscordQuestRunner.exe](https://github.com/Beluga00x/Discord-Quest-Runner/releases/latest/download/DiscordQuestRunner.exe)** button above.
2. **First-Time Setup:** Open `DiscordQuestRunner.exe`. If prompted, click **Yes** to restart Discord so the required settings apply.
3. **Accept Quests:** Open Discord, go to **Discover → Quests** (or **User Settings → Gift Inventory**), and accept the quests you want to complete.
4. **Run:** Click **START** in the application and wait for the progress bar to reach **100%**.
5. **Claim Rewards:** Once completed, return to Discord and click **Claim Reward** on your finished quests.

> **Note:** For `STREAM_ON_DESKTOP` quests, you must be streaming any window inside a voice channel with at least one other member present.

---

## Features

- **Automatic Setup:** Automatically configures `settings.json` (`DANGEROUS_ENABLE_DEVTOOLS_ONLY_ENABLE_IF_YOU_KNOW_WHAT_YOURE_DOING`) on first launch and prompts to restart Discord.
- **Silent Background Execution:** Runs without opening DevTools windows or requiring manual console pasting.
- **Multi-Quest Support:** Supports `WATCH_VIDEO`, `WATCH_VIDEO_ON_MOBILE`, `PLAY_ON_DESKTOP`, `STREAM_ON_DESKTOP`, and `PLAY_ACTIVITY` quests.
- **Real-Time Progress UI:** Displays the active quest name, live completion percentage, progress bar, and completed quest counter (`Completed: X / Y`).
- **Clean Auto-Stop on Exit:** Closing the application automatically stops all active timers and restores Discord's game/stream status.

---

## Build from Source

If you prefer running or building from the Python source code:

```bash
pip install websocket-client pyinstaller
pyinstaller --noconsole --onefile --name "DiscordQuestRunner" quest_runner.py
