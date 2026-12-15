use base64::{engine::general_purpose, Engine as _};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, ORIGIN, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub const FALLBACK_BUILD_NUMBER: u64 = 695694;
const DISCORD_CLIENT_VERSION: &str = "1.0.9274";
const DISCORD_ELECTRON_VERSION: &str = "35.3.0";
const DISCORD_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) discord/1.0.9274 Chrome/134.0.6998.205 Electron/35.3.0 Safari/537.36";

pub const SUPPORTED_TASK_TYPES: [&str; 5] = [
    "WATCH_VIDEO",
    "WATCH_VIDEO_ON_MOBILE",
    "PLAY_ON_DESKTOP",
    "STREAM_ON_DESKTOP",
    "PLAY_ACTIVITY",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscordUser {
    pub id: String,
    pub username: String,
    pub handle: String,
    pub avatar: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedQuest {
    pub id: String,
    #[serde(rename = "questName")]
    pub quest_name: String,
    #[serde(rename = "appId")]
    pub app_id: String,
    #[serde(rename = "appName")]
    pub app_name: String,
    #[serde(rename = "rewardName")]
    pub reward_name: String,
    pub description: String,
    #[serde(rename = "taskType")]
    pub task_type: String,
    #[serde(rename = "secondsNeeded")]
    pub seconds_needed: f64,
    #[serde(rename = "secondsDone")]
    pub seconds_done: f64,
    pub enrolled: bool,
    pub completed: bool,
    pub claimed: bool,
    pub expired: bool,
    #[serde(rename = "expiresLabel")]
    pub expires_label: String,
    #[serde(rename = "isRunning")]
    pub is_running: bool,
    #[serde(rename = "isInteractive")]
    pub is_interactive: bool,
    #[serde(skip_serializing)]
    pub enrolled_at_ms: Option<i64>,
    #[serde(skip_serializing)]
    pub traffic_metadata_raw: Option<String>,
    #[serde(skip_serializing)]
    pub traffic_metadata_sealed: Option<String>,
    #[serde(skip_serializing)]
    pub reward_platform: u64,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    RateLimited { retry_after: f64 },
    CaptchaRequired(String),
    Http { status: u16, message: String },
    Network(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized => write!(f, "401 Unauthorized (token expired or invalid)"),
            ApiError::RateLimited { retry_after } => write!(f, "Rate limited ({:.1}s)", retry_after),
            ApiError::CaptchaRequired(msg) => write!(f, "Captcha/interactive confirmation required: {}", msg),
            ApiError::Http { status, message } => write!(f, "Discord HTTP {}: {}", status, message),
            ApiError::Network(msg) => write!(f, "Network error: {}", msg),
        }
    }
}

/// Fetches the latest Discord `client_build_number` from discord.com/app assets, with fallback.
pub async fn fetch_client_build_number(client: &reqwest::Client) -> u64 {
    let Ok(resp) = client
        .get("https://discord.com/app")
        .header(USER_AGENT, DISCORD_USER_AGENT)
        .send()
        .await
    else {
        return FALLBACK_BUILD_NUMBER;
    };
    let Ok(html) = resp.text().await else {
        return FALLBACK_BUILD_NUMBER;
    };

    // Collect /assets/*.js script paths (check last scripts first as main chunk is usually near the end)
    let mut scripts: Vec<String> = Vec::new();
    let mut search_from = 0;
    while let Some(idx) = html[search_from..].find("/assets/") {
        let start = search_from + idx;
        if let Some(end_rel) = html[start..].find(".js") {
            let candidate = &html[start..start + end_rel + 3];
            if !candidate.contains('"') && !candidate.contains(' ') && candidate.len() < 120 {
                scripts.push(candidate.to_string());
            }
            search_from = start + end_rel + 3;
        } else {
            break;
        }
    }

    for script_path in scripts.iter().rev().take(4) {
        let url = format!("https://discord.com{}", script_path);
        if let Ok(s_resp) = client.get(&url).header(USER_AGENT, DISCORD_USER_AGENT).send().await {
            if let Ok(js) = s_resp.text().await {
                for needle in ["buildNumber:\"", "build_number:\"", "\"buildNumber\":\"", "\"build_number\":\""] {
                    if let Some(pos) = js.find(needle) {
                        let rest = &js[pos + needle.len()..];
                        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                        if let Ok(num) = digits.parse::<u64>() {
                            if num > 200_000 {
                                return num;
                            }
                        }
                    }
                }
            }
        }
    }

    FALLBACK_BUILD_NUMBER
}

pub fn build_super_properties(build_number: u64) -> String {
    let props = json!({
        "os": "Windows",
        "browser": "Discord Client",
        "release_channel": "stable",
        "client_version": DISCORD_CLIENT_VERSION,
        "os_version": "10.0.22631",
        "os_arch": "x64",
        "app_arch": "x64",
        "system_locale": "en-US",
        "browser_user_agent": DISCORD_USER_AGENT,
        "browser_version": DISCORD_ELECTRON_VERSION,
        "client_build_number": build_number,
        "native_build_number": 68200,
        "client_event_source": null
    });
    general_purpose::STANDARD.encode(props.to_string().as_bytes())
}

pub fn build_discord_headers(token: &str, build_number: u64) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(token.trim()).map_err(|e| format!("Invalid token header: {}", e))?,
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(DISCORD_USER_AGENT));
    let super_props = build_super_properties(build_number);
    headers.insert(
        "X-Super-Properties",
        HeaderValue::from_str(&super_props).map_err(|e| e.to_string())?,
    );
    headers.insert("X-Discord-Locale", HeaderValue::from_static("en-US"));
    headers.insert(ORIGIN, HeaderValue::from_static("https://discord.com"));
    headers.insert(REFERER, HeaderValue::from_static("https://discord.com/channels/@me"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(headers)
}

async fn parse_discord_response(resp: reqwest::Response) -> Result<Value, ApiError> {
    let status = resp.status().as_u16();
    let retry_hdr = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok());

    let text = resp.text().await.unwrap_or_default();
    let json_val: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));

    if status == 401 {
        return Err(ApiError::Unauthorized);
    }
    if status == 429 {
        let retry_after = json_val
            .get("retry_after")
            .and_then(|v| v.as_f64())
            .or(retry_hdr)
            .unwrap_or(2.0);
        return Err(ApiError::RateLimited { retry_after });
    }
    if !(200..300).contains(&status) {
        if json_val.get("captcha_key").is_some()
            || json_val.get("captcha_sitekey").is_some()
            || json_val.get("captcha_service").is_some()
        {
            return Err(ApiError::CaptchaRequired(
                json_val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Captcha required")
                    .to_string(),
            ));
        }
        let msg = json_val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or(&text)
            .to_string();
        return Err(ApiError::Http { status, message: msg });
    }

    Ok(json_val)
}

pub async fn validate_token(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
) -> Result<DiscordUser, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let resp = client
        .get("https://discord.com/api/v9/users/@me")
        .headers(headers)
        .send()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;

    let val = parse_discord_response(resp).await?;
    let id = val
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let handle = val
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let username = val
        .get("global_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&handle)
        .to_string();
    let avatar = val
        .get("avatar")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(DiscordUser {
        id,
        username,
        handle,
        avatar,
    })
}

/// Parses `GET /api/v9/quests/@me` response, tolerating `null` entries in `task_config_v2.tasks`.
pub fn parse_quests_payload(val: &Value) -> Vec<ParsedQuest> {
    let Some(arr) = val
        .get("quests")
        .and_then(|v| v.as_array())
        .or_else(|| val.as_array())
    else {
        return Vec::new();
    };

    let now = Utc::now();
    let mut out = Vec::new();

    for q in arr {
        let Some(id) = q.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
            continue;
        };
        let config = q.get("config").unwrap_or(&Value::Null);
        let user_status = q.get("user_status").unwrap_or(&Value::Null);

        let tasks_obj = config
            .pointer("/task_config_v2/tasks")
            .or_else(|| config.pointer("/task_config/tasks"))
            .and_then(|v| v.as_object());

        let Some(tasks_map) = tasks_obj else {
            continue;
        };

        // Find supported non-null task first; otherwise detect interactive/unknown non-null task
        let mut chosen_type: Option<String> = None;
        let mut chosen_data: Option<&Value> = None;
        let mut is_interactive = false;

        for t in SUPPORTED_TASK_TYPES {
            if let Some(td) = tasks_map.get(t) {
                if !td.is_null() {
                    chosen_type = Some(t.to_string());
                    chosen_data = Some(td);
                    break;
                }
            }
        }

        if chosen_type.is_none() {
            for (k, v) in tasks_map {
                if !v.is_null() {
                    chosen_type = Some(k.clone());
                    chosen_data = Some(v);
                    is_interactive = true;
                    break;
                }
            }
        }

        let (Some(task_type), Some(task_data)) = (chosen_type, chosen_data) else {
            continue;
        };

        let app_id = config
            .pointer("/application/id")
            .and_then(|v| v.as_str())
            .or_else(|| {
                task_data
                    .get("applications")
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first())
                    .and_then(|item| item.get("id"))
                    .and_then(|v| v.as_str())
            })
            .unwrap_or("")
            .to_string();

        let quest_name = config
            .pointer("/messages/quest_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                config
                    .pointer("/application/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Discord Quest")
                    .to_string()
            });

        let app_name = config
            .pointer("/application/name")
            .and_then(|v| v.as_str())
            .unwrap_or(&quest_name)
            .to_string();

        let reward_obj = config
            .pointer("/rewards_config/rewards/0")
            .or_else(|| config.pointer("/rewards/0"))
            .unwrap_or(&Value::Null);

        let reward_name = reward_obj
            .pointer("/messages/name")
            .or_else(|| reward_obj.pointer("/messages/name_with_article"))
            .and_then(|v| v.as_str())
            .unwrap_or("Discord Reward")
            .to_string();

        let reward_platform = reward_obj
            .pointer("/platforms/0")
            .or_else(|| config.pointer("/rewards_config/platforms/0"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let description = config
            .pointer("/messages/quest_description")
            .or_else(|| config.pointer("/messages/task_description"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let seconds_needed = task_data
            .get("target")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        let mut seconds_done = user_status
            .get("progress")
            .and_then(|p| p.get(&task_type))
            .and_then(|t| t.get("value"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        if seconds_done == 0.0 {
            if let Some(prog_map) = user_status.get("progress").and_then(|p| p.as_object()) {
                for entry in prog_map.values() {
                    if let Some(val) = entry.get("value").and_then(|v| v.as_f64()) {
                        if val > 0.0 {
                            seconds_done = val;
                            break;
                        }
                    }
                }
            }
        }
        if seconds_done == 0.0 {
            if let Some(sps) = user_status
                .get("stream_progress_seconds")
                .and_then(|v| v.as_f64())
            {
                seconds_done = sps;
            }
        }

        let expires_str = config
            .get("expires_at")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (expired, expires_label) = if let Ok(dt) = DateTime::parse_from_rfc3339(expires_str) {
            let utc_dt = dt.with_timezone(&Utc);
            (utc_dt <= now, utc_dt.format("%b %-d, %Y").to_string())
        } else {
            (false, String::new())
        };

        let enrolled_at_ms = user_status
            .get("enrolled_at")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp_millis());
        let enrolled = enrolled_at_ms.is_some();
        let completed = user_status
            .get("completed_at")
            .map(|v| !v.is_null())
            .unwrap_or(false)
            || (seconds_needed > 0.0 && seconds_done >= seconds_needed);
        let claimed = user_status
            .get("claimed_at")
            .map(|v| !v.is_null())
            .unwrap_or(false);

        let traffic_metadata_raw = q
            .get("traffic_metadata_raw")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let traffic_metadata_sealed = q
            .get("traffic_metadata_sealed")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        out.push(ParsedQuest {
            id,
            quest_name,
            app_id,
            app_name,
            reward_name,
            description,
            task_type,
            seconds_needed,
            seconds_done,
            enrolled,
            completed,
            claimed,
            expired,
            expires_label,
            is_running: false,
            is_interactive,
            enrolled_at_ms,
            traffic_metadata_raw,
            traffic_metadata_sealed,
            reward_platform,
        });
    }

    out
}

pub async fn fetch_quests(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
) -> Result<Vec<ParsedQuest>, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let resp = client
        .get("https://discord.com/api/v9/quests/@me")
        .headers(headers)
        .send()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;

    let val = parse_discord_response(resp).await?;
    Ok(parse_quests_payload(&val))
}

pub async fn enroll_quest(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
    quest_id: &str,
    traffic_metadata_raw: Option<&str>,
    traffic_metadata_sealed: Option<&str>,
) -> Result<Value, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let url = format!("https://discord.com/api/v9/quests/{}/enroll", quest_id);

    let mut bodies: Vec<Value> = Vec::new();
    let has_sealed = traffic_metadata_sealed.map(|s| !s.is_empty()).unwrap_or(false);
    let has_raw = traffic_metadata_raw.map(|s| !s.is_empty()).unwrap_or(false);

    if has_sealed || has_raw {
        bodies.push(json!({
            "location": 11,
            "is_targeted": false,
            "metadata_raw": traffic_metadata_raw,
            "metadata_sealed": traffic_metadata_sealed
        }));
        bodies.push(json!({
            "location": 11,
            "is_targeted": false,
            "metadata_raw": Value::Null,
            "metadata_sealed": traffic_metadata_sealed,
            "traffic_metadata_raw": traffic_metadata_raw,
            "traffic_metadata_sealed": traffic_metadata_sealed
        }));
    }
    bodies.push(json!({ "location": 11, "is_targeted": false }));
    bodies.push(json!({ "location": 11 }));
    bodies.push(json!({ "location": 1 }));
    bodies.push(json!({}));

    let mut last_err = ApiError::Http {
        status: 400,
        message: "Enroll rejected".into(),
    };

    for body in bodies {
        let resp = client
            .post(&url)
            .headers(headers.clone())
            .json(&body)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        match parse_discord_response(resp).await {
            Ok(val) => return Ok(val),
            Err(e @ ApiError::Unauthorized)
            | Err(e @ ApiError::RateLimited { .. })
            | Err(e @ ApiError::CaptchaRequired(_)) => return Err(e),
            Err(e) => {
                last_err = e;
            }
        }
    }

    Err(last_err)
}

pub async fn send_video_progress(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
    quest_id: &str,
    timestamp: f64,
) -> Result<Value, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let url = format!("https://discord.com/api/v9/quests/{}/video-progress", quest_id);
    let resp = client
        .post(&url)
        .headers(headers)
        .json(&json!({ "timestamp": timestamp }))
        .send()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;

    parse_discord_response(resp).await
}

pub async fn send_quest_heartbeat(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
    quest_id: &str,
    payload: &Value,
) -> Result<Value, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let url = format!("https://discord.com/api/v9/quests/{}/heartbeat", quest_id);
    let resp = client
        .post(&url)
        .headers(headers)
        .json(payload)
        .send()
        .await
        .map_err(|e| ApiError::Network(e.to_string()))?;

    parse_discord_response(resp).await
}

pub async fn claim_quest_reward(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
    quest_id: &str,
    platform: u64,
) -> Result<Value, ApiError> {
    let headers = build_discord_headers(token, build_number).map_err(ApiError::Network)?;
    let url = format!("https://discord.com/api/v9/quests/{}/claim-reward", quest_id);
    let bodies = [
        json!({ "platform": platform, "location": 11 }),
        json!({ "platform": 0, "location": 11 }),
        json!({ "platform": 0, "location": 1 }),
    ];

    let mut last_err = ApiError::Http {
        status: 400,
        message: "Claim rejected".into(),
    };

    for body in bodies {
        let resp = client
            .post(&url)
            .headers(headers.clone())
            .json(&body)
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;

        match parse_discord_response(resp).await {
            Ok(val) => return Ok(val),
            Err(e @ ApiError::Unauthorized)
            | Err(e @ ApiError::RateLimited { .. })
            | Err(e @ ApiError::CaptchaRequired(_)) => return Err(e),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Fetches a real DM or Guild Voice channel ID for `STREAM_ON_DESKTOP` / `PLAY_ACTIVITY` heartbeats.
pub async fn fetch_any_channel_id(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
) -> Option<String> {
    let headers = build_discord_headers(token, build_number).ok()?;
    if let Ok(resp) = client
        .get("https://discord.com/api/v9/users/@me/channels")
        .headers(headers.clone())
        .send()
        .await
    {
        if let Ok(arr) = resp.json::<Vec<Value>>().await {
            if let Some(id) = arr.first().and_then(|c| c.get("id")).and_then(|v| v.as_str()) {
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
    }
    if let Ok(resp) = client
        .get("https://discord.com/api/v9/users/@me/guilds")
        .headers(headers.clone())
        .send()
        .await
    {
        if let Ok(guilds) = resp.json::<Vec<Value>>().await {
            for g in guilds.iter().take(5) {
                if let Some(gid) = g.get("id").and_then(|v| v.as_str()) {
                    let ch_url = format!("https://discord.com/api/v9/guilds/{}/channels", gid);
                    if let Ok(c_resp) = client.get(&ch_url).headers(headers.clone()).send().await {
                        if let Ok(chs) = c_resp.json::<Vec<Value>>().await {
                            for ch in chs {
                                if ch.get("type").and_then(|v| v.as_u64()) == Some(2) {
                                    if let Some(cid) = ch.get("id").and_then(|v| v.as_str()) {
                                        return Some(cid.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// Fetches a Windows executable name for `app_id` from Discord's public applications endpoint.
pub async fn fetch_win32_exe_name(
    client: &reqwest::Client,
    token: &str,
    build_number: u64,
    app_id: &str,
    app_name: &str,
) -> String {
    if !app_id.is_empty() {
        if let Ok(headers) = build_discord_headers(token, build_number) {
            let url = format!(
                "https://discord.com/api/v9/applications/public?application_ids={}",
                app_id
            );
            if let Ok(resp) = client.get(&url).headers(headers).send().await {
                if let Ok(arr) = resp.json::<Vec<Value>>().await {
                    if let Some(exes) = arr.first().and_then(|a| a.get("executables")).and_then(|e| e.as_array()) {
                        for exe in exes {
                            let is_win = exe.get("os").and_then(|v| v.as_str()) == Some("win32");
                            if is_win {
                                if let Some(name) = exe.get("name").and_then(|v| v.as_str()) {
                                    let cleaned = name.trim_start_matches('>').trim();
                                    let normalized = cleaned.replace('/', "\\");
                                    return format!("C:\\Games\\{}\\{}", sanitize_folder(app_name), normalized);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let clean: String = app_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let exe = if clean.is_empty() { "game.exe".to_string() } else { format!("{}.exe", clean) };
    format!("C:\\Games\\{}\\{}", sanitize_folder(app_name), exe)
}

fn sanitize_folder(s: &str) -> String {
    let clean: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '_' || *c == '-')
        .collect();
    if clean.trim().is_empty() {
        "Game".to_string()
    } else {
        clean.trim().to_string()
    }
}

/// Lightweight handle to a live Discord Gateway WebSocket connection so presence can be updated/cleared.
pub struct GatewaySession {
    write: Arc<AsyncMutex<futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, Message>>>,
    closed: Arc<AtomicBool>,
}

impl GatewaySession {
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    pub async fn connect(token: &str, build_number: u64) -> Result<Self, String> {
        let (ws, _) = connect_async("wss://gateway.discord.gg/?v=9&encoding=json")
            .await
            .map_err(|e| format!("Gateway connect failed: {}", e))?;

        let (write, mut read) = ws.split();
        let write = Arc::new(AsyncMutex::new(write));
        let closed = Arc::new(AtomicBool::new(false));

        // Wait for OP 10 Hello to get heartbeat_interval
        let mut heartbeat_ms: u64 = 41250;
        if let Ok(Some(Ok(Message::Text(hello_txt)))) =
            tokio::time::timeout(Duration::from_secs(6), read.next()).await
        {
            if let Ok(val) = serde_json::from_str::<Value>(&hello_txt) {
                if val.get("op").and_then(|v| v.as_u64()) == Some(10) {
                    if let Some(hb) = val.pointer("/d/heartbeat_interval").and_then(|v| v.as_u64()) {
                        heartbeat_ms = hb;
                    }
                }
            }
        }

        // Send OP 2 Identify with full Discord Desktop properties
        let identify = json!({
            "op": 2,
            "d": {
                "token": token.trim(),
                "capabilities": 30717,
                "properties": {
                    "os": "Windows",
                    "browser": "Discord Client",
                    "release_channel": "stable",
                    "client_version": DISCORD_CLIENT_VERSION,
                    "os_version": "10.0.22631",
                    "os_arch": "x64",
                    "app_arch": "x64",
                    "system_locale": "en-US",
                    "browser_user_agent": DISCORD_USER_AGENT,
                    "browser_version": DISCORD_ELECTRON_VERSION,
                    "client_build_number": build_number,
                    "native_build_number": 68200,
                    "client_event_source": null
                },
                "presence": {
                    "status": "online",
                    "since": 0,
                    "activities": [],
                    "afk": false
                },
                "compress": false,
                "client_state": {
                    "guild_versions": {}
                }
            }
        });
        {
            let mut w = write.lock().await;
            w.send(Message::Text(identify.to_string()))
                .await
                .map_err(|e| format!("Gateway Identify failed: {}", e))?;
        }

        // Wait for OP 0 READY before sending OP 3 Presence Update
        let mut seq: Option<u64> = None;
        let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while tokio::time::Instant::now() < ready_deadline {
            match tokio::time::timeout(Duration::from_secs(3), read.next()).await {
                Ok(Some(Ok(Message::Text(txt)))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                        if let Some(s) = v.get("s").and_then(|x| x.as_u64()) {
                            seq = Some(s);
                        }
                        let op = v.get("op").and_then(|x| x.as_u64());
                        let t = v.get("t").and_then(|x| x.as_str());
                        if op == Some(1) {
                            let hb_payload = json!({ "op": 1, "d": seq });
                            let mut w = write.lock().await;
                            let _ = w.send(Message::Text(hb_payload.to_string())).await;
                        } else if op == Some(9) {
                            return Err("Gateway rejected Identify (OP 9 Invalid Session)".into());
                        } else if op == Some(0) && t == Some("READY") {
                            break;
                        }
                    }
                }
                Ok(Some(Ok(Message::Close(frame)))) => {
                    let reason = frame
                        .map(|f| format!("{} {}", f.code, f.reason))
                        .unwrap_or_else(|| "closed".into());
                    return Err(format!("Gateway closed during Identify ({})", reason));
                }
                Ok(None) => return Err("Gateway stream ended during Identify".into()),
                _ => {}
            }
        }

        // Spawn background reader + heartbeat task
        let write_hb = Arc::clone(&write);
        let closed_hb = Arc::clone(&closed);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(heartbeat_ms.max(5000)));
            interval.tick().await; // skip immediate first tick

            loop {
                if closed_hb.load(Ordering::Relaxed) {
                    break;
                }
                tokio::select! {
                    _ = interval.tick() => {
                        let hb_payload = json!({ "op": 1, "d": seq });
                        let mut w = write_hb.lock().await;
                        if w.send(Message::Text(hb_payload.to_string())).await.is_err() {
                            closed_hb.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                    msg = read.next() => {
                        match msg {
                            Some(Ok(Message::Text(txt))) => {
                                if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                                    if let Some(s) = v.get("s").and_then(|x| x.as_u64()) {
                                        seq = Some(s);
                                    }
                                    if v.get("op").and_then(|x| x.as_u64()) == Some(1) {
                                        let hb_payload = json!({ "op": 1, "d": seq });
                                        let mut w = write_hb.lock().await;
                                        let _ = w.send(Message::Text(hb_payload.to_string())).await;
                                    }
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => {
                                closed_hb.store(true, Ordering::Relaxed);
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        Ok(Self { write, closed })
    }

    pub async fn set_playing_presence(&self, app_id: &str, app_name: &str) -> Result<(), String> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut activity = json!({
            "name": app_name,
            "type": 0,
            "timestamps": { "start": now_ms }
        });
        if !app_id.is_empty() {
            if let Some(obj) = activity.as_object_mut() {
                obj.insert("application_id".into(), Value::String(app_id.to_string()));
            }
        }
        let payload = json!({
            "op": 3,
            "d": {
                "since": 0,
                "activities": [activity],
                "status": "online",
                "afk": false
            }
        });
        let mut w = self.write.lock().await;
        w.send(Message::Text(payload.to_string()))
            .await
            .map_err(|e| format!("Gateway OP 3 failed: {}", e))
    }

    pub async fn clear_presence_and_close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let clear = json!({
            "op": 3,
            "d": {
                "since": 0,
                "activities": [],
                "status": "online",
                "afk": false
            }
        });
        let mut w = self.write.lock().await;
        let _ = w.send(Message::Text(clear.to_string())).await;
        let _ = w.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_quests_tolerates_null_tasks() {
        let sample = json!({
            "quests": [
                {
                    "id": "1234567890",
                    "traffic_metadata_raw": "raw_xyz",
                    "traffic_metadata_sealed": "sealed_abc",
                    "config": {
                        "application": { "id": "999", "name": "Test Game" },
                        "messages": { "quest_name": "Play Test Game" },
                        "expires_at": "2099-01-01T00:00:00+00:00",
                        "task_config_v2": {
                            "tasks": {
                                "WATCH_VIDEO": null,
                                "PLAY_ON_DESKTOP": { "target": 900 }
                            }
                        },
                        "rewards_config": {
                            "rewards": [{ "messages": { "name": "Orbs" }, "platforms": [0] }]
                        }
                    },
                    "user_status": {
                        "enrolled_at": "2026-01-01T00:00:00+00:00",
                        "completed_at": null,
                        "claimed_at": null,
                        "progress": {
                            "PLAY_ON_DESKTOP": { "value": 120.0 }
                        }
                    }
                }
            ]
        });

        let quests = parse_quests_payload(&sample);
        assert_eq!(quests.len(), 1);
        assert_eq!(quests[0].task_type, "PLAY_ON_DESKTOP");
        assert_eq!(quests[0].seconds_needed, 900.0);
        assert_eq!(quests[0].seconds_done, 120.0);
        assert!(quests[0].enrolled);
        assert!(quests[0].enrolled_at_ms.is_some());
        assert!(!quests[0].completed);
        assert!(!quests[0].is_interactive);
        assert_eq!(quests[0].traffic_metadata_raw.as_deref(), Some("raw_xyz"));
        assert_eq!(quests[0].traffic_metadata_sealed.as_deref(), Some("sealed_abc"));
    }

    #[test]
    #[allow(deprecated)]
    fn test_rustls_crypto_provider_installs() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[test]
    fn test_super_properties_base64() {
        let b64 = build_super_properties(381234);
        let decoded = general_purpose::STANDARD.decode(&b64).unwrap();
        let v: Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(v["client_build_number"], 381234);
        assert_eq!(v["browser"], "Discord Client");
    }
}
