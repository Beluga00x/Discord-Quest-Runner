<div align="center">

# 🐾 BELUGA QUEST RUNNER
### *Zero-Config Pure-Rust Discord Quest Automator — Built with Rust + Tauri v2*

[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-7c5cff?style=for-the-badge&logo=windows&logoColor=white)](#how-to-download)
[![Engine](https://img.shields.io/badge/Engine-Pure%20Rust%20%2B%20Tauri%20v2-10b981?style=for-the-badge&logo=rust&logoColor=white)](#key-features)
[![Clients](https://img.shields.io/badge/Clients-Discord%20%26%20Phoenix-38bdf8?style=for-the-badge&logo=discord&logoColor=white)](#supported-clients)

**[How to Download](#how-to-download)** • **[Supported Clients](#supported-clients)** • **[How to Use](#how-to-use)** • **[Key Features](#key-features)**

</div>

---

> *"Zero Discord restarts, zero port 9222 / CDP, zero JS injection — pure-Rust REST + Gateway automation with instant multi-account switching for both Normal Discord and Phoenix."*

---

<a id="how-to-download"></a>
## 📦 How to Download

### ⚡ Fast Track — Prebuilt Windows EXE (~4.3 MB)
1. Visit [BELUGA Quest Runner Releases on GitHub](https://github.com/Beluga00x/Discord-Quest-Runner/releases).
2. Download the latest `DiscordQuestRunner.exe` from the release page.
3. Put `DiscordQuestRunner.exe` in its own folder (for example, `C:\BELUGA\`) and double-click to launch immediately — **no Administrator / UAC prompt required**.

### 🛠️ Developer Route — Build From Source
1. Install **Rust** and **Cargo** (optionally **Tauri CLI**: `cargo install tauri-cli --version "^2.0.0"`).
2. Clone the repository and enter the project folder:
   ```powershell
   git clone https://github.com/Beluga00x/Discord-Quest-Runner.git
   cd Discord-Quest-Runner
   ```
3. Compile the size-optimized release executable:
   ```powershell
   cargo build --release --manifest-path src-tauri/Cargo.toml
   ```
4. Grab your compiled binary at `src-tauri\target\release\discord-quest-runner.exe` (rename to `DiscordQuestRunner.exe` if distributing).

---

<a id="supported-clients"></a>
## 🖥️ Supported Clients

BELUGA automatically discovers and decrypts active sessions (Windows DPAPI + AES-256-GCM + Snappy LevelDB) without touching or restarting your client:

* **Official Discord:** Normal (`Discord`), PTB (`DiscordPTB`), Canary (`DiscordCanary`), Development
* **Custom & Modded Clients:** **Phoenix** (`phoenix`, `Phoenix`, `PhoenixClient`, `phoenix-discord`), **Vesktop**, **Equibop**, **Legcord**, and **ArmCord**
* **Browser / Portable Clients:** Paste your token once into **⚙ Settings → Manual Token Backup** (cached DPAPI-encrypted in `%LocalAppData%\DiscordQuestRunner\session.json`).

---

<a id="how-to-use"></a>
## 🎮 How to Use

1. **Launch BELUGA:** Open `DiscordQuestRunner.exe` — it auto-detects your active **Discord** or **Phoenix** account on startup with zero restarts.
2. **Switch Accounts (Optional):** Use the **ACCOUNTS** panel in the left sidebar to switch between any logged-in Discord/Phoenix accounts in one click, or click **↻ Re-Scan** / **⚙ Settings**.
3. **Accept & Filter Quests:** Switch to the **Not Accepted** tab to accept individual quests or click **✓ Accept All** (with built-in rate-limit protection), or use the sidebar search box.
4. **Start Quests:** Press **▶ Start All** (or **▶ Run** / **▶ Resume** on any card) to automate:
   * `WATCH_VIDEO` & `WATCH_VIDEO_ON_MOBILE`
   * `PLAY_ON_DESKTOP`, `STREAM_ON_DESKTOP`, & `PLAY_ACTIVITY` (via Discord Gateway `OP 2` / `OP 3` + `/heartbeat`)
5. **Claim Rewards:** Enable **Auto-Claim** to claim automatically upon completion. If Discord requires Captcha/interactive confirmation, BELUGA opens `discord://-/quest-home` directly.
6. **Stay Up to Date:** Watch for the release popup or open **App Updates** in the sidebar to check live GitHub status and install updates in-place.

---

<a id="key-features"></a>
## ✨ Key Features

* **Pure-Rust Zero-Config Engine:** No Chrome DevTools Protocol (CDP), no port `9222`, no `taskkill` restarts, and no webpack JS injection.
* **Normal Discord + Phoenix Auto-Detection:** Prioritizes your most recently active client automatically and detects live account switches in real time.
* **One-Click Multi-Account Switcher:** Lists all valid accounts across installed Discord and Phoenix clients in the **ACCOUNTS** sidebar panel.
* **Fast Startup & Low Footprint (~4.3 MB):** `asInvoker` launch with background quest prefetch, `gzip` HTTP/2 connection pooling, and first-frame cache hydration.
* **Rate-Limit Safe (`429` Backoff):** Respects Discord's `retry_after` headers automatically and resumes without losing progress.
* **Live GitHub Telemetry & In-Place Updater:** Syncs with `Beluga00x/Discord-Quest-Runner` and updates cleanly via GitHub Releases.
