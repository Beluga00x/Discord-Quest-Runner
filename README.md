<div align="center">

# 🐾 DISCORD QUEST RUNNER
### *Native Windows Discord Quest Automator — Built with Rust (Tauri) + Real-Time GitHub Sync*

[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-7c5cff?style=for-the-badge&logo=windows&logoColor=white)](#how-to-download)
[![Engine](https://img.shields.io/badge/Engine-Rust%20%2B%20Tauri%20v2-10b981?style=for-the-badge&logo=rust&logoColor=white)](#what-makes-nekoquest-different)
[![Live Sync](https://img.shields.io/badge/GitHub-Real--Time%20Sync-38bdf8?style=for-the-badge&logo=github&logoColor=white)](#how-to-use)

**[How to Download](#how-to-download)** • **[How to Use](#how-to-use)** • **[Key Features](#what-makes-nekoquest-different)**

</div>

---

> *"Native Windows process detection meets a sleek Quest Studio UI — zero Discord store spoofing, full pause/resume control, and manual GitHub updates on your terms."*

---

## 📦 How to Download

### ⚡ Fast Track — Prebuilt Windows EXE
1. Visit [NekoQuest Releases on GitHub](https://github.com/Beluga00x/Discord-Quest-Runner/releases).
2. Download the latest `DiscordQuestRunner.exe` asset from the release page.
3. Put `DiscordQuestRunner.exe` inside its own dedicated folder (for example, `C:\NekoQuest\`) so update swaps stay clean.

### 🛠️ Developer Route — Build From Source
1. Install **Rust**, **Cargo**, and **Tauri CLI** (`cargo install tauri-cli --version "^2.0.0"`).
2. Clone the repository and enter the project folder:
   ```powershell
   git clone [https://github.com/Beluga00x/Discord-Quest-Runner.git](https://github.com/Beluga00x/Discord-Quest-Runner.git)
   cd Discord-Quest-Runner

---

## 🎮 How to Use

1. **Launch NekoQuest:** Open `discord-quest-runner.exe` (or `DiscordQuestRunner.exe`).
2. **Connect to Discord:** If Discord isn't linked yet, hit **Restart** and confirm the restart prompt so NekoQuest can attach to Discord's local debug bridge.
3. **Accept Quests in Discord:** Open **Discover -> Quests** inside Discord and accept the quests you want to farm.
4. **Sync & Run:** Click **Sync** in NekoQuest, then press **Start All** — or click **Run** / **Resume** on any quest card in the queue.
5. **Collect Rewards:** Completed quests claim automatically when **Auto-Claim** is toggled on, or you can hit **Claim** / **Claim All** anytime.
6. **Stay Up to Date:** Watch for the release popup on startup or open **App Updates** in the left sidebar to inspect live repo status and trigger a manual update.

---

---

## ✨ What Makes BELUGA QUEST RUNNER Different

* **Silent Win32 Game Process Runner:** Spawns clean native Windows background processes (`HWND`) matched to each quest's Discord Application ID so Discord detects active gameplay natively.
* **Smart Queue & Pause/Resume Control:** Runs accepted quests sequentially, reads existing quest progress from Discord, and lets you pause or resume without breaking active sessions.
* **Auto-Claim & Interactive Fallback:** Automatically claims rewards when **Auto-Claim** is active, or opens the quest view in Discord when manual confirmation (like Captcha or platform choice) is needed.
* **Live GitHub Telemetry & Manual Updates:** Syncs with `Beluga00x/Discord-Quest-Runner` in real time using `ETag` caching and pops up when a newer release drops — letting you install updates manually on your own terms.
* **Controlled Discord Debug Bridge:** Prompts for your permission before restarting Discord with local debug port access.


