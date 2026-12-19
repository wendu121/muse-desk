use serde::{Deserialize, Serialize};

pub const DEFAULT_COLOR: &str = "sage";

/// Portrait swatches ported from the Electron app (`AccentColorKey` in `src/types.ts`).
pub const ACCENT_COLORS: [&str; 8] = [
    "iris", "rose", "sage", "amber", "sky", "plum", "coral", "slate",
];

/// Chrome / Firefox UA strings used when the account asks for UA spoofing.
/// Kept identical to the Electron implementation's intent (Google login compatibility).
pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub const FIREFOX_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";

fn default_color() -> String {
    DEFAULT_COLOR.to_string()
}

fn default_zoom() -> f64 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum UserAgentMode {
    #[default]
    Auto,
    Chrome,
    Firefox,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub user_agent_mode: UserAgentMode,
    #[serde(default)]
    pub custom_user_agent: String,
    #[serde(default = "default_zoom")]
    pub zoom_factor: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub created_at: i64,
}

/// Input used to create a new account (all optional fields get defaults).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountDraft {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub user_agent_mode: Option<UserAgentMode>,
    #[serde(default)]
    pub custom_user_agent: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub zoom_factor: Option<f64>,
}

/// Partial update for an existing account.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub user_agent_mode: Option<UserAgentMode>,
    #[serde(default)]
    pub custom_user_agent: Option<String>,
    #[serde(default)]
    pub zoom_factor: Option<f64>,
    #[serde(default)]
    pub muted: Option<bool>,
}

/// Trims and prefixes `https://` when the scheme is missing.
pub fn normalize_url(input: &str) -> Result<String, String> {
    let t = input.trim();
    if t.is_empty() {
        return Err("url is empty".to_string());
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        return Ok(t.to_string());
    }
    if t.contains("://") {
        return Err("only http:// and https:// urls are supported".to_string());
    }
    Ok(format!("https://{t}"))
}

pub fn validate_account(a: &Account) -> Result<(), String> {
    if a.name.trim().is_empty() {
        return Err("name is empty".to_string());
    }
    if !(a.url.starts_with("http://") || a.url.starts_with("https://")) {
        return Err("url must start with http:// or https://".to_string());
    }
    if !(0.5..=3.0).contains(&a.zoom_factor) {
        return Err("zoomFactor out of range (0.5..=3.0)".to_string());
    }
    if !ACCENT_COLORS.contains(&a.color.as_str()) {
        return Err(format!("unknown color: {}", a.color));
    }
    Ok(())
}

/// Returns the UA override, or `None` when the webview default should be used.
pub fn resolve_user_agent(mode: UserAgentMode, custom: &str) -> Option<String> {
    match mode {
        UserAgentMode::Auto => None,
        UserAgentMode::Chrome => Some(CHROME_UA.to_string()),
        UserAgentMode::Firefox => Some(FIREFOX_UA.to_string()),
        UserAgentMode::Custom => {
            let c = custom.trim();
            if c.is_empty() {
                None
            } else {
                Some(c.to_string())
            }
        }
    }
}

/// Tauri's `proxy_url` only accepts `http://` or `socks5://`; empty means direct.
pub fn resolve_proxy(proxy: &str) -> Result<Option<String>, String> {
    let p = proxy.trim();
    if p.is_empty() {
        return Ok(None);
    }
    if !(p.starts_with("http://") || p.starts_with("socks5://")) {
        return Err("proxy must start with http:// or socks5://".to_string());
    }
    Ok(Some(p.to_string()))
}
