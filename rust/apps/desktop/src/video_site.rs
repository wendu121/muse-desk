//! P8.36: the video page of the site — every selector and DOM script in one place (the same
//! idea as muse2api's `upstream/`): a selector change touches this file only, and every error
//! message quotes `SITE_SCRIPT_VERSION` so a `siteChanged` failure names the script that ran.
//!
//! All scripts are **synchronous** and return a plain object: `eval_value` serializes the return
//! value with `JSON.stringify`, so a Promise would come back as `{}`. The one async job (the
//! download fetch) stashes its result on `window.__musedeskVideoDl` and the Rust side reads it
//! back with `DOWNLOAD_READ_SCRIPT` in a loop.

use musedesk_runtime::video::{VideoError, VideoStatus, VideoSubmit, VideoTask};
use serde_json::Value;
use tauri::WebviewWindow;

/// Bumped whenever a selector changes; quoted in every `siteChanged` message.
pub const SITE_SCRIPT_VERSION: u32 = 1;

/// The video page path on the account's host.
pub const VIDEO_PATH: &str = "/video";

/// How long `ensure_video_page` waits for the prompt box after navigating.
pub const VIDEO_PAGE_TIMEOUT_MS: u64 = 20_000;

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// True when the video page's prompt box is on screen.
pub const HAS_PROMPT_SCRIPT: &str =
    "(function(){ return !!(document.querySelector('textarea') || document.querySelector('[contenteditable=\"true\"]')); })()";

/// `location.href` as a plain string (the page check in `ensure_video_page`).
pub const HREF_SCRIPT: &str = "(function(){ return String(location.href || ''); })()";

/// Clicks generate on the video page: fills the prompt, picks the duration / aspect chip, clicks
/// the generate button. Returns `{ status: "processing", progress: 0 }` on success, or
/// `{ error: "busy" | "siteChanged" | "auth", message }` when the page is not in the expected
/// state. A task id is not required here — `poll` reads the live progress / result URL.
pub fn submit_script(s: &VideoSubmit) -> String {
    let prompt = js(&s.prompt);
    let dur = s.duration_sec;
    let aspect = js(&s.aspect);
    format!(
        r#"(function(){{
  var v = {ver};
  var promptEl = document.querySelector('textarea') || document.querySelector('[contenteditable="true"]');
  if (!promptEl) return {{ error: "siteChanged", message: "prompt box not found (script v" + v + ")" }};
  var text = {prompt};
  if (promptEl.tagName === "TEXTAREA") {{
    var setter = Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, "value").set;
    setter.call(promptEl, text);
  }} else {{
    promptEl.textContent = text;
  }}
  promptEl.dispatchEvent(new Event("input", {{ bubbles: true }}));
  var nodes = Array.prototype.slice.call(document.querySelectorAll("button, [role=button], [role=radio], label"));
  var byText = function (re) {{
    for (var i = 0; i < nodes.length; i++) {{
      var t = (nodes[i].textContent || "").replace(/\s+/g, " ").trim();
      if (re.test(t)) return nodes[i];
    }}
    return null;
  }};
  var durEl = byText(new RegExp("^(" + {dur} + "\\s*(s|秒))$"));
  if (durEl) durEl.click();
  var aspEl = byText(new RegExp("^" + {aspect}.replace(":", "\\s*:\\s*") + "$"));
  if (aspEl) aspEl.click();
  var go = byText(/(生成|Generate|Create)/);
  if (!go) return {{ error: "siteChanged", message: "generate button not found (script v" + v + ")" }};
  if (go.disabled || go.getAttribute("aria-disabled") === "true") {{
    return {{ error: "busy", message: "generate button is disabled" }};
  }}
  go.click();
  return {{ status: "processing", progress: 0 }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        prompt = prompt,
        dur = dur,
        aspect = aspect,
    )
}

/// Reads the live task state off the video page: a `<video src>` that carries the task id means
/// completed (its `src` is the download URL); an alert with a failure word means failed; a
/// progress bar / `NN%` text means processing.
pub fn poll_script(remote_id: &str) -> String {
    let rid = js(remote_id);
    format!(
        r#"(function(){{
  var v = {ver};
  var rid = {rid};
  var body = document.body ? (document.body.innerText || "") : "";
  if (/(登录|Sign in|Log in)/i.test(body) && !document.querySelector("video")) {{
    return {{ error: "auth", message: "the account is not logged in (script v" + v + ")" }};
  }}
  var vids = Array.prototype.slice.call(document.querySelectorAll("video"));
  var vEl = null;
  for (var i = 0; i < vids.length; i++) {{
    var src = vids[i].src || vids[i].currentSrc || "";
    if (src && (!rid || src.indexOf(rid) >= 0)) {{ vEl = vids[i]; break; }}
  }}
  if (!vEl) {{
    for (var j = 0; j < vids.length; j++) {{
      var s2 = vids[j].src || vids[j].currentSrc || "";
      if (/^(https?:|blob:)/.test(s2)) {{ vEl = vids[j]; break; }}
    }}
  }}
  var pct = null;
  var bar = document.querySelector('[role="progressbar"]');
  if (bar && bar.getAttribute("aria-valuenow")) pct = Number(bar.getAttribute("aria-valuenow"));
  if (pct === null) {{
    var m = /(\d{{1,3}})\s*%/.exec(body);
    if (m) pct = Number(m[1]);
  }}
  if (vEl) {{
    var src = vEl.src || vEl.currentSrc || "";
    if (/^(https?:|blob:)/.test(src)) {{
      return {{ status: "completed", progress: 100, url: src }};
    }}
  }}
  var alerts = Array.prototype.slice.call(document.querySelectorAll('[role=alert], .error, .toast-error'));
  for (var k = 0; k < alerts.length; k++) {{
    var t = (alerts[k].textContent || "").replace(/\s+/g, " ").trim();
    if (t && /(失败|failed|error)/i.test(t)) {{
      return {{ status: "failed", progress: pct === null ? 0 : pct, error: t.slice(0, 200) }};
    }}
  }}
  return {{ status: "processing", progress: pct === null ? 0 : pct }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        rid = rid,
    )
}

/// Clicks the stop / cancel control of the running task, if the page shows one.
pub fn cancel_script(remote_id: &str) -> String {
    let rid = js(remote_id);
    format!(
        r#"(function(){{
  var nodes = Array.prototype.slice.call(document.querySelectorAll("button, [role=button]"));
  for (var i = 0; i < nodes.length; i++) {{
    var t = (nodes[i].textContent || "").replace(/\s+/g, " ").trim();
    if (/(停止|取消|Cancel|Stop)/.test(t)) {{ nodes[i].click(); return {{ status: "cancelled", remoteId: {rid} }}; }}
  }}
  return {{ status: "cancelled", remoteId: {rid} }};
}})()"#,
        rid = rid,
    )
}

/// Starts the in-page fetch (credentials included) and stores the base64 on
/// `window.__musedeskVideoDl`: `{ done: false }` -> `{ done: true, base64, bytes }` or
/// `{ done: true, error }`.
pub fn download_start_script(url: &str) -> String {
    let u = js(url);
    format!(
        r#"(function(){{
  window.__musedeskVideoDl = {{ done: false }};
  fetch({u}, {{ credentials: "include" }})
    .then(function (r) {{
      if (!r.ok) throw new Error("HTTP " + r.status);
      return r.arrayBuffer();
    }})
    .then(function (buf) {{
      var bytes = new Uint8Array(buf);
      var s = "";
      var CH = 0x8000;
      for (var i = 0; i < bytes.length; i += CH) {{
        s += String.fromCharCode.apply(null, bytes.subarray(i, i + CH));
      }}
      window.__musedeskVideoDl = {{ done: true, base64: btoa(s), bytes: bytes.length }};
    }})
    .catch(function (e) {{
      window.__musedeskVideoDl = {{ done: true, error: String(e) }};
    }});
  return {{ started: true }};
}})()"#,
        u = u,
    )
}

/// Reads `window.__musedeskVideoDl` back (sync).
pub const DOWNLOAD_READ_SCRIPT: &str = "(function(){ var d = window.__musedeskVideoDl; if (!d) return { done: false }; if (!d.done) return { done: false }; return d; })()";

/// Turns a script's return value into a `VideoTask` snapshot, mapping `{ error }` onto the
/// `VideoError` class the executor knows how to retry.
pub fn task_from(v: &Value, task_id: &str) -> Result<VideoTask, VideoError> {
    // an error reply carries no `status`; a failed *task snapshot* carries both `status` and
    // `error`, and its error text belongs on the row, not on the driver error class
    if v.get("status").and_then(Value::as_str).is_none() {
        if let Some(kind) = v.get("error").and_then(Value::as_str) {
            let msg = v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("video page error")
                .to_string();
            return Err(match kind {
                "siteChanged" => VideoError::SiteChanged(msg),
                "busy" => VideoError::Busy(msg),
                "timeout" => VideoError::Timeout(msg),
                "auth" => VideoError::Auth(msg),
                "io" => VideoError::Io(msg),
                _ => VideoError::Config(msg),
            });
        }
    }
    let status = match v.get("status").and_then(Value::as_str).unwrap_or("processing") {
        "queued" => VideoStatus::Queued,
        "submitting" => VideoStatus::Submitting,
        "downloading" => VideoStatus::Downloading,
        "completed" => VideoStatus::Completed,
        "failed" => VideoStatus::Failed,
        "cancelled" => VideoStatus::Cancelled,
        "interrupted" => VideoStatus::Interrupted,
        _ => VideoStatus::Processing,
    };
    let progress = v
        .get("progress")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(100) as u8;
    let mut t = VideoTask::snapshot(task_id, status, progress);
    t.remote_id = v.get("remoteId").and_then(Value::as_str).map(str::to_string);
    t.url = v.get("url").and_then(Value::as_str).map(str::to_string);
    if status == VideoStatus::Failed {
        t.error = v
            .get("error")
            .and_then(Value::as_str)
            .or_else(|| v.get("message").and_then(Value::as_str))
            .map(str::to_string);
    }
    Ok(t)
}

/// `https://host/video` derived from the account URL (string ops only — no url crate here).
pub fn video_url_of(base: &str) -> Option<String> {
    let trimmed = base.trim();
    let scheme_end = trimmed.find("://")?;
    let after = &trimmed[scheme_end + 3..];
    let host_end = after.find('/').unwrap_or(after.len());
    let host = &after[..host_end];
    if host.is_empty() {
        return None;
    }
    Some(format!("{}://{}{}", &trimmed[..scheme_end], host, VIDEO_PATH))
}

/// Navigates the account webview to the video page when it is not there yet, then waits for the
/// prompt box (up to `VIDEO_PAGE_TIMEOUT_MS`).
pub async fn ensure_video_page(win: &WebviewWindow, base_url: &str) -> Result<(), VideoError> {
    let href = crate::theater_cmds::eval_value(win, HREF_SCRIPT, 3_000)
        .await
        .map_err(VideoError::Io)?;
    let href = href.as_str().unwrap_or("").to_string();
    if !href.contains(VIDEO_PATH) {
        let target = video_url_of(base_url)
            .ok_or_else(|| VideoError::Config(format!("bad account url: {base_url}")))?;
        let parsed: tauri::Url = target
            .parse()
            .map_err(|e| VideoError::Config(format!("bad video url {target}: {e}")))?;
        win.navigate(parsed).map_err(|e| VideoError::Io(e.to_string()))?;
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    }
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(VIDEO_PAGE_TIMEOUT_MS);
    loop {
        if let Ok(Value::Bool(true)) =
            crate::theater_cmds::eval_value(win, HAS_PROMPT_SCRIPT, 2_000).await
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(VideoError::Timeout(format!(
                "video page did not load within {VIDEO_PAGE_TIMEOUT_MS} ms (script v{SITE_SCRIPT_VERSION})"
            )));
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use musedesk_runtime::video::VideoSubmit;

    fn submit() -> VideoSubmit {
        VideoSubmit {
            prompt: "画一只猫".into(),
            first_frame: None,
            ref_images: vec![],
            duration_sec: 8,
            aspect: "9:16".into(),
            model: String::new(),
            account_id: "acc-1".into(),
            bot_id: "bot-1".into(),
            project_id: "proj-1".into(),
            node_id: "video".into(),
            attempt: 1,
        }
    }

    #[test]
    fn submit_script_quotes_the_prompt_and_the_chosen_chip() {
        let s = submit_script(&submit());
        assert!(s.contains("画一只猫"), "{s}");
        assert!(s.contains("8 + "), "duration chip: {s}");
        assert!(s.contains("(s|秒)"), "duration chip regex: {s}");
        assert!(s.contains("9:16"), "aspect chip: {s}");
        assert!(s.contains("siteChanged"), "missing selector must be reported: {s}");
        assert!(s.contains(&format!("var v = {SITE_SCRIPT_VERSION};")), "{s}");
    }

    #[test]
    fn poll_script_returns_a_plain_object_and_quotes_the_remote_id() {
        let s = poll_script("abc123");
        assert!(s.contains("var rid = \"abc123\";"), "{s}");
        assert!(s.contains("status: \"completed\""), "{s}");
        assert!(s.contains("aria-valuenow"), "{s}");
        assert!(!s.contains("async"), "scripts must be synchronous: {s}");
        assert!(!s.contains("await"), "scripts must be synchronous: {s}");
    }

    #[test]
    fn download_script_stashes_the_bytes_on_window() {
        let s = download_start_script("https://cdn.example/v.mp4");
        assert!(s.contains("https://cdn.example/v.mp4"), "{s}");
        assert!(s.contains("__musedeskVideoDl"), "{s}");
        assert!(s.contains("btoa"), "{s}");
        assert!(s.contains("credentials: \"include\""), "{s}");
        assert!(DOWNLOAD_READ_SCRIPT.contains("__musedeskVideoDl"));
    }

    #[test]
    fn task_from_maps_each_error_class() {
        let e = task_from(&serde_json::json!({ "error": "busy", "message": "503" }), "t").unwrap_err();
        assert!(matches!(e, VideoError::Busy(_)), "{e}");
        assert!(e.retryable());
        let e = task_from(&serde_json::json!({ "error": "siteChanged", "message": "x" }), "t").unwrap_err();
        assert!(matches!(e, VideoError::SiteChanged(_)), "{e}");
        assert!(!e.retryable());
        let e = task_from(&serde_json::json!({ "error": "auth", "message": "x" }), "t").unwrap_err();
        assert!(matches!(e, VideoError::Auth(_)), "{e}");
        assert!(!e.retryable());
        let e = task_from(&serde_json::json!({ "error": "io", "message": "reset" }), "t").unwrap_err();
        assert!(matches!(e, VideoError::Io(_)), "{e}");
        assert!(e.retryable());
    }

    #[test]
    fn task_from_reads_the_live_snapshot() {
        let t = task_from(
            &serde_json::json!({ "status": "completed", "progress": 100, "url": "https://cdn.example/v.mp4" }),
            "vt-1",
        )
        .unwrap();
        assert_eq!(t.status, VideoStatus::Completed);
        assert_eq!(t.progress, 100);
        assert_eq!(t.url.as_deref(), Some("https://cdn.example/v.mp4"));
        let t = task_from(&serde_json::json!({ "status": "processing", "progress": 140 }), "vt-2").unwrap();
        assert_eq!(t.status, VideoStatus::Processing);
        assert_eq!(t.progress, 100, "progress is clamped to 100");
        let t = task_from(
            &serde_json::json!({ "status": "failed", "progress": 30, "error": "NSFW" }),
            "vt-3",
        )
        .unwrap();
        assert_eq!(t.status, VideoStatus::Failed);
        assert_eq!(t.error.as_deref(), Some("NSFW"));
    }

    #[test]
    fn video_url_of_keeps_scheme_and_host_only() {
        assert_eq!(
            video_url_of("https://muse.ai/chat/abc?x=1"),
            Some("https://muse.ai/video".to_string())
        );
        assert_eq!(video_url_of("http://127.0.0.1:7777"), Some("http://127.0.0.1:7777/video".to_string()));
        assert_eq!(video_url_of("not a url"), None);
    }
}
