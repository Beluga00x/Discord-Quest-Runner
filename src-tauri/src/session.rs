use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};

const KNOWN_CLIENT_FOLDERS: [&str; 12] = [
    "discord",
    "discordptb",
    "discordcanary",
    "discorddevelopment",
    "phoenix",
    "Phoenix",
    "PhoenixClient",
    "phoenix-discord",
    "vesktop",
    "equibop",
    "legcord",
    "armcord",
];
const TOKEN_PREFIX: &[u8] = b"dQw4w9WgXcQ:";

#[derive(Debug, Clone)]
struct ClientLevelDb {
    channel: String,
    local_state: PathBuf,
    leveldb_dir: PathBuf,
    latest_mtime_ms: u64,
    dir_fp: u64,
}

fn dir_stats(leveldb_dir: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(leveldb_dir) else {
        return (0, 0);
    };
    let mut max_ms = 0u64;
    let mut fp = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let is_db = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("ldb") || e.eq_ignore_ascii_case("log"))
            .unwrap_or(false);
        if !is_db {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let len = meta.len();
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            max_ms = max_ms.max(mtime_ms);
            fp = fp.wrapping_add(len.wrapping_mul(31) ^ mtime_ms);
        }
    }
    (max_ms, fp)
}

/// Finds all installed Discord & Phoenix / custom client LevelDB directories,
/// ordered by most recently active (`latest_mtime_ms` descending).
fn discover_client_leveldbs() -> Vec<ClientLevelDb> {
    let roaming = appdata_roaming();
    let mut candidates = Vec::new();
    let mut seen_dirs = HashSet::new();

    let mut try_add = |name: String, base_dir: PathBuf| {
        for sub in [base_dir.clone(), base_dir.join("sessionData")] {
            let local_state = sub.join("Local State");
            let leveldb_dir = sub.join("Local Storage").join("leveldb");
            if local_state.exists() && leveldb_dir.exists() && seen_dirs.insert(leveldb_dir.clone()) {
                let (latest_mtime_ms, dir_fp) = dir_stats(&leveldb_dir);
                candidates.push(ClientLevelDb {
                    channel: name.clone(),
                    local_state,
                    leveldb_dir,
                    latest_mtime_ms,
                    dir_fp,
                });
            }
        }
    };

    for folder in KNOWN_CLIENT_FOLDERS {
        try_add(folder.to_string(), roaming.join(folder));
    }

    // Also scan %AppData% for any other Discord/Phoenix-named client folders
    if let Ok(entries) = fs::read_dir(&roaming) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower.contains("discord") || lower.contains("phoenix") || lower.contains("vesktop") {
                    try_add(name.to_string(), p);
                }
            }
        }
    }

    // Most recently modified LevelDB first so whichever client (Normal Discord or Phoenix) is active wins
    candidates.sort_by(|a, b| b.latest_mtime_ms.cmp(&a.latest_mtime_ms));
    candidates
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedSession {
    pub encrypted_token: String,
    pub channel: String,
    pub updated_at: String,
    #[serde(default)]
    pub leveldb_fp: Option<u64>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LoadedSession {
    pub token: String,
    pub channel: String,
    pub leveldb_fp: Option<u64>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub handle: Option<String>,
    pub avatar: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredToken {
    pub token: String,
    pub channel: String,
}

/// Encrypts arbitrary bytes with Windows DPAPI (CurrentUser scope).
pub fn dpapi_encrypt(plain: &[u8]) -> Result<Vec<u8>, String> {
    if plain.is_empty() {
        return Err("Cannot DPAPI-encrypt empty data".into());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err("CryptProtectData failed".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as _);
    }
    Ok(result)
}

/// Decrypts Windows DPAPI-protected bytes.
pub fn dpapi_decrypt(encrypted: &[u8]) -> Result<Vec<u8>, String> {
    if encrypted.is_empty() {
        return Err("Cannot DPAPI-decrypt empty data".into());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: encrypted.len() as u32,
        pbData: encrypted.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err("CryptUnprotectData failed".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as _);
    }
    Ok(result)
}

fn appdata_roaming() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(std::env::var("APPDATA").unwrap_or_default()))
}

fn appdata_local() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()))
}

pub fn session_cache_path() -> PathBuf {
    appdata_local()
        .join("DiscordQuestRunner")
        .join("session.json")
}

/// Ensures `"DANGEROUS_ENABLE_DEVTOOLS_ONLY_ENABLE_IF_YOU_KNOW_WHAT_YOURE_DOING": true`
/// is preserved or added cleanly in `%AppData%\<channel>\settings.json` when Discord/Phoenix exists.
pub fn ensure_devtools_setting_for_channels() {
    let roaming = appdata_roaming();
    for channel in ["discord", "discordptb", "discordcanary", "phoenix", "Phoenix"] {
        let dir = roaming.join(channel);
        if dir.exists() {
            ensure_devtools_setting(&dir.join("settings.json"));
        }
    }
}

pub fn ensure_devtools_setting(settings_path: &Path) -> bool {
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

/// Loads the DPAPI-encrypted cached token from `%LocalAppData%\DiscordQuestRunner\session.json`.
pub fn load_cached_session() -> Option<LoadedSession> {
    let path = session_cache_path();
    let raw = fs::read_to_string(path).ok()?;
    let cached: CachedSession = serde_json::from_str(&raw).ok()?;
    let encrypted = general_purpose::STANDARD
        .decode(cached.encrypted_token.trim())
        .ok()?;
    let decrypted = dpapi_decrypt(&encrypted).ok()?;
    let token = String::from_utf8(decrypted).ok()?;
    let token = token.trim().to_string();
    if token.is_empty() {
        return None;
    }
    Some(LoadedSession {
        token,
        channel: cached.channel,
        leveldb_fp: cached.leveldb_fp,
        user_id: cached.user_id,
        username: cached.username,
        handle: cached.handle,
        avatar: cached.avatar,
    })
}

/// Saves a validated token encrypted with Windows DPAPI into `%LocalAppData%\DiscordQuestRunner\session.json`.
pub fn save_cached_session_full(
    token: &str,
    channel: &str,
    leveldb_fp: Option<u64>,
    user_id: Option<&str>,
    username: Option<&str>,
    handle: Option<&str>,
    avatar: Option<&str>,
) -> Result<(), String> {
    let path = session_cache_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create cache dir: {}", e))?;
    }
    let encrypted = dpapi_encrypt(token.trim().as_bytes())?;
    let cached = CachedSession {
        encrypted_token: general_purpose::STANDARD.encode(encrypted),
        channel: channel.to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
        leveldb_fp,
        user_id: user_id.map(str::to_string),
        username: username.map(str::to_string),
        handle: handle.map(str::to_string),
        avatar: avatar.map(str::to_string),
    };
    let serialized = serde_json::to_string_pretty(&cached).map_err(|e| e.to_string())?;
    fs::write(&path, serialized).map_err(|e| format!("Failed to write session.json: {}", e))
}

pub fn clear_cached_session() {
    let _ = fs::remove_file(session_cache_path());
}

/// Reads `%AppData%\<channel>\Local State` and decrypts `os_crypt.encrypted_key` via DPAPI.
fn read_master_key(local_state_path: &Path) -> Result<Vec<u8>, String> {
    let raw = fs::read_to_string(local_state_path)
        .map_err(|e| format!("Failed to read Local State: {}", e))?;
    let val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid Local State JSON: {}", e))?;
    let b64_key = val
        .pointer("/os_crypt/encrypted_key")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing os_crypt.encrypted_key".to_string())?;

    let decoded = general_purpose::STANDARD
        .decode(b64_key)
        .map_err(|e| format!("Invalid base64 encrypted_key: {}", e))?;

    if decoded.len() <= 5 || &decoded[..5] != b"DPAPI" {
        return Err("encrypted_key missing DPAPI prefix".into());
    }
    dpapi_decrypt(&decoded[5..])
}

/// Decrypts a `dQw4w9WgXcQ:<base64>` token blob using AES-256-GCM.
/// Layout: bytes `0..3` = version (`v10`/`v11`), `3..15` = 12-byte nonce, `15..` = ciphertext + tag.
pub fn decrypt_token_blob(b64_blob: &str, master_key: &[u8]) -> Result<String, String> {
    if master_key.len() != 32 {
        return Err(format!("Expected 32-byte AES-256 key, got {}", master_key.len()));
    }
    let cleaned = b64_blob.trim();
    let raw = general_purpose::STANDARD
        .decode(cleaned)
        .or_else(|_| general_purpose::URL_SAFE.decode(cleaned))
        .map_err(|e| format!("Base64 decode error: {}", e))?;

    if raw.len() < 15 + 16 {
        return Err("Encrypted token blob too short".into());
    }
    let nonce = Nonce::from_slice(&raw[3..15]);
    let ciphertext = &raw[15..];
    let cipher = Aes256Gcm::new_from_slice(master_key).map_err(|e| e.to_string())?;
    let plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| "AES-256-GCM decryption failed".to_string())?;

    let token = String::from_utf8(plaintext).map_err(|_| "Token is not valid UTF-8".to_string())?;
    Ok(token)
}

/// Extracts all `dQw4w9WgXcQ:<base64>` blobs from an arbitrary byte buffer.
/// Returns `(is_active_token_key, blob)` pairs.
fn extract_token_blobs_tagged(data: &[u8]) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + TOKEN_PREFIX.len() < data.len() {
        if let Some(pos) = data[i..]
            .windows(TOKEN_PREFIX.len())
            .position(|w| w == TOKEN_PREFIX)
        {
            let match_idx = i + pos;
            let start = match_idx + TOKEN_PREFIX.len();
            let mut end = start;
            while end < data.len() {
                let b = data[end];
                if b.is_ascii_alphanumeric()
                    || b == b'+'
                    || b == b'/'
                    || b == b'='
                    || b == b'-'
                    || b == b'_'
                {
                    end += 1;
                } else {
                    break;
                }
            }
            if end > start + 20 {
                if let Ok(s) = std::str::from_utf8(&data[start..end]) {
                    // Check preceding bytes to see if this belongs to the active `token` key
                    // (as opposed to the multi-account `tokens` JSON map).
                    let ctx_start = match_idx.saturating_sub(48);
                    let ctx = &data[ctx_start..match_idx];
                    let has_token = ctx.windows(5).any(|w| w == b"token");
                    let has_tokens = ctx.windows(6).any(|w| w == b"tokens");
                    let is_active_key = has_token && !has_tokens;
                    out.push((is_active_key, s.to_string()));
                }
            }
            i = end;
        } else {
            break;
        }
    }
    out
}

fn extract_token_blobs(data: &[u8], out: &mut Vec<String>) {
    for (_, blob) in extract_token_blobs_tagged(data) {
        if !out.contains(&blob) {
            out.push(blob);
        }
    }
}

/// Fast metadata-only fingerprint of Discord & Phoenix LevelDB directories to detect account switches.
pub fn leveldb_fingerprint() -> u64 {
    let mut fp: u64 = 0;
    for client in discover_client_leveldbs() {
        fp = fp.wrapping_add(client.dir_fp);
    }
    fp
}

/// Reads an unsigned LEB128 varint64 from `buf` starting at `pos`, advancing `pos`.
fn read_varint64(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let byte = buf[*pos];
        *pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

/// Reads a LevelDB BlockHandle (`offset`, `size`) as two varint64 values.
fn read_block_handle(buf: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
    let offset = read_varint64(buf, pos)? as usize;
    let size = read_varint64(buf, pos)? as usize;
    Some((offset, size))
}

/// Reads a LevelDB SSTable block at `(offset, size)` and decompresses it if Snappy-compressed (`type == 1`).
fn read_sstable_block(file_bytes: &[u8], offset: usize, size: usize) -> Option<Vec<u8>> {
    // Each block is followed by 1 byte compression_type + 4 bytes crc32
    let end = offset.checked_add(size)?;
    if end + 5 > file_bytes.len() {
        return None;
    }
    let block_data = &file_bytes[offset..end];
    let comp_type = file_bytes[end];
    match comp_type {
        0 => Some(block_data.to_vec()), // kNoCompression
        1 => snap::raw::Decoder::new().decompress_vec(block_data).ok(), // kSnappyCompression
        _ => None,
    }
}

/// Parses a LevelDB `.ldb` SSTable's index block to decompress all Snappy data blocks
/// and extract any `dQw4w9WgXcQ:<base64>` token blobs.
fn extract_from_sstable(file_bytes: &[u8], out: &mut Vec<String>) {
    // Always scan raw bytes as well (handles uncompressed blocks or partial files)
    extract_token_blobs(file_bytes, out);

    // LevelDB SSTable footer is 48 bytes at the end of the file, ending with 8-byte magic:
    // 0xdb4775248b80fb57 (little-endian: 57 fb 80 8b 24 75 47 db)
    const FOOTER_SIZE: usize = 48;
    const MAGIC: u64 = 0xdb4775248b80fb57;
    if file_bytes.len() < FOOTER_SIZE {
        return;
    }
    let footer = &file_bytes[file_bytes.len() - FOOTER_SIZE..];
    let magic_bytes: [u8; 8] = footer[40..48].try_into().unwrap_or([0; 8]);
    if u64::from_le_bytes(magic_bytes) != MAGIC {
        return;
    }

    let mut pos = 0;
    // Skip metaindex_handle
    if read_block_handle(footer, &mut pos).is_none() {
        return;
    }
    let Some((index_offset, index_size)) = read_block_handle(footer, &mut pos) else {
        return;
    };
    let Some(index_block) = read_sstable_block(file_bytes, index_offset, index_size) else {
        return;
    };

    // Parse entries in the index block:
    // Each entry: shared_bytes (varint32), unshared_bytes (varint32), value_len (varint32),
    // key_delta (unshared_bytes), value (value_len = BlockHandle)
    if index_block.len() < 4 {
        return;
    }
    let num_restarts = u32::from_le_bytes(
        index_block[index_block.len() - 4..]
            .try_into()
            .unwrap_or([0; 4]),
    ) as usize;
    let restarts_offset = index_block
        .len()
        .saturating_sub(4 + num_restarts.saturating_mul(4));

    let mut idx_pos = 0;
    while idx_pos < restarts_offset {
        let Some(_shared) = read_varint64(&index_block, &mut idx_pos) else {
            break;
        };
        let Some(unshared) = read_varint64(&index_block, &mut idx_pos) else {
            break;
        };
        let Some(val_len) = read_varint64(&index_block, &mut idx_pos) else {
            break;
        };
        let unshared = unshared as usize;
        let val_len = val_len as usize;
        if idx_pos + unshared + val_len > restarts_offset {
            break;
        }
        idx_pos += unshared;
        let val_slice = &index_block[idx_pos..idx_pos + val_len];
        idx_pos += val_len;

        let mut h_pos = 0;
        if let Some((data_off, data_size)) = read_block_handle(val_slice, &mut h_pos) {
            if let Some(decompressed) = read_sstable_block(file_bytes, data_off, data_size) {
                extract_token_blobs(&decompressed, out);
            }
        }
    }
}

/// Scans `%AppData%\discord*` and Phoenix/custom client Local Storage LevelDBs
/// (ordered by most recently active) and returns all unique decrypted candidate tokens.
pub fn discover_tokens_from_leveldb() -> Vec<DiscoveredToken> {
    ensure_devtools_setting_for_channels();

    let mut results = Vec::new();
    let mut seen = HashSet::new();

    for client in discover_client_leveldbs() {
        let Ok(master_key) = read_master_key(&client.local_state) else {
            continue;
        };

        let Ok(entries) = fs::read_dir(&client.leveldb_dir) else {
            continue;
        };

        // Sort so .log (newest writes) and higher-numbered .ldb files are checked first
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("ldb") || ext.eq_ignore_ascii_case("log"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort_by(|a, b| {
            let a_is_log = a.extension().and_then(|e| e.to_str()) == Some("log");
            let b_is_log = b.extension().and_then(|e| e.to_str()) == Some("log");
            let a_mtime = fs::metadata(a).and_then(|m| m.modified()).ok();
            let b_mtime = fs::metadata(b).and_then(|m| m.modified()).ok();
            b_is_log
                .cmp(&a_is_log)
                .then_with(|| b_mtime.cmp(&a_mtime))
                .then_with(|| b.cmp(a))
        });

        let mut active_blobs = Vec::new();
        let mut fallback_blobs = Vec::new();
        for file_path in files {
            let Ok(bytes) = fs::read(&file_path) else {
                continue;
            };
            let is_ldb = file_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("ldb"))
                .unwrap_or(false);

            if is_ldb {
                let mut ldb_blobs = Vec::new();
                extract_from_sstable(&bytes, &mut ldb_blobs);
                for b in ldb_blobs {
                    if !fallback_blobs.contains(&b) {
                        fallback_blobs.push(b);
                    }
                }
            } else {
                // LevelDB .log appends newer writes at the end of the file, so iterate in reverse!
                let tagged = extract_token_blobs_tagged(&bytes);
                for (is_active, b) in tagged.into_iter().rev() {
                    if is_active {
                        if !active_blobs.contains(&b) {
                            active_blobs.push(b);
                        }
                    } else if !fallback_blobs.contains(&b) {
                        fallback_blobs.push(b);
                    }
                }
            }
        }

        let ordered_blobs = active_blobs.into_iter().chain(fallback_blobs.into_iter());
        for blob in ordered_blobs {
            if let Ok(token) = decrypt_token_blob(&blob, &master_key) {
                let trimmed = token.trim().to_string();
                if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
                    results.push(DiscoveredToken {
                        token: trimmed,
                        channel: client.channel.clone(),
                    });
                }
            }
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::OsRng;
    use aes_gcm::AeadCore;

    #[test]
    fn test_aes_gcm_token_roundtrip() {
        let key = [0x42u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let token = "MTIzNDU2Nzg5MDEyMzQ1Njc4OQ.G12345.fake_token_payload";
        let ciphertext = cipher.encrypt(&nonce, token.as_bytes()).unwrap();

        let mut blob = Vec::new();
        blob.extend_from_slice(b"v10");
        blob.extend_from_slice(nonce.as_slice());
        blob.extend_from_slice(&ciphertext);

        let b64 = general_purpose::STANDARD.encode(&blob);
        let decrypted = decrypt_token_blob(&b64, &key).unwrap();
        assert_eq!(decrypted, token);
    }

    #[test]
    fn test_snappy_sstable_block_extraction() {
        let payload = b"some_prefix_dQw4w9WgXcQ:AAAAbbbbCCCCddddEEEEffffGGGGhhhh_suffix";
        let compressed = snap::raw::Encoder::new().compress_vec(payload).unwrap();

        let mut file_bytes = Vec::new();
        let data_offset = 0usize;
        let data_size = compressed.len();
        file_bytes.extend_from_slice(&compressed);
        file_bytes.push(1); // kSnappyCompression
        file_bytes.extend_from_slice(&[0u8; 4]); // crc32

        // Build minimal index block: 1 entry pointing to (0, data_size)
        let mut handle_bytes = Vec::new();
        fn push_varint(v: u64, out: &mut Vec<u8>) {
            let mut n = v;
            while n >= 0x80 {
                out.push((n as u8 & 0x7f) | 0x80);
                n >>= 7;
            }
            out.push(n as u8);
        }
        push_varint(data_offset as u64, &mut handle_bytes);
        push_varint(data_size as u64, &mut handle_bytes);

        let index_offset = file_bytes.len();
        let mut index_block = Vec::new();
        push_varint(0, &mut index_block); // shared
        push_varint(1, &mut index_block); // unshared
        push_varint(handle_bytes.len() as u64, &mut index_block);
        index_block.push(b'k'); // key
        index_block.extend_from_slice(&handle_bytes);
        index_block.extend_from_slice(&0u32.to_le_bytes()); // restart 0
        index_block.extend_from_slice(&1u32.to_le_bytes()); // num_restarts = 1
        let index_size = index_block.len();

        file_bytes.extend_from_slice(&index_block);
        file_bytes.push(0); // kNoCompression
        file_bytes.extend_from_slice(&[0u8; 4]);

        // Footer (48 bytes)
        let mut footer = Vec::new();
        push_varint(0, &mut footer); // metaindex offset
        push_varint(0, &mut footer); // metaindex size
        push_varint(index_offset as u64, &mut footer);
        push_varint(index_size as u64, &mut footer);
        footer.resize(40, 0);
        footer.extend_from_slice(&0xdb4775248b80fb57u64.to_le_bytes());
        file_bytes.extend_from_slice(&footer);

        let mut found = Vec::new();
        extract_from_sstable(&file_bytes, &mut found);
        assert_eq!(
            found,
            vec!["AAAAbbbbCCCCddddEEEEffffGGGGhhhh_suffix".to_string()]
        );
    }
}
