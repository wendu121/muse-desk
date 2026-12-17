//! Port of the pure parts of `electron/webdavSync.ts`:
//! - `normalizeWebDavFileUrl` — turns a user supplied WebDAV URL into `{ fileUrl, dirUrl }`
//! - `encryptSyncPayload` / `decryptSyncPayload` — scrypt(N=16384,r=8,p=1) + AES-256-GCM envelope
//!   (`musedesk-e2ee-v1`), byte-compatible with the Electron implementation (same KDF params,
//!   same base64 fields, same JSON shape), so a bundle pushed by v1.x can be pulled by Rust and
//!   vice versa.
//! - `PORTABLE_SETTING_KEYS` / `extract_portable_settings`
//!
//! The HTTP transport (`testWebDav` / `pushWebDav` / `pullWebDav`) stays in the shell for now.

use aes_gcm::aead::{rand_core::RngCore, OsRng};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const ENVELOPE_FORMAT: &str = "musedesk-e2ee-v1";
pub const ENVELOPE_KDF: &str = "scrypt";
pub const ENVELOPE_ALG: &str = "aes-256-gcm";
/// Node `crypto.scryptSync(pass, salt, 32)` defaults: N=16384 (log_n 14), r=8, p=1.
pub const SCRYPT_LOG_N: u8 = 14;
pub const SCRYPT_R: u32 = 8;
pub const SCRYPT_P: u32 = 1;
pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;
pub const IV_LEN: usize = 12;

/// Keys that travel through WebDAV sync (machine-specific keys stay local).
pub const PORTABLE_SETTING_KEYS: [&str; 10] = [
    "theme",
    "language",
    "defaultUrl",
    "autoHibernateMinutes",
    "maxActiveAccounts",
    "dynamicAccent",
    "notifyOnReplyComplete",
    "preloadAccounts",
    "enableMica",
    "globalProxyUrl",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedEnvelope {
    pub format: String,
    pub kdf: String,
    pub alg: String,
    pub salt: String,
    pub iv: String,
    pub tag: String,
    pub ciphertext: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavUrls {
    pub file_url: String,
    pub dir_url: String,
}

/// Keeps only `PORTABLE_SETTING_KEYS` from a settings object (mirrors `extractPortableSettings`).
pub fn extract_portable_settings(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in PORTABLE_SETTING_KEYS {
        if let Some(v) = settings.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    out
}

/// Mirrors `normalizeWebDavFileUrl`.
pub fn normalize_webdav_file_url(raw_url: &str) -> Result<WebDavUrls, String> {
    let trimmed = raw_url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid WebDAV URL: {e}"))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("WebDAV URL must use http:// or https://".to_string());
    }

    let path = parsed.path().to_string();
    if path.to_ascii_lowercase().ends_with(".json") {
        let idx = path.rfind('/');
        let dir_path = match idx {
            Some(i) if i > 0 => &path[..=i],
            _ => "/",
        };
        let dir_url = parsed
            .join(dir_path)
            .map_err(|e| format!("invalid WebDAV directory URL: {e}"))?
            .to_string();
        return Ok(WebDavUrls {
            file_url: parsed.to_string(),
            dir_url,
        });
    }

    let clean_dir_path = if path.ends_with('/') {
        path.clone()
    } else {
        format!("{path}/")
    };
    let dir_url = parsed
        .join(&clean_dir_path)
        .map_err(|e| format!("invalid WebDAV directory URL: {e}"))?
        .to_string();
    let file_url = parsed
        .join(&clean_dir_path)
        .and_then(|d| d.join("musedesk-sync.enc.json"))
        .map_err(|e| format!("invalid WebDAV file URL: {e}"))?
        .to_string();
    Ok(WebDavUrls { file_url, dir_url })
}

fn clean_passphrase(passphrase: &str) -> Result<&str, String> {
    let p = passphrase.trim();
    if p.is_empty() {
        return Err("Sync passphrase is required".to_string());
    }
    Ok(p)
}

fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; KEY_LEN], String> {
    let params = scrypt::Params::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P, KEY_LEN)
        .map_err(|e| format!("invalid scrypt params: {e}"))?;
    let mut key = [0u8; KEY_LEN];
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut key)
        .map_err(|e| format!("scrypt failed: {e}"))?;
    Ok(key)
}

/// Mirrors `encryptSyncPayload`: returns the pretty-printed envelope JSON.
pub fn encrypt_sync_payload(
    plaintext_json: &str,
    passphrase: &str,
    now_ms: i64,
) -> Result<String, String> {
    let pass = clean_passphrase(passphrase)?;
    let mut salt = [0u8; SALT_LEN];
    let mut iv = [0u8; IV_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut iv);

    let key = derive_key(pass, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let nonce = Nonce::from_slice(&iv);
    // aes-gcm appends the 16-byte tag to the ciphertext
    let sealed = cipher
        .encrypt(nonce, plaintext_json.as_bytes())
        .map_err(|_| "encrypt failed".to_string())?;
    let (ciphertext, tag) = sealed.split_at(sealed.len().saturating_sub(16));

    let envelope = EncryptedEnvelope {
        format: ENVELOPE_FORMAT.to_string(),
        kdf: ENVELOPE_KDF.to_string(),
        alg: ENVELOPE_ALG.to_string(),
        salt: B64.encode(salt),
        iv: B64.encode(iv),
        tag: B64.encode(tag),
        ciphertext: B64.encode(ciphertext),
        updated_at: now_ms,
    };
    serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())
}

/// Mirrors `decryptSyncPayload`: validates the envelope header and returns the plaintext JSON.
pub fn decrypt_sync_payload(envelope_json: &str, passphrase: &str) -> Result<String, String> {
    let pass = clean_passphrase(passphrase)?;
    let env: EncryptedEnvelope = serde_json::from_str(envelope_json)
        .map_err(|_| "Unsupported or corrupted MuseDesk encrypted sync payload".to_string())?;
    if env.format != ENVELOPE_FORMAT || env.kdf != ENVELOPE_KDF || env.alg != ENVELOPE_ALG {
        return Err("Unsupported or corrupted MuseDesk encrypted sync payload".to_string());
    }

    let salt = B64.decode(&env.salt).map_err(|e| format!("bad salt: {e}"))?;
    let iv = B64.decode(&env.iv).map_err(|e| format!("bad iv: {e}"))?;
    let tag = B64.decode(&env.tag).map_err(|e| format!("bad tag: {e}"))?;
    let ciphertext = B64
        .decode(&env.ciphertext)
        .map_err(|e| format!("bad ciphertext: {e}"))?;
    if iv.len() != IV_LEN {
        return Err("Unsupported or corrupted MuseDesk encrypted sync payload".to_string());
    }

    let key = derive_key(pass, &salt)?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let nonce = Nonce::from_slice(&iv);

    let mut combined = Vec::with_capacity(ciphertext.len() + tag.len());
    combined.extend_from_slice(&ciphertext);
    combined.extend_from_slice(&tag);

    let plain = cipher
        .decrypt(nonce, combined.as_slice())
        .map_err(|_| "Unsupported or corrupted MuseDesk encrypted sync payload".to_string())?;
    String::from_utf8(plain).map_err(|e| format!("decrypted payload is not UTF-8: {e}"))
}
