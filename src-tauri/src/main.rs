#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discord_api;
mod session;
mod updater;

use discord_api::{
    claim_quest_reward, enroll_quest, fetch_client_build_number, fetch_quests,
    fetch_win32_exe_name, send_quest_heartbeat, send_video_progress, validate_token, ApiError,
    DiscordUser, GatewaySession, ParsedQuest,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex as AsyncMutex;

const CREATE_NO_WINDOW: u32 = 0x08000000;

struct AppState {
    http: reqwest::Client,
    token: AsyncMutex<Option<String>>,
    user: AsyncMutex<Option<DiscordUser>>,
    build_number: AsyncMutex<Option<u64>>,
    is_running: Arc<AtomicBool>,
    is_paused: Arc<AtomicBool>,
    run_generation: Arc<AtomicU64>,
    gateway: AsyncMutex<Option<Arc<GatewaySession>>>,
    cached_quests: AsyncMutex<Vec<ParsedQuest>>,
    leveldb_fp: AsyncMutex<Option<u64>>,
    client_channel: AsyncMutex<String>,
    last_sync_at: AsyncMutex<Option<std::time::Instant>>,
    discovered_accounts: AsyncMutex<Vec<(AccountSummary, String)>>,
    sync_lock: AsyncMutex<()>,
    rate_limit_until: AsyncMutex<Option<std::time::Instant>>,
    last_quests_json: AsyncMutex<String>,
}

#[derive(Clone, Serialize)]
struct AccountSummary {
    id: String,
    username: String,
    handle: String,
    avatar: String,
    channel: String,
    active: bool,
}

#[derive(Serialize)]
struct ConnectionStatus {
    connected: bool,
    port: u16,
    channel: String,
    username: String,
}

#[derive(Clone, Default, Serialize)]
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

fn emit_log(app: &AppHandle, msg: impl Into<String>) {
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "LOG_ONLY".into(),
            log: Some(msg.into()),
            ..Default::default()
        },
    );
}

fn open_deep_link(url: &str) {
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

async fn get_build_number(state: &AppState) -> u64 {
    let guard = state.build_number.lock().await;
    if let Some(bn) = *guard {
        return bn;
    }
    drop(guard);
    // Return modern fallback immediately so startup has 0ms network delay,
    // and sync the latest build number in the background.
    let fallback = 381234u64;
    *state.build_number.lock().await = Some(fallback);
    fallback
}

/// Resolves a valid Discord token, automatically detecting when the user switches accounts in Discord/Phoenix:
/// 1) Uses in-memory token if LevelDB fingerprint is unchanged (`0ms`).
/// 2) Loads DPAPI-cached `session.json` if its stored `leveldb_fp` matches (`0ms`, zero network delay).
/// 3) Only scans LevelDB when missing, `401`, or `leveldb_fp` changed, validating candidates concurrently via `join_all`.
async fn ensure_authenticated(state: &AppState, force_rediscover: bool) -> Result<(String, DiscordUser, u64), String> {
    let build_number = get_build_number(state).await;
    let current_fp = session::leveldb_fingerprint();
    let last_fp = *state.leveldb_fp.lock().await;

    if force_rediscover {
        session::clear_cached_session();
        *state.token.lock().await = None;
        *state.user.lock().await = None;
        *state.discovered_accounts.lock().await = Vec::new();
    } else {
        let mem_changed = current_fp > 0 && last_fp.is_some() && last_fp != Some(current_fp);
        if !mem_changed {
            let existing_token = state.token.lock().await.clone();
            let existing_user = state.user.lock().await.clone();
            if let (Some(tok), Some(usr)) = (existing_token, existing_user) {
                return Ok((tok, usr, build_number));
            }
        }

        if let Some(cached) = session::load_cached_session() {
            let cache_matches_disk = current_fp == 0 || cached.leveldb_fp == Some(current_fp);
            if cache_matches_disk {
                if let (Some(uid), Some(uname)) = (&cached.user_id, &cached.username) {
                    let user = DiscordUser {
                        id: uid.clone(),
                        username: uname.clone(),
                        handle: cached.handle.clone().unwrap_or_else(|| uname.clone()),
                        avatar: cached.avatar.clone().unwrap_or_default(),
                    };
                    *state.token.lock().await = Some(cached.token.clone());
                    *state.user.lock().await = Some(user.clone());
                    *state.client_channel.lock().await = cached.channel.clone();
                    if current_fp > 0 {
                        *state.leveldb_fp.lock().await = Some(current_fp);
                    }
                    return Ok((cached.token, user, build_number));
                }

                match validate_token(&state.http, &cached.token, build_number).await {
                    Ok(user) => {
                        let fp_opt = if current_fp > 0 { Some(current_fp) } else { None };
                        let _ = session::save_cached_session_full(
                            &cached.token,
                            &cached.channel,
                            fp_opt,
                            Some(&user.id),
                            Some(&user.username),
                            Some(&user.handle),
                            Some(&user.avatar),
                        );
                        *state.token.lock().await = Some(cached.token.clone());
                        *state.user.lock().await = Some(user.clone());
                        *state.client_channel.lock().await = cached.channel.clone();
                        if current_fp > 0 {
                            *state.leveldb_fp.lock().await = Some(current_fp);
                        }
                        return Ok((cached.token, user, build_number));
                    }
                    Err(ApiError::Unauthorized) => {
                        session::clear_cached_session();
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }

    let candidates = session::discover_tokens_from_leveldb();
    if current_fp > 0 {
        *state.leveldb_fp.lock().await = Some(current_fp);
    }

    if !candidates.is_empty() {
        let checks = candidates.into_iter().map(|cand| {
            let http = state.http.clone();
            async move {
                let res = validate_token(&http, &cand.token, build_number).await;
                (cand, res)
            }
        });
        let results = futures_util::future::join_all(checks).await;

        let mut seen_ids = std::collections::HashSet::new();
        let mut valid_accounts = Vec::new();
        let mut first_valid: Option<(String, DiscordUser, String)> = None;
        let mut last_err = String::from("No valid Discord token found.");

        for (cand, res) in results {
            match res {
                Ok(user) => {
                    if seen_ids.insert(user.id.clone()) {
                        let is_first = first_valid.is_none();
                        let summary = AccountSummary {
                            id: user.id.clone(),
                            username: user.username.clone(),
                            handle: user.handle.clone(),
                            avatar: user.avatar.clone(),
                            channel: cand.channel.clone(),
                            active: is_first,
                        };
                        valid_accounts.push((summary, cand.token.clone()));
                        if is_first {
                            first_valid = Some((cand.token, user, cand.channel));
                        }
                    }
                }
                Err(ApiError::Unauthorized) => {
                    last_err = "Discovered token was rejected (401 Unauthorized).".into();
                }
                Err(e) => {
                    last_err = e.to_string();
                }
            }
        }

        if let Some((tok, user, channel)) = first_valid {
            let prev_tok = state.token.lock().await.clone();
            if prev_tok.as_deref() != Some(tok.as_str()) {
                clear_gateway_session(state).await;
            }
            let fp_opt = if current_fp > 0 { Some(current_fp) } else { None };
            let _ = session::save_cached_session_full(
                &tok,
                &channel,
                fp_opt,
                Some(&user.id),
                Some(&user.username),
                Some(&user.handle),
                Some(&user.avatar),
            );
            *state.token.lock().await = Some(tok.clone());
            *state.user.lock().await = Some(user.clone());
            *state.client_channel.lock().await = channel;
            *state.discovered_accounts.lock().await = valid_accounts;
            return Ok((tok, user, build_number));
        }

        if force_rediscover {
            return Err(last_err);
        }
    }

    // Fallback to in-memory or cached session (e.g. manual token when Discord Desktop isn't installed)
    if !force_rediscover {
        let existing_token = state.token.lock().await.clone();
        let existing_user = state.user.lock().await.clone();
        if let (Some(tok), Some(usr)) = (existing_token, existing_user) {
            return Ok((tok, usr, build_number));
        }
        if let Some(cached) = session::load_cached_session() {
            if let Ok(user) = validate_token(&state.http, &cached.token, build_number).await {
                *state.token.lock().await = Some(cached.token.clone());
                *state.user.lock().await = Some(user.clone());
                return Ok((cached.token, user, build_number));
            }
        }
    }

    Err("No Discord session found in LevelDB. Log into Discord Desktop or enter a manual token in Settings.".into())
}

async fn clear_gateway_session(state: &AppState) {
    let gw = state.gateway.lock().await.take();
    if let Some(session) = gw {
        session.clear_presence_and_close().await;
    }
}

/// Sleeps for `total_ms` while checking cancellation (`is_running` & `run_generation`) and pause state.
async fn interruptible_sleep(
    is_running: &AtomicBool,
    is_paused: &AtomicBool,
    run_gen: &AtomicU64,
    my_gen: u64,
    total_ms: u64,
) -> bool {
    let mut elapsed = 0u64;
    while elapsed < total_ms {
        if !is_running.load(Ordering::Relaxed) || run_gen.load(Ordering::Relaxed) != my_gen {
            return false;
        }
        if is_paused.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        let step = 250.min(total_ms - elapsed);
        tokio::time::sleep(Duration::from_millis(step)).await;
        elapsed += step;
    }
    is_running.load(Ordering::Relaxed) && run_gen.load(Ordering::Relaxed) == my_gen
}

async fn wait_if_paused(
    is_running: &AtomicBool,
    is_paused: &AtomicBool,
    run_gen: &AtomicU64,
    my_gen: u64,
) -> bool {
    while is_paused.load(Ordering::Relaxed) {
        if !is_running.load(Ordering::Relaxed) || run_gen.load(Ordering::Relaxed) != my_gen {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    is_running.load(Ordering::Relaxed) && run_gen.load(Ordering::Relaxed) == my_gen
}

#[tauri::command]
async fn check_discord_connection(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    match ensure_authenticated(&state, false).await {
        Ok((_tok, user, _bn)) => {
            let channel = state.client_channel.lock().await.clone();
            let _ = app.emit(
                "studio-event",
                StudioEvent {
                    kind: "CONNECTION".into(),
                    connected: Some(true),
                    port: Some(443),
                    label: Some(format!("{} • {}", channel, user.username)),
                    ..Default::default()
                },
            );
            Ok(ConnectionStatus {
                connected: true,
                port: 443,
                channel,
                username: user.username,
            })
        }
        Err(err) => {
            let _ = app.emit(
                "studio-event",
                StudioEvent {
                    kind: "CONNECTION".into(),
                    connected: Some(false),
                    label: Some("Not Connected".into()),
                    log: Some(err),
                    ..Default::default()
                },
            );
            Ok(ConnectionStatus {
                connected: false,
                port: 0,
                channel: String::new(),
                username: String::new(),
            })
        }
    }
}

#[tauri::command]
async fn rescan_discord_accounts(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ConnectionStatus, String> {
    *state.leveldb_fp.lock().await = None;
    *state.last_sync_at.lock().await = None;
    match ensure_authenticated(&state, true).await {
        Ok((_tok, user, _bn)) => {
            let channel = state.client_channel.lock().await.clone();
            let _ = app.emit(
                "studio-event",
                StudioEvent {
                    kind: "CONNECTION".into(),
                    connected: Some(true),
                    port: Some(443),
                    label: Some(format!("{} • {}", channel, user.username)),
                    log: Some(format!("Detected active {} account: {}", channel, user.username)),
                    ..Default::default()
                },
            );
            let _ = refresh_quests(app, state, Some(false)).await;
            Ok(ConnectionStatus {
                connected: true,
                port: 443,
                channel,
                username: user.username,
            })
        }
        Err(err) => Err(err),
    }
}

#[tauri::command]
async fn get_accounts(state: State<'_, AppState>) -> Result<Vec<AccountSummary>, String> {
    let build_number = get_build_number(&state).await;
    let active_id = state
        .user
        .lock()
        .await
        .as_ref()
        .map(|u| u.id.clone())
        .unwrap_or_default();

    let current_fp = session::leveldb_fingerprint();
    let last_fp = *state.leveldb_fp.lock().await;
    {
        let mut cached_list = state.discovered_accounts.lock().await;
        if !cached_list.is_empty() && (current_fp == 0 || last_fp == Some(current_fp)) {
            for (s, _) in cached_list.iter_mut() {
                s.active = s.id == active_id;
            }
            return Ok(cached_list.iter().map(|(s, _)| s.clone()).collect());
        }
    }

    let mut candidates = session::discover_tokens_from_leveldb();
    if let Some(mem_tok) = state.token.lock().await.clone() {
        if !candidates.iter().any(|c| c.token == mem_tok) {
            let ch = state.client_channel.lock().await.clone();
            candidates.insert(
                0,
                session::DiscoveredToken {
                    token: mem_tok,
                    channel: if ch.is_empty() { "manual".into() } else { ch },
                },
            );
        }
    }

    let checks = candidates.into_iter().map(|cand| {
        let http = state.http.clone();
        async move {
            let res = validate_token(&http, &cand.token, build_number).await;
            (cand, res)
        }
    });
    let results = futures_util::future::join_all(checks).await;

    let mut seen_ids = std::collections::HashSet::new();
    let mut accounts = Vec::new();
    for (cand, res) in results {
        if let Ok(user) = res {
            if seen_ids.insert(user.id.clone()) {
                let summary = AccountSummary {
                    id: user.id.clone(),
                    username: user.username,
                    handle: user.handle,
                    avatar: user.avatar,
                    channel: cand.channel,
                    active: user.id == active_id,
                };
                accounts.push((summary, cand.token));
            }
        }
    }

    *state.discovered_accounts.lock().await = accounts.clone();
    Ok(accounts.into_iter().map(|(s, _)| s).collect())
}

#[tauri::command]
async fn switch_account(
    app: AppHandle,
    state: State<'_, AppState>,
    user_id: String,
) -> Result<ConnectionStatus, String> {
    let found = {
        let list = state.discovered_accounts.lock().await;
        list.iter()
            .find(|(s, _)| s.id == user_id)
            .map(|(s, tok)| (s.clone(), tok.clone()))
    };

    let (summary, token) = found.ok_or_else(|| "Account not found. Click Re-Scan first.".to_string())?;

    clear_gateway_session(&state).await;
    let fp = session::leveldb_fingerprint();
    let _ = session::save_cached_session_full(
        &token,
        &summary.channel,
        if fp > 0 { Some(fp) } else { None },
        Some(&summary.id),
        Some(&summary.username),
        Some(&summary.handle),
        Some(&summary.avatar),
    );
    *state.token.lock().await = Some(token);
    *state.user.lock().await = Some(DiscordUser {
        id: summary.id.clone(),
        username: summary.username.clone(),
        handle: summary.handle.clone(),
        avatar: summary.avatar.clone(),
    });
    *state.client_channel.lock().await = summary.channel.clone();
    *state.last_sync_at.lock().await = None;
    *state.leveldb_fp.lock().await = if fp > 0 { Some(fp) } else { None };

    {
        let mut list = state.discovered_accounts.lock().await;
        for (s, _) in list.iter_mut() {
            s.active = s.id == summary.id;
        }
    }

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "CONNECTION".into(),
            connected: Some(true),
            port: Some(443),
            label: Some(format!("{} • {}", summary.channel, summary.username)),
            log: Some(format!("Switched account to @{} ({})", summary.handle, summary.channel)),
            ..Default::default()
        },
    );

    let _ = refresh_quests(app, state, Some(false)).await;

    Ok(ConnectionStatus {
        connected: true,
        port: 443,
        channel: summary.channel,
        username: summary.username,
    })
}

#[tauri::command]
async fn save_manual_token(
    app: AppHandle,
    state: State<'_, AppState>,
    token: String,
) -> Result<ConnectionStatus, String> {
    let trimmed = token.trim().to_string();
    if trimmed.is_empty() {
        return Err("Token cannot be empty.".into());
    }
    let build_number = get_build_number(&state).await;
    let user = validate_token(&state.http, &trimmed, build_number)
        .await
        .map_err(|e| e.to_string())?;

    let fp = session::leveldb_fingerprint();
    session::save_cached_session_full(
        &trimmed,
        "manual",
        if fp > 0 { Some(fp) } else { None },
        Some(&user.id),
        Some(&user.username),
        Some(&user.handle),
        Some(&user.avatar),
    )?;
    *state.token.lock().await = Some(trimmed);
    *state.user.lock().await = Some(user.clone());
    *state.client_channel.lock().await = "manual".into();
    *state.last_sync_at.lock().await = None;

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "CONNECTION".into(),
            connected: Some(true),
            port: Some(443),
            label: Some(format!("manual • {}", user.username)),
            log: Some(format!("Manual token validated and saved for {}.", user.username)),
            ..Default::default()
        },
    );

    Ok(ConnectionStatus {
        connected: true,
        port: 443,
        channel: "manual".into(),
        username: user.username,
    })
}

#[tauri::command]
async fn clear_saved_session(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    session::clear_cached_session();
    *state.token.lock().await = None;
    *state.user.lock().await = None;
    clear_gateway_session(&state).await;
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "CONNECTION".into(),
            connected: Some(false),
            label: Some("Session cleared".into()),
            log: Some("Cleared saved Discord session.".into()),
            ..Default::default()
        },
    );
    Ok(())
}

#[tauri::command]
async fn refresh_quests(
    app: AppHandle,
    state: State<'_, AppState>,
    silent: Option<bool>,
) -> Result<(), String> {
    let is_silent = silent.unwrap_or(false);
    let prev_user_id = state.user.lock().await.as_ref().map(|u| u.id.clone());
    let (mut token, mut user, bn) = ensure_authenticated(&state, false).await?;
    let account_switched = prev_user_id.as_deref() != Some(user.id.as_str());

    if account_switched && prev_user_id.is_some() {
        let channel = state.client_channel.lock().await.clone();
        let _ = app.emit(
            "studio-event",
            StudioEvent {
                kind: "CONNECTION".into(),
                connected: Some(true),
                port: Some(443),
                label: Some(format!("{} • {}", channel, user.username)),
                log: Some(format!("Account switched! Now using {} ({}).", user.username, channel)),
                ..Default::default()
            },
        );
    }

    // Respect silent 429 rate-limit backoff if Discord temporarily throttles 1s polling
    if is_silent && !account_switched {
        if let Some(until) = *state.rate_limit_until.lock().await {
            if std::time::Instant::now() < until {
                return Ok(());
            }
        }
    }

    let _sync_guard = state.sync_lock.lock().await;

    // On initial launch, if startup prefetch just fetched quests (< 2s ago) and we haven't emitted yet, emit immediately (0ms!)
    if !account_switched && state.last_quests_json.lock().await.is_empty() {
        if let Some(last) = *state.last_sync_at.lock().await {
            if last.elapsed() < Duration::from_secs(4) {
                let cached = state.cached_quests.lock().await.clone();
                if !cached.is_empty() {
                    let count = cached.len();
                    let quests_val = serde_json::to_value(&cached).unwrap_or_else(|_| json!([]));
                    *state.last_quests_json.lock().await = quests_val.to_string();
                    let user_val = serde_json::to_value(&user).ok();
                    let _ = app.emit(
                        "studio-event",
                        StudioEvent {
                            kind: "QUEST_LIST".into(),
                            quests: Some(quests_val),
                            user: user_val,
                            connected: Some(true),
                            port: Some(443),
                            log: if is_silent {
                                None
                            } else {
                                Some(format!("Synced {} quest(s) via Discord API.", count))
                            },
                            ..Default::default()
                        },
                    );
                    return Ok(());
                }
            }
        }
    }

    let quests = match fetch_quests(&state.http, &token, bn).await {
        Ok(q) => q,
        Err(ApiError::RateLimited { retry_after }) => {
            *state.rate_limit_until.lock().await =
                Some(std::time::Instant::now() + Duration::from_secs_f64(retry_after.max(1.5)));
            if is_silent {
                return Ok(());
            }
            return Err(format!("Rate limited by Discord ({:.1}s)", retry_after));
        }
        Err(ApiError::Unauthorized) => {
            let (new_tok, new_usr, new_bn) = ensure_authenticated(&state, true).await?;
            token = new_tok;
            user = new_usr;
            fetch_quests(&state.http, &token, new_bn)
                .await
                .map_err(|e| e.to_string())?
        }
        Err(e) => return Err(e.to_string()),
    };

    *state.rate_limit_until.lock().await = None;
    *state.last_sync_at.lock().await = Some(std::time::Instant::now());
    *state.cached_quests.lock().await = quests.clone();
    let count = quests.len();
    let quests_val = serde_json::to_value(&quests).unwrap_or_else(|_| json!([]));
    let quests_str = quests_val.to_string();
    let user_val = serde_json::to_value(&user).ok();

    let changed = {
        let mut prev_json = state.last_quests_json.lock().await;
        if *prev_json != quests_str || account_switched || !is_silent {
            *prev_json = quests_str;
            true
        } else {
            false
        }
    };

    if changed {
        let _ = app.emit(
            "studio-event",
            StudioEvent {
                kind: "QUEST_LIST".into(),
                quests: Some(quests_val),
                user: user_val,
                connected: Some(true),
                port: Some(443),
                log: if is_silent {
                    None
                } else {
                    Some(format!("Synced {} quest(s) via Discord API.", count))
                },
                ..Default::default()
            },
        );
    }

    Ok(())
}

#[tauri::command]
async fn open_quest_in_discord(quest_id: String) -> Result<(), String> {
    let clean_id: String = quest_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let deep_link = if clean_id.is_empty() {
        "discord://-/quest-home".to_string()
    } else {
        format!("discord://-/quests/{}", clean_id)
    };
    open_deep_link(&deep_link);
    Ok(())
}

#[tauri::command]
async fn accept_quest(
    app: AppHandle,
    state: State<'_, AppState>,
    quest_id: String,
    skip_refresh: Option<bool>,
) -> Result<Value, String> {
    let (token, _user, bn) = ensure_authenticated(&state, false).await?;
    let skip_fallback = skip_refresh.unwrap_or(false);

    let sealed = {
        let quests = state.cached_quests.lock().await;
        quests
            .iter()
            .find(|q| q.id == quest_id)
            .and_then(|q| q.traffic_metadata_sealed.clone())
    };

    let mut hit_rate_limit = false;
    let mut last_err = String::new();
    let mut ok = false;

    for _attempt in 0..3 {
        match enroll_quest(&state.http, &token, bn, &quest_id, sealed.as_deref()).await {
            Ok(_) => {
                ok = true;
                break;
            }
            Err(ApiError::RateLimited { retry_after }) => {
                hit_rate_limit = true;
                let wait_ms = ((retry_after * 1000.0).ceil() as u64).clamp(1500, 15000);
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            }
            Err(ApiError::Unauthorized) => {
                if let Ok((new_tok, _, new_bn)) = ensure_authenticated(&state, true).await {
                    if enroll_quest(&state.http, &new_tok, new_bn, &quest_id, sealed.as_deref())
                        .await
                        .is_ok()
                    {
                        ok = true;
                        break;
                    }
                }
                last_err = "Unauthorized".into();
                break;
            }
            Err(e) => {
                last_err = e.to_string();
                break;
            }
        }
    }

    let msg = if ok {
        "Quest accepted!".to_string()
    } else if hit_rate_limit {
        "Rate limited by Discord — paused briefly.".to_string()
    } else {
        format!("Needs confirmation in Discord ({})", last_err)
    };

    if !skip_fallback {
        emit_log(&app, &msg);
        let _ = refresh_quests(app, state, Some(true)).await;
    }

    Ok(json!({
        "ok": ok,
        "rateLimited": hit_rate_limit,
        "message": msg
    }))
}

#[tauri::command]
async fn claim_rewards(
    app: AppHandle,
    state: State<'_, AppState>,
    target_quest_id: Option<String>,
) -> Result<(), String> {
    let (token, _user, bn) = ensure_authenticated(&state, false).await?;
    let quests = fetch_quests(&state.http, &token, bn)
        .await
        .map_err(|e| e.to_string())?;

    let targets: Vec<ParsedQuest> = quests
        .into_iter()
        .filter(|q| {
            if let Some(ref tid) = target_quest_id {
                if &q.id != tid {
                    return false;
                }
            }
            q.completed && !q.claimed
        })
        .collect();

    if targets.is_empty() {
        emit_log(&app, "No unclaimed completed quests found.");
        return Ok(());
    }

    let mut claimed_count = 0usize;
    let mut needs_captcha = false;

    for q in targets {
        match claim_quest_reward(&state.http, &token, bn, &q.id, q.reward_platform).await {
            Ok(_) => {
                claimed_count += 1;
                emit_log(&app, format!("Claimed reward for {}!", q.quest_name));
            }
            Err(ApiError::CaptchaRequired(_)) => {
                needs_captcha = true;
                emit_log(
                    &app,
                    format!(
                        "{} requires Captcha confirmation — opening Discord Quest Home...",
                        q.quest_name
                    ),
                );
            }
            Err(ApiError::RateLimited { retry_after }) => {
                let wait_ms = ((retry_after * 1000.0).ceil() as u64).clamp(1500, 15000);
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                if claim_quest_reward(&state.http, &token, bn, &q.id, q.reward_platform)
                    .await
                    .is_ok()
                {
                    claimed_count += 1;
                }
            }
            Err(e) => {
                needs_captcha = true;
                emit_log(&app, format!("Claim fallback for {}: {}", q.quest_name, e));
            }
        }
    }

    if needs_captcha {
        open_deep_link("discord://-/quest-home");
    } else if claimed_count > 0 {
        emit_log(&app, format!("Verified & claimed {} reward(s)!", claimed_count));
    }

    refresh_quests(app, state, Some(true)).await?;
    Ok(())
}

#[tauri::command]
async fn pause_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.is_paused.store(true, Ordering::Relaxed);
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "STATE".into(),
            running: Some(true),
            state_label: Some("Paused".into()),
            detail: Some("Paused by user.".into()),
            log: Some("Quest runner paused.".into()),
            ..Default::default()
        },
    );
    Ok(())
}

#[tauri::command]
async fn resume_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.is_paused.store(false, Ordering::Relaxed);
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "STATE".into(),
            running: Some(true),
            state_label: Some("RUNNING".into()),
            detail: Some("Resumed by user.".into()),
            log: Some("Quest runner resumed.".into()),
            ..Default::default()
        },
    );
    Ok(())
}

#[tauri::command]
async fn stop_quests(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.run_generation.fetch_add(1, Ordering::Relaxed);
    state.is_running.store(false, Ordering::Relaxed);
    state.is_paused.store(false, Ordering::Relaxed);
    clear_gateway_session(&state).await;

    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "STATE".into(),
            running: Some(false),
            state_label: Some("Stopped".into()),
            remaining_count: Some(0),
            detail: Some("Stopped by user.".into()),
            log: Some("Stopped all active quests and cleared Gateway presence.".into()),
            ..Default::default()
        },
    );
    let _ = app.emit(
        "studio-event",
        StudioEvent {
            kind: "ENGINE_INFO".into(),
            proc_status: Some("Stopped".into()),
            ..Default::default()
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
    if state.is_running.load(Ordering::Relaxed) {
        return Ok(());
    }

    let (token, user, bn) = ensure_authenticated(&state, false).await?;
    let all_quests = fetch_quests(&state.http, &token, bn)
        .await
        .map_err(|e| e.to_string())?;

    let queue: Vec<ParsedQuest> = all_quests
        .into_iter()
        .filter(|q| {
            if let Some(ref tid) = target_quest_id {
                return &q.id == tid && !q.completed && !q.expired;
            }
            if q.completed || q.expired || q.is_interactive {
                return false;
            }
            let is_video = q.task_type == "WATCH_VIDEO" || q.task_type == "WATCH_VIDEO_ON_MOBILE";
            q.enrolled || is_video
        })
        .collect();

    if queue.is_empty() {
        let _ = app.emit(
            "studio-event",
            StudioEvent {
                kind: "STATE".into(),
                running: Some(false),
                state_label: Some("Idle".into()),
                remaining_count: Some(0),
                detail: Some("No eligible quests in queue.".into()),
                log: Some("No eligible quests found to run.".into()),
                ..Default::default()
            },
        );
        return Ok(());
    }

    let my_gen = state.run_generation.fetch_add(1, Ordering::Relaxed) + 1;
    state.is_running.store(true, Ordering::Relaxed);
    state.is_paused.store(false, Ordering::Relaxed);

    let is_running = Arc::clone(&state.is_running);
    let is_paused = Arc::clone(&state.is_paused);
    let run_gen = Arc::clone(&state.run_generation);
    let http = state.http.clone();
    let app_clone = app.clone();

    tauri::async_runtime::spawn(async move {
        let total = queue.len();
        let _ = app_clone.emit(
            "studio-event",
            StudioEvent {
                kind: "STATE".into(),
                running: Some(true),
                state_label: Some("RUNNING".into()),
                remaining_count: Some(total as u32),
                detail: Some(format!("Queued {} quest(s)...", total)),
                ..Default::default()
            },
        );

        let mut completed_all = true;

        for (idx, mut q) in queue.into_iter().enumerate() {
            if !is_running.load(Ordering::Relaxed) || run_gen.load(Ordering::Relaxed) != my_gen {
                completed_all = false;
                break;
            }

            let remaining = (total - idx) as u32;

            if q.is_interactive {
                emit_log(
                    &app_clone,
                    format!("{} is an interactive quest — opening Discord...", q.quest_name),
                );
                open_deep_link(&format!("discord://-/quests/{}", q.id));
                continue;
            }

            // Auto-enroll if not yet enrolled
            if !q.enrolled {
                emit_log(&app_clone, format!("Enrolling in {}...", q.quest_name));
                match enroll_quest(
                    &http,
                    &token,
                    bn,
                    &q.id,
                    q.traffic_metadata_sealed.as_deref(),
                )
                .await
                {
                    Ok(_) => {
                        q.enrolled = true;
                    }
                    Err(ApiError::RateLimited { retry_after }) => {
                        let wait_ms = ((retry_after * 1000.0).ceil() as u64).clamp(1500, 15000);
                        emit_log(
                            &app_clone,
                            format!("Rate limited during enroll — waiting {:.1}s...", retry_after),
                        );
                        if !interruptible_sleep(&is_running, &is_paused, &run_gen, my_gen, wait_ms).await {
                            completed_all = false;
                            break;
                        }
                        if enroll_quest(
                            &http,
                            &token,
                            bn,
                            &q.id,
                            q.traffic_metadata_sealed.as_deref(),
                        )
                        .await
                        .is_ok()
                        {
                            q.enrolled = true;
                        }
                    }
                    Err(e) => {
                        emit_log(&app_clone, format!("Enroll failed for {}: {}", q.quest_name, e));
                        continue;
                    }
                }
            }

            let is_video =
                q.task_type == "WATCH_VIDEO" || q.task_type == "WATCH_VIDEO_ON_MOBILE";

            if is_video {
                let _ = app_clone.emit(
                    "studio-event",
                    StudioEvent {
                        kind: "ENGINE_INFO".into(),
                        proc_status: Some("REST Video Engine".into()),
                        ..Default::default()
                    },
                );

                let mut current = q.seconds_done;
                let target = q.seconds_needed.max(1.0);

                while current < target {
                    if !wait_if_paused(&is_running, &is_paused, &run_gen, my_gen).await {
                        completed_all = false;
                        break;
                    }

                    let next_ts = (current + 7.0).min(target);
                    match send_video_progress(&http, &token, bn, &q.id, next_ts).await {
                        Ok(res) => {
                            current = next_ts;
                            let server_done = res
                                .pointer("/completed_at")
                                .map(|v| !v.is_null())
                                .unwrap_or(false)
                                || current >= target;

                            let _ = app_clone.emit(
                                "studio-event",
                                StudioEvent {
                                    kind: "PROGRESS".into(),
                                    quest_id: Some(q.id.clone()),
                                    seconds_done: Some(current),
                                    remaining_count: Some(remaining),
                                    enrolled: Some(true),
                                    completed: Some(server_done),
                                    detail: Some(format!("Watching {}...", q.quest_name)),
                                    ..Default::default()
                                },
                            );

                            if server_done {
                                q.completed = true;
                                break;
                            }
                        }
                        Err(ApiError::RateLimited { retry_after }) => {
                            let wait_ms =
                                ((retry_after * 1000.0).ceil() as u64).clamp(1500, 20000);
                            emit_log(
                                &app_clone,
                                format!("Video API rate limited — resuming in {:.1}s...", retry_after),
                            );
                            if !interruptible_sleep(&is_running, &is_paused, &run_gen, my_gen, wait_ms)
                                .await
                            {
                                completed_all = false;
                                break;
                            }
                            continue;
                        }
                        Err(e) => {
                            emit_log(&app_clone, format!("Video progress error: {}", e));
                            break;
                        }
                    }

                    if !interruptible_sleep(&is_running, &is_paused, &run_gen, my_gen, 1200).await {
                        completed_all = false;
                        break;
                    }
                }
            } else {
                // Desktop Game / Stream / Activity via Gateway OP 2 + OP 3 + Heartbeat
                let state_handle = app_clone.state::<AppState>();
                let gw = match GatewaySession::connect(&token).await {
                    Ok(session) => Arc::new(session),
                    Err(e) => {
                        emit_log(&app_clone, format!("Gateway error for {}: {}", q.quest_name, e));
                        continue;
                    }
                };
                *state_handle.gateway.lock().await = Some(Arc::clone(&gw));

                if let Err(e) = gw.set_playing_presence(&q.app_id, &q.app_name).await {
                    emit_log(&app_clone, format!("Presence update error: {}", e));
                }

                let exe_path = if q.task_type == "PLAY_ON_DESKTOP" {
                    Some(fetch_win32_exe_name(&http, &token, bn, &q.app_id, &q.app_name).await)
                } else {
                    None
                };

                let _ = app_clone.emit(
                    "studio-event",
                    StudioEvent {
                        kind: "ENGINE_INFO".into(),
                        app_id: Some(q.app_id.clone()),
                        exe_path: exe_path.clone(),
                        proc_status: Some("Gateway Presence Active".into()),
                        log: Some(format!(
                            "Connected to Discord Gateway for {} ({}).",
                            q.quest_name, q.task_type
                        )),
                        ..Default::default()
                    },
                );

                let mut current = q.seconds_done;
                let target = q.seconds_needed.max(1.0);

                while !q.completed {
                    if !wait_if_paused(&is_running, &is_paused, &run_gen, my_gen).await {
                        completed_all = false;
                        break;
                    }

                    let is_terminal = current >= target;
                    let payload = match q.task_type.as_str() {
                        "PLAY_ON_DESKTOP" => json!({
                            "application_id": q.app_id,
                            "executable_path": exe_path,
                            "terminal": is_terminal
                        }),
                        "STREAM_ON_DESKTOP" => json!({
                            "stream_key": format!("call:{}:{}", user.id, user.id),
                            "terminal": is_terminal
                        }),
                        "PLAY_ACTIVITY" => json!({
                            "stream_key": format!("call:{}:1", user.id),
                            "terminal": is_terminal
                        }),
                        _ => json!({ "terminal": is_terminal }),
                    };

                    match send_quest_heartbeat(&http, &token, bn, &q.id, &payload).await {
                        Ok(res) => {
                            let server_val = res
                                .pointer(&format!("/progress/{}/value", q.task_type))
                                .and_then(|v| v.as_f64())
                                .or_else(|| res.get("stream_progress_seconds").and_then(|v| v.as_f64()))
                                .unwrap_or_else(|| (current + 25.0).min(target));

                            current = server_val.max(current);
                            let done = res
                                .get("completed_at")
                                .map(|v| !v.is_null())
                                .unwrap_or(false)
                                || current >= target;

                            let _ = app_clone.emit(
                                "studio-event",
                                StudioEvent {
                                    kind: "PROGRESS".into(),
                                    quest_id: Some(q.id.clone()),
                                    seconds_done: Some(current),
                                    remaining_count: Some(remaining),
                                    enrolled: Some(true),
                                    completed: Some(done),
                                    detail: Some(format!(
                                        "Syncing {} via Gateway heartbeat...",
                                        q.quest_name
                                    )),
                                    ..Default::default()
                                },
                            );

                            if done {
                                // Send terminal: true once if not already sent
                                if !is_terminal {
                                    let mut term_payload = payload.clone();
                                    if let Some(obj) = term_payload.as_object_mut() {
                                        obj.insert("terminal".into(), Value::Bool(true));
                                    }
                                    let _ = send_quest_heartbeat(&http, &token, bn, &q.id, &term_payload).await;
                                }
                                q.completed = true;
                                break;
                            }
                        }
                        Err(ApiError::RateLimited { retry_after }) => {
                            let wait_ms =
                                ((retry_after * 1000.0).ceil() as u64).clamp(2000, 30000);
                            emit_log(
                                &app_clone,
                                format!("Heartbeat rate limited — resuming in {:.1}s...", retry_after),
                            );
                            if !interruptible_sleep(&is_running, &is_paused, &run_gen, my_gen, wait_ms)
                                .await
                            {
                                completed_all = false;
                                break;
                            }
                            continue;
                        }
                        Err(e) => {
                            emit_log(&app_clone, format!("Heartbeat error: {}", e));
                        }
                    }

                    if !interruptible_sleep(&is_running, &is_paused, &run_gen, my_gen, 25_000).await {
                        completed_all = false;
                        break;
                    }
                }

                clear_gateway_session(&state_handle).await;
            }

            if !completed_all {
                break;
            }

            if q.completed && auto_claim {
                match claim_quest_reward(&http, &token, bn, &q.id, q.reward_platform).await {
                    Ok(_) => {
                        let _ = app_clone.emit(
                            "studio-event",
                            StudioEvent {
                                kind: "PROGRESS".into(),
                                quest_id: Some(q.id.clone()),
                                completed: Some(true),
                                claimed: Some(true),
                                remaining_count: Some(remaining.saturating_sub(1)),
                                log: Some(format!("Auto-claimed reward for {}!", q.quest_name)),
                                ..Default::default()
                            },
                        );
                    }
                    Err(ApiError::CaptchaRequired(_)) => {
                        emit_log(
                            &app_clone,
                            format!(
                                "{} completed! Captcha required to claim — opening Discord Quest Home...",
                                q.quest_name
                            ),
                        );
                        open_deep_link("discord://-/quest-home");
                    }
                    Err(e) => {
                        emit_log(&app_clone, format!("Auto-claim note for {}: {}", q.quest_name, e));
                    }
                }
            }
        }

        if run_gen.load(Ordering::Relaxed) == my_gen {
            is_running.store(false, Ordering::Relaxed);
            is_paused.store(false, Ordering::Relaxed);
            let state_handle = app_clone.state::<AppState>();
            clear_gateway_session(&state_handle).await;

            let _ = app_clone.emit(
                "studio-event",
                StudioEvent {
                    kind: "STATE".into(),
                    running: Some(false),
                    state_label: Some(if completed_all { "Completed" } else { "Stopped" }.into()),
                    remaining_count: Some(0),
                    detail: Some(if completed_all {
                        "All queued quests finished!".into()
                    } else {
                        "Quest runner stopped.".into()
                    }),
                    ..Default::default()
                },
            );
            let _ = app_clone.emit(
                "studio-event",
                StudioEvent {
                    kind: "ENGINE_INFO".into(),
                    proc_status: Some("Idle".into()),
                    ..Default::default()
                },
            );
        }
    });

    Ok(())
}

fn main() {
    let http = reqwest::Client::builder()
        .tcp_nodelay(true)
        .pool_max_idle_per_host(8)
        .timeout(Duration::from_secs(15))
        .build()
        .expect("Failed to build HTTP client");

    tauri::Builder::default()
        .manage(AppState {
            http,
            token: AsyncMutex::new(None),
            user: AsyncMutex::new(None),
            build_number: AsyncMutex::new(None),
            is_running: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            run_generation: Arc::new(AtomicU64::new(0)),
            gateway: AsyncMutex::new(None),
            cached_quests: AsyncMutex::new(Vec::new()),
            leveldb_fp: AsyncMutex::new(None),
            client_channel: AsyncMutex::new("discord".into()),
            last_sync_at: AsyncMutex::new(None),
            discovered_accounts: AsyncMutex::new(Vec::new()),
            sync_lock: AsyncMutex::new(()),
            rate_limit_until: AsyncMutex::new(None),
            last_quests_json: AsyncMutex::new(String::new()),
        })
        .manage(updater::UpdaterState::default())
        .setup(|app| {
            std::thread::spawn(updater::cleanup_old_update_files);
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let st = handle.state::<AppState>();
                // Pre-authenticate and pre-fetch quests in parallel while WebView2 initializes
                {
                    let _sync_guard = st.sync_lock.lock().await;
                    if let Ok((tok, _usr, bn)) = ensure_authenticated(&st, false).await {
                        if let Ok(quests) = fetch_quests(&st.http, &tok, bn).await {
                            *st.cached_quests.lock().await = quests;
                            *st.last_sync_at.lock().await = Some(std::time::Instant::now());
                        }
                    }
                }
                let bn = fetch_client_build_number(&st.http).await;
                *st.build_number.lock().await = Some(bn);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            check_discord_connection,
            rescan_discord_accounts,
            get_accounts,
            switch_account,
            save_manual_token,
            clear_saved_session,
            refresh_quests,
            open_quest_in_discord,
            accept_quest,
            run_quests,
            pause_quests,
            resume_quests,
            claim_rewards,
            stop_quests,
            updater::check_github_update,
            updater::install_manual_update,
            updater::get_github_live_status
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                state.run_generation.fetch_add(1, Ordering::Relaxed);
                state.is_running.store(false, Ordering::Relaxed);
                state.is_paused.store(false, Ordering::Relaxed);

                let has_gateway = state
                    .gateway
                    .try_lock()
                    .map(|g| g.is_some())
                    .unwrap_or(false);

                if has_gateway {
                    api.prevent_close();
                    let app_handle = window.app_handle().clone();
                    let _ = window.hide();
                    tauri::async_runtime::spawn(async move {
                        let st = app_handle.state::<AppState>();
                        let _ = tokio::time::timeout(
                            Duration::from_millis(1500),
                            clear_gateway_session(&st),
                        )
                        .await;
                        app_handle.exit(0);
                    });
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
