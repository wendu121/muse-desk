//! P8.36: the video page of the site — every selector and DOM script in one place (the same
//! idea as muse2api's `upstream/`): a selector change touches this file only, and every error
//! message quotes `SITE_SCRIPT_VERSION` so a `siteChanged` failure names the script that ran.
//!
//! All scripts are **synchronous** and return a plain object: `eval_value` serializes the return
//! value with `JSON.stringify`, so a Promise would come back as `{}`. The one async job (the
//! download fetch) stashes its result on `window.__musedeskVideoDl` and the Rust side reads it
//! back with `DOWNLOAD_READ_SCRIPT` in a loop.
//!
//! **script v2 (M4, real site):** muse.ai has no `/video` page — video generation is a chat
//! turn. `https://muse.ai/video` is the chat shell and the library's 创建视频 button just opens
//! `https://muse.ai/` with the composer pre-filled with `I want to create a video of`. The real
//! flow, observed on muse-A (2026-12-21):
//!
//! 1. `submit`: type `I want to create a video of <prompt>` into
//!    `textarea[data-hatch-composer-prehydration-input]` (native value setter + `input` event),
//!    remember which `[data-hatch-thread-media][data-hatch-video-wrapper="true"]` bubbles already
//!    exist on `window.__musedeskVideoBase`, then click `[data-hatch-composer-action="send"] button`.
//! 2. `poll`: while the reply streams `[data-hatch-composer-action="stop"]` is mounted. When the
//!    video lands, a new bubble appears whose `aria-label` is `打开动画视频<file>.mp4` (the file
//!    name carries the site's uuid — that is the `remoteId`). The bubble only holds a poster
//!    `<img>`; clicking it opens `[data-hatch-media-lightbox]` with the real `<video>` whose
//!    `src` is a `blob:` URL (1280x720, 10 s for the observed run).
//! 3. `download`: `fetch(blobUrl, { credentials: "include" })` in the page, base64 back to Rust.
//!
//! The chat flow cannot pick a duration / aspect chip: the site decides (10 s, 16:9). The
//! `durationSec` / `aspect` in the task row are the *requested* values and are kept as metadata.

use musedesk_runtime::video::{VideoError, VideoStatus, VideoSubmit, VideoTask};
use serde_json::Value;
use tauri::WebviewWindow;

/// Bumped whenever a selector changes; quoted in every `siteChanged` message.
/// v2 = chat flow (muse.ai has no `/video` page; see the module docs); v3 = rev58: the composer
/// probe only accepts the composer textarea and `cancel` reports `not_running` when no stop
/// button is mounted.
pub const SITE_SCRIPT_VERSION: u32 = 3;

/// The chat root on the account's host — the video generation composer lives there.
pub const CHAT_PATH: &str = "/";

/// How long `ensure_video_page` waits for the composer after navigating.
pub const VIDEO_PAGE_TIMEOUT_MS: u64 = 20_000;

/// What the library's 创建视频 button pre-fills; the prompt is appended to it.
pub const VIDEO_PROMPT_PREFIX: &str = "I want to create a video of ";

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// True when the chat composer is on screen (the video prompt box of script v2). rev58: only
/// the composer textarea — an arbitrary `textarea` on some other route is not a composer.
pub const HAS_PROMPT_SCRIPT: &str = "(function(){ return !!document.querySelector('textarea[data-hatch-composer-prehydration-input]'); })()";

/// Types the prompt into the chat composer and clicks send. Returns `{ status: "processing",
/// progress: 0 }` on success, or `{ error: "busy" | "siteChanged" | "auth", message }`.
///
/// The submit also stores the baseline the poll needs: the `aria-label` of every video bubble
/// already in the thread (`window.__musedeskVideoBase`) and the last assistant body
/// (`window.__musedeskVideoLastBody`) so a failure line that was already on screen cannot be
/// read as this task's failure.
pub fn submit_script(s: &VideoSubmit) -> String {
    let text = format!("{VIDEO_PROMPT_PREFIX}{}", s.prompt.trim());
    format!(
        r#"(function(){{
  var v = {ver};
  var promptEl = document.querySelector('textarea[data-hatch-composer-prehydration-input]');
  if (!promptEl) return {{ error: "siteChanged", message: "composer not found (script v" + v + ")" }};
  if (document.querySelector('[data-hatch-composer-action="stop"]')) {{
    return {{ error: "busy", message: "the site is still generating the previous reply" }};
  }}
  var text = {text};
  var setter = Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, "value").set;
  setter.call(promptEl, text);
  promptEl.dispatchEvent(new Event("input", {{ bubbles: true }}));
  var btn = document.querySelector('[data-hatch-composer-action="send"] button') || document.querySelector('button[aria-label="发送"]');
  if (!btn) return {{ error: "siteChanged", message: "send button not found (script v" + v + ")" }};
  if (btn.disabled || btn.getAttribute("aria-disabled") === "true") {{
    return {{ error: "busy", message: "send button is disabled" }};
  }}
  var bubbles = document.querySelectorAll('[data-hatch-thread-media][data-hatch-video-wrapper="true"]');
  var base = [];
  for (var i = 0; i < bubbles.length; i++) base.push(bubbles[i].getAttribute("aria-label") || "");
  window.__musedeskVideoBase = base;
  var bodies = document.querySelectorAll("[data-hatch-assistant-message-body]");
  window.__musedeskVideoLastBody = bodies.length ? (bodies[bodies.length - 1].innerText || "") : "";
  btn.click();
  return {{ status: "processing", progress: 0 }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        text = js(&text),
    )
}

/// Reads the live task state off the chat page.
///
/// `remote_id` is the site uuid parsed out of the bubble's `aria-label`; `None` on the first
/// polls (the bubble is not there yet). With no id the poll picks the first video bubble that
/// is **not** in `window.__musedeskVideoBase`; when the baseline is gone (the page reloaded) it
/// re-arms the baseline and reports `processing` instead of mistaking an old video for this one.
///
/// The bubble only carries a poster: the poll clicks it once to mount the lightbox player and
/// reads the `<video src>` (a `blob:` URL) on the next poll — `completed` comes with `url`,
/// `remoteId` and the player's `width` / `height`.
pub fn poll_script(remote_id: Option<&str>) -> String {
    let rid = match remote_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => js(id),
        None => "null".to_string(),
    };
    format!(
        r#"(function(){{
  var v = {ver};
  var rid = {rid};
  var body = document.body ? (document.body.innerText || "") : "";
  if (/(登录|Sign in|Log in)/i.test(body) && !document.querySelector("textarea")) {{
    return {{ error: "auth", message: "the account is not logged in (script v" + v + ")" }};
  }}
  var bubbles = document.querySelectorAll('[data-hatch-thread-media][data-hatch-video-wrapper="true"]');
  var base = window.__musedeskVideoBase;
  if (!rid && !base) {{
    var armed = [];
    for (var a = 0; a < bubbles.length; a++) armed.push(bubbles[a].getAttribute("aria-label") || "");
    window.__musedeskVideoBase = armed;
    return {{ status: "processing", progress: 10 }};
  }}
  var pick = null, aria = "";
  for (var i = 0; i < bubbles.length; i++) {{
    var al = bubbles[i].getAttribute("aria-label") || "";
    if (rid) {{ if (al.indexOf(rid) >= 0) {{ pick = bubbles[i]; aria = al; break; }} }}
    else if (base.indexOf(al) < 0) {{ pick = bubbles[i]; aria = al; break; }}
  }}
  if (!pick) {{
    var stop = document.querySelector('[data-hatch-composer-action="stop"]');
    if (stop) return {{ status: "processing", progress: 20 }};
    var bodies = document.querySelectorAll("[data-hatch-assistant-message-body]");
    var last = bodies.length ? (bodies[bodies.length - 1].innerText || "") : "";
    var seen = window.__musedeskVideoLastBody || "";
    if (seen && last && last !== seen && (/(can't|cannot|unable to|failed to|not able to)\s+(create|generate|make)/i.test(last) || /(无法生成|不能生成|生成失败)/.test(last))) {{
      return {{ status: "failed", progress: 0, error: last.replace(/\s+/g, " ").trim().slice(0, 200) }};
    }}
    return {{ status: "processing", progress: 40 }};
  }}
  var m = /([0-9a-f]{{8}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{12}})/.exec(aria);
  var id = rid || (m ? m[1] : aria);
  var lb = document.querySelector("[data-hatch-media-lightbox]");
  var lv = lb ? lb.querySelector("video") : null;
  var title = lb ? ((lb.querySelector("h2") ? lb.querySelector("h2").textContent : "") + " " + (lb.getAttribute("aria-label") || "")) : "";
  var mine = !!lb && (!id || title.indexOf(id) >= 0);
  if (mine && lv) {{
    var src = lv.src || lv.currentSrc || "";
    if (/^(https?:|blob:)/.test(src)) {{
      if (lv.videoWidth > 0 && lv.videoHeight > 0) {{
        return {{ status: "completed", progress: 100, url: src, remoteId: id, width: lv.videoWidth, height: lv.videoHeight }};
      }}
      return {{ status: "processing", progress: 80, remoteId: id }};
    }}
  }}
  if (mine) return {{ status: "processing", progress: 65, remoteId: id }};
  if (lb) {{
    var xb = lb.querySelector('button[aria-label="关闭"], button[aria-label="Close"]');
    if (xb) xb.click();
    else document.dispatchEvent(new KeyboardEvent("keydown", {{ key: "Escape", bubbles: true }}));
    return {{ status: "processing", progress: 55, remoteId: id }};
  }}
  pick.click();
  return {{ status: "processing", progress: 60, remoteId: id }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        rid = rid,
    )
}

/// Stops the running reply: the composer swaps send for stop while the site is generating.
/// rev58: when no stop button is mounted the reply is `{ status: "not_running" }` — `cancelled`
/// is only reported after a stop button was actually clicked.
pub fn cancel_script(remote_id: Option<&str>) -> String {
    let rid = match remote_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => js(id),
        None => "null".to_string(),
    };
    format!(
        r#"(function(){{
  var lb = document.querySelector("[data-hatch-media-lightbox]");
  if (lb) {{
    var xb = lb.querySelector('button[aria-label="关闭"], button[aria-label="Close"]');
    if (xb) xb.click();
    else document.dispatchEvent(new KeyboardEvent("keydown", {{ key: "Escape", bubbles: true }}));
  }}
  var b = document.querySelector('[data-hatch-composer-action="stop"] button') || document.querySelector('[data-testid="hatch-composer-stop-button"]');
  if (b) {{ b.click(); return {{ status: "cancelled", remoteId: {rid} }}; }}
  return {{ status: "not_running", remoteId: {rid} }};
}})()"#,
        rid = rid,
    )
}

/// Starts the in-page fetch (credentials included) and stores the base64 on
/// `window.__musedeskVideoDl`: `{ done: false }` -> `{ done: true, base64, bytes }` or
/// `{ done: true, error }`. The url is a `blob:` URL on script v2; `fetch` reads it in-page.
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

/// Closes the lightbox the poll opened, so the account window is left on the chat (not on a
/// modal player) once the bytes are in hand.
pub const CLOSE_LIGHTBOX_SCRIPT: &str = "(function(){ var lb = document.querySelector('[data-hatch-media-lightbox]'); if (!lb) return { closed: false }; var b = lb.querySelector('button[aria-label=\"关闭\"], button[aria-label=\"Close\"]'); if (b) { b.click(); return { closed: true, via: 'button' }; } document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); return { closed: true, via: 'escape' }; })()";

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
    // script v2: the lightbox player reports the real pixel size of the clip
    t.width = v.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    t.height = v.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
    if status == VideoStatus::Failed {
        t.error = v
            .get("error")
            .and_then(Value::as_str)
            .or_else(|| v.get("message").and_then(Value::as_str))
            .map(str::to_string);
    }
    Ok(t)
}

/// `https://host/` derived from the account URL (string ops only — no url crate here). On
/// script v2 the composer is the chat root, not a `/video` page.
pub fn chat_url_of(base: &str) -> Option<String> {
    let trimmed = base.trim();
    let scheme_end = trimmed.find("://")?;
    let after = &trimmed[scheme_end + 3..];
    let host_end = after.find('/').unwrap_or(after.len());
    let host = &after[..host_end];
    if host.is_empty() {
        return None;
    }
    Some(format!("{}://{}{}", &trimmed[..scheme_end], host, CHAT_PATH))
}

async fn has_composer(win: &WebviewWindow) -> bool {
    matches!(
        crate::theater_cmds::eval_value(win, HAS_PROMPT_SCRIPT, 2_000).await,
        Ok(Value::Bool(true))
    )
}

/// Makes sure the account webview shows the chat composer: when it is already there the call
/// returns at once (so the poll baseline and an in-flight generation survive), otherwise it
/// navigates to the chat root and waits for the composer (up to `VIDEO_PAGE_TIMEOUT_MS`).
pub async fn ensure_video_page(win: &WebviewWindow, base_url: &str) -> Result<(), VideoError> {
    if has_composer(win).await {
        return Ok(());
    }
    let target = chat_url_of(base_url)
        .ok_or_else(|| VideoError::Config(format!("bad account url: {base_url}")))?;
    let parsed: tauri::Url = target
        .parse()
        .map_err(|e| VideoError::Config(format!("bad chat url {target}: {e}")))?;
    win.navigate(parsed).map_err(|e| VideoError::Io(e.to_string()))?;
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(VIDEO_PAGE_TIMEOUT_MS);
    loop {
        if has_composer(win).await {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(VideoError::Timeout(format!(
                "the chat composer did not load within {VIDEO_PAGE_TIMEOUT_MS} ms (script v{SITE_SCRIPT_VERSION})"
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
    fn submit_script_uses_the_chat_composer_and_the_site_prefix() {
        let s = submit_script(&submit());
        assert!(s.contains("I want to create a video of 画一只猫"), "{s}");
        assert!(
            s.contains("textarea[data-hatch-composer-prehydration-input]"),
            "composer selector: {s}"
        );
        assert!(
            s.contains("[data-hatch-composer-action=\"send\"] button"),
            "send button selector: {s}"
        );
        assert!(s.contains("__musedeskVideoBase"), "poll baseline: {s}");
        assert!(s.contains("__musedeskVideoLastBody"), "failure baseline: {s}");
        assert!(s.contains("siteChanged"), "missing selector must be reported: {s}");
        assert!(s.contains("send button not found"), "{s}");
        assert!(s.contains(&format!("var v = {SITE_SCRIPT_VERSION};")), "{s}");
        assert!(!s.contains("querySelectorAll(\"button, [role=button], [role=radio], label\")"), "v1 chip scan is gone: {s}");
        // rev56: submit must not fall back to an arbitrary textarea — only the chat composer
        assert!(
            !s.contains("|| document.querySelector('textarea')"),
            "no arbitrary textarea fallback in submit: {s}"
        );
        assert!(
            s.contains("[data-hatch-composer-action=\"stop\"]"),
            "busy guard checks the stop button: {s}"
        );
    }

    #[test]
    fn poll_script_reads_the_bubble_then_the_lightbox_player() {
        let s = poll_script(None);
        assert!(s.contains("var rid = null;"), "{s}");
        assert!(s.contains("[data-hatch-thread-media][data-hatch-video-wrapper=\"true\"]"), "{s}");
        assert!(s.contains("[data-hatch-media-lightbox]"), "{s}");
        assert!(s.contains("status: \"completed\""), "{s}");
        assert!(s.contains("remoteId: id"), "{s}");
        assert!(s.contains("width: lv.videoWidth"), "{s}");
        assert!(s.contains("__musedeskVideoBase"), "{s}");
        assert!(!s.contains("async"), "scripts must be synchronous: {s}");
        assert!(!s.contains("await"), "scripts must be synchronous: {s}");
        // rev56: completed only once the player has real pixels; a stale lightbox is closed
        assert!(
            s.contains("lv.videoWidth > 0 && lv.videoHeight > 0"),
            "completed waits for the player size: {s}"
        );
        assert!(s.contains("progress: 80"), "video mounted but 0x0 stays processing: {s}");
        assert!(s.contains("progress: 65"), "own lightbox without <video> stays processing: {s}");
        assert!(s.contains("progress: 55"), "foreign lightbox is closed and retried: {s}");
        assert!(s.contains("var mine = !!lb"), "the lightbox must belong to this task: {s}");
        assert!(
            s.contains("button[aria-label=\"关闭\"], button[aria-label=\"Close\"]"),
            "foreign lightbox is dismissed via its close button: {s}"
        );
        assert!(
            s.contains("if (seen && last && last !== seen"),
            "a failure line needs a known previous body: {s}"
        );
        let s = poll_script(Some("833ada67-4013-4ea2-b038-7e2dd1b2d274"));
        assert!(s.contains("var rid = \"833ada67-4013-4ea2-b038-7e2dd1b2d274\";"), "{s}");
    }

    #[test]
    fn cancel_script_clicks_the_composer_stop_button() {
        let s = cancel_script(Some("rid-1"));
        assert!(s.contains("[data-hatch-composer-action=\"stop\"] button"), "{s}");
        assert!(s.contains("hatch-composer-stop-button"), "{s}");
        assert!(s.contains("remoteId: \"rid-1\""), "{s}");
        assert!(s.contains("data-hatch-media-lightbox"), "cancel closes a stale lightbox first: {s}");
        assert!(
            s.contains("if (b) { b.click(); return { status: \"cancelled\", remoteId: \"rid-1\" }; }"),
            "cancelled only after the stop button was clicked: {s}"
        );
        assert!(
            s.contains("return { status: \"not_running\", remoteId: \"rid-1\" };"),
            "no stop button is not a cancel (rev58): {s}"
        );
        let s = cancel_script(None);
        assert!(s.contains("remoteId: null"), "{s}");
    }

    #[test]
    fn rev58_probe_and_cancel_report_the_truth() {
        // rev58 (rev56 NOTE): the composer probe only accepts the chat composer textarea —
        // an arbitrary textarea on another route is not a composer
        assert!(
            HAS_PROMPT_SCRIPT.contains("document.querySelector('textarea[data-hatch-composer-prehydration-input]')"),
            "{HAS_PROMPT_SCRIPT}"
        );
        assert!(
            !HAS_PROMPT_SCRIPT.contains("|| document.querySelector('textarea')"),
            "no arbitrary textarea fallback: {HAS_PROMPT_SCRIPT}"
        );
        // rev58 (rev56 NOTE): cancel reports `cancelled` only on the `if (b)` branch
        let c = cancel_script(Some("rid-1"));
        assert_eq!(
            c.matches("status: \"cancelled\"").count(),
            1,
            "cancelled must only be inside the if (b) branch: {c}"
        );
        assert!(c.contains("return { status: \"not_running\""), "{c}");
        // the probe change bumped the script version quoted in every siteChanged message
        assert_eq!(SITE_SCRIPT_VERSION, 3);
        let s = submit_script(&submit());
        assert!(s.contains("var v = 3;"), "{s}");
        let p = poll_script(None);
        assert!(p.contains("var v = 3;"), "{p}");
    }

    #[test]
    fn download_script_stashes_the_bytes_on_window() {
        let s = download_start_script("https://cdn.example/v.mp4");
        assert!(s.contains("https://cdn.example/v.mp4"), "{s}");
        assert!(s.contains("__musedeskVideoDl"), "{s}");
        assert!(s.contains("btoa"), "{s}");
        assert!(s.contains("credentials: \"include\""), "{s}");
        assert!(DOWNLOAD_READ_SCRIPT.contains("__musedeskVideoDl"));
        assert!(CLOSE_LIGHTBOX_SCRIPT.contains("data-hatch-media-lightbox"));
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
            &serde_json::json!({ "status": "completed", "progress": 100, "url": "blob:https://muse.ai/x", "remoteId": "rid-9", "width": 1280, "height": 720 }),
            "vt-1",
        )
        .unwrap();
        assert_eq!(t.status, VideoStatus::Completed);
        assert_eq!(t.progress, 100);
        assert_eq!(t.url.as_deref(), Some("blob:https://muse.ai/x"));
        assert_eq!(t.remote_id.as_deref(), Some("rid-9"));
        assert_eq!((t.width, t.height), (1280, 720), "v2 carries the player's pixel size");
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
    fn rev56_guards_stale_lightbox_zero_size_and_old_failure_line() {
        // a lightbox that is not ours must be dismissed instead of blocking the poll
        let p = poll_script(Some("rid-7"));
        assert!(p.contains("var mine = !!lb && (!id || title.indexOf(id) >= 0);"), "{p}");
        assert!(p.contains("if (mine) return { status: \"processing\", progress: 65, remoteId: id };"), "{p}");
        assert!(p.contains("return { status: \"processing\", progress: 55, remoteId: id };"), "{p}");
        // 0x0 player (video not decoded yet) is not a completed task
        assert!(p.contains("if (lv.videoWidth > 0 && lv.videoHeight > 0)"), "{p}");
        assert!(p.contains("return { status: \"processing\", progress: 80, remoteId: id };"), "{p}");
        // a reloaded page has no baseline body: an old failure line cannot fail this task
        assert!(p.contains("if (seen && last && last !== seen"), "{p}");
        // cancel also clears a stale lightbox before pressing stop
        let c = cancel_script(None);
        assert!(c.contains("[data-hatch-media-lightbox]"), "{c}");
        assert!(c.contains("hatch-composer-stop-button"), "{c}");
    }

    #[test]
    fn chat_url_of_keeps_scheme_and_host_only() {
        assert_eq!(
            chat_url_of("https://muse.ai/chat/abc?x=1"),
            Some("https://muse.ai/".to_string())
        );
        assert_eq!(chat_url_of("http://127.0.0.1:7777"), Some("http://127.0.0.1:7777/".to_string()));
        assert_eq!(chat_url_of("not a url"), None);
    }
}
