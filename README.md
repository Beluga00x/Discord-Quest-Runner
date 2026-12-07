<div align="center">

# 🐾 BELUGA QUEST RUNNER
### *Native Windows Discord Quest Automator — Built with Rust (Tauri) + Real-Time GitHub Sync*

[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-7c5cff?style=for-the-badge&logo=windows&logoColor=white)](#how-to-download)
[![Engine](https://img.shields.io/badge/Engine-Rust%20%2B%20Tauri%20v2-10b981?style=for-the-badge&logo=rust&logoColor=white)](#key-features)
[![Live Sync](https://img.shields.io/badge/GitHub-Real--Time%20Sync-38bdf8?style=for-the-badge&logo=github&logoColor=white)](#how-to-use)

**[How to Download](#how-to-download)** • **[How to Use](#how-to-use)** • **[Key Features](#key-features)**

</div>

---

> *"Native Windows process detection meets a sleek Quest Studio UI — zero Discord store spoofing, full pause/resume control, and manual GitHub updates on your terms."*

---

<a id="how-to-download"></a>
## 📦 How to Download

### ⚡ Fast Track — Prebuilt Windows EXE
1. Visit [BELUGA Quest Runner Releases on GitHub](https://github.com/Beluga00x/Discord-Quest-Runner/releases).
2. Download the latest `discord-quest-runner.exe` (or `DiscordQuestRunner.exe`) asset from the release page.
3. Put the `.exe` inside its own dedicated folder (for example, `C:\BELUGA\`) so update swaps stay clean.

### 🛠️ Developer Route — Build From Source
1. Install **Rust**, **Cargo**, and **Tauri CLI** (`cargo install tauri-cli --version "^2.0.0"`).
2. Clone the repository and enter the project folder:
   ```powershell
   git clone [https://github.com/Beluga00x/Discord-Quest-Runner.git](https://github.com/Beluga00x/Discord-Quest-Runner.git)
   cd Discord-Quest-Runner
   ```
3. Compile the release executable:
   ```powershell
   cargo tauri build --no-bundle
   ```
4. Grab your compiled binary at `src-tauri\target\release\discord-quest-runner.exe`.

---

<a id="how-to-use"></a>
## 🎮 How to Use

1. **Launch BELUGA:** Open `discord-quest-runner.exe` (or `DiscordQuestRunner.exe`).
2. **Connect to Discord:** If Discord isn't linked yet, hit **Restart** and confirm the restart prompt so BELUGA can attach to Discord's local debug bridge.
3. **Accept Quests in Discord:** Open **Discover -> Quests** inside Discord and accept the quests you want to farm.
4. **Sync & Run:** Click **Sync** in BELUGA (or wait for the automatic 5-second sync), then press **Start All** — or click **Run** / **Resume** on any quest card in the queue.
5. **Collect Rewards:** Completed quests claim automatically when **Auto-Claim** is toggled on, or you can claim rewards directly inside Discord (`Discover -> Quests`) if Captcha or interactive confirmation is required.
6. **Stay Up to Date:** Watch for the release popup on startup or open **App Updates** in the left sidebar to inspect live repo status and trigger a manual update.

---

<a id="key-features"></a>
## ✨ What Makes BELUGA QUEST RUNNER Different

* **Silent Win32 Game Process Runner:** Spawns clean native Windows background processes (`HWND`) matched to each quest's Discord Application ID so Discord detects active gameplay natively.
* **Smart Queue & Pause/Resume Control:** Runs accepted quests sequentially, reads existing quest progress from Discord, and lets you pause or resume without breaking active sessions.
* **Auto-Claim & Interactive Fallback:** Automatically claims rewards when **Auto-Claim** is active, or opens the quest view in Discord when manual confirmation (like Captcha or platform choice) is needed.
* **Live GitHub Telemetry & Manual Updates:** Syncs with `Beluga00x/Discord-Quest-Runner` in real time using `ETag` caching and pops up when a newer release drops — letting you install updates manually on your own terms.
* **Controlled Discord Debug Bridge:** Prompts for your permission before restarting Discord with local debug port access.
