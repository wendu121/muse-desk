use crate::account::{resolve_proxy, resolve_user_agent, Account};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Everything the Tauri shell needs to build one account's isolated webview.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewSpec {
    /// Child webview label (`Window::add_child`), e.g. `acct-acct-1a2b-0`.
    pub label: String,
    /// Isolated WebView2 user-data directory (Electron `persist:` partition equivalent).
    pub data_dir: PathBuf,
    pub url: String,
    pub user_agent: Option<String>,
    pub proxy_url: Option<String>,
}

pub fn account_label(id: &str) -> String {
    format!("acct-{id}")
}

pub fn account_data_dir(app_data_dir: &Path, id: &str) -> PathBuf {
    app_data_dir.join("accounts").join(id)
}

pub fn view_spec(account: &Account, app_data_dir: &Path) -> Result<ViewSpec, String> {
    Ok(ViewSpec {
        label: account_label(&account.id),
        data_dir: account_data_dir(app_data_dir, &account.id),
        url: account.url.clone(),
        user_agent: resolve_user_agent(account.user_agent_mode, &account.custom_user_agent),
        proxy_url: resolve_proxy(&account.proxy_url)?,
    })
}

/// Logical rect in CSS pixels, relative to the main window's client origin — the `#stage` rect
/// reported by the frontend, which the shell hands straight to the child webview
/// (`Webview::set_bounds`). No screen-space conversion happens any more.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Converts a stage rect (logical px, relative to the main window's **client** origin)
/// into the screen-space logical rect of that same client area.
///
/// **Legacy (rev67w12):** the account page is a child webview of the main window now, so the
/// shell no longer calls this — it only survives as the reference implementation behind
/// `runtime_flow.rs`'s rect tests. Kept because the arithmetic is still the documented answer to
/// "where is the stage on screen", which any future separate window would need again.
///
/// Pass the main window's *client* origin in physical px (`inner_position()` — not
/// `outer_position()`: a maximized frameless window has DWM invisible borders (8/8) that a normal
/// owned window (8/1) does not, so outer-origin arithmetic lifts the account webview ~7 px).
/// Dividing by `scale_factor` yields logical screen coords; the shell then compensates the target
/// window's own `inner_position - outer_position` offset when calling `set_position`.
pub fn stage_screen_rect(
    main_client_physical: (i32, i32),
    scale_factor: f64,
    stage: LogicalRect,
) -> LogicalRect {
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let ox = main_client_physical.0 as f64 / scale;
    let oy = main_client_physical.1 as f64 / scale;
    LogicalRect {
        x: (ox + stage.x).round(),
        y: (oy + stage.y).round(),
        width: stage.width.max(0.0).round(),
        height: stage.height.max(0.0).round(),
    }
}
