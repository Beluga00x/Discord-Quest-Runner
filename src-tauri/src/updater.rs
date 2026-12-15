use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, State};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DETACHED_PROCESS: u32 = 0x00000008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;

pub struct UpdaterState {
    pub github_etag: Mutex<Option<String>>,
    pub github_cached_json: Mutex<Option<Value>>,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            github_etag: Mutex::new(None),
            github_cached_json: Mutex::new(None),
        }
    }
}

#[derive(Serialize)]
pub struct UpdateInfo {
    #[serde(rename = "updateAvailable")]
    pub update_available: bool,
    #[serde(rename = "currentVersion")]
    pub current_version: String,
    #[serde(rename = "latestVersion")]
    pub latest_version: String,
    #[serde(rename = "releaseUrl")]
    pub release_url: String,
    #[serde(rename = "downloadUrl")]
    pub download_url: String,
    pub notes: String,
}

#[derive(Serialize)]
pub struct GitHubLiveStatus {
    pub connected: bool,
    #[serde(rename = "repoName")]
    pub repo_name: String,
    #[serde(rename = "latestCommitMsg")]
    pub latest_commit_msg: String,
    #[serde(rename = "latestCommitSha")]
    pub latest_commit_sha: String,
    #[serde(rename = "latestRelease")]
    pub latest_release: String,
    pub stars: u64,
    #[serde(rename = "syncedAt")]
    pub synced_at: String,
}

fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches('v').trim_start_matches('V');
    let parts: Vec<u32> = clean
        .split('.')
        .map(|p| {
            p.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        })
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
        .map(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .take(7)
                .collect::<String>()
        })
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
pub async fn check_github_update() -> Result<UpdateInfo, String> {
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
                let tag = data
                    .get("tag_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&current);
                let latest_clean = tag
                    .trim()
                    .trim_start_matches('v')
                    .trim_start_matches('V')
                    .to_string();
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
                            if let Some(url) =
                                asset.get("browser_download_url").and_then(|u| u.as_str())
                            {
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
        let latest_clean = tag
            .trim()
            .trim_start_matches('v')
            .trim_start_matches('V')
            .to_string();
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

pub fn cleanup_old_update_files() {
    let Ok(current_exe) = std::env::current_exe() else {
        return;
    };
    let (new_exe, old_exe) = update_temp_paths(&current_exe);
    let _ = fs::remove_file(&new_exe);
    if old_exe.exists() && fs::remove_file(&old_exe).is_err() {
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
pub async fn install_manual_update(
    app: AppHandle,
    download_url: String,
    release_url: String,
) -> Result<(), String> {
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

    let resp = client
        .get(&download_url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub download error: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (new_exe, old_exe) = update_temp_paths(&current_exe);

    let _ = fs::remove_file(&old_exe);
    fs::write(&new_exe, &bytes).map_err(|e| format!("Failed to write update: {}", e))?;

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

#[tauri::command]
pub async fn get_github_live_status(
    state: State<'_, UpdaterState>,
) -> Result<GitHubLiveStatus, String> {
    let client = reqwest::Client::builder()
        .user_agent("BELUGA-LiveSync/6.2")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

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

        stars = repo_json
            .get("stargazers_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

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
                        commit_msg = msg
                            .lines()
                            .next()
                            .unwrap_or("Updated repository")
                            .chars()
                            .take(70)
                            .collect();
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
