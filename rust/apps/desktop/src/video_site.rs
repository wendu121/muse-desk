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
//!
//! **script v4 (P8.41, real site):** `firstFrame` / `refImages` are uploaded as composer
//! attachments. The composer has a hidden multi-file `<input type="file" multiple class="sr-only">`
//! next to the textarea and a `button[aria-label="附加文件"]`; there is no separate first-frame
//! slot, so `firstFrame` is attached first, then `refImages` in order. Attaching works without
//! the native file dialog: build `File`s in a `DataTransfer`, assign `input.files`, fire a
//! `change` event — the composer then renders one `img[alt="<file name>"]` (blob: src) per
//! image plus a `button[aria-label="移除附件"]`. The page resets `input.files` right after
//! `change`, so the confirmation is the thumbnail `alt`, not `input.files`.

use musedesk_core::store::Store;
use musedesk_runtime::video::{b64_decode, b64_encode, VideoError, VideoStatus, VideoSubmit, VideoTask};
use serde_json::Value;
use tauri::WebviewWindow;

/// Bumped whenever a selector changes; quoted in every `siteChanged` message.
/// v2 = chat flow (muse.ai has no `/video` page; see the module docs); v3 = rev58: the composer
/// probe only accepts the composer textarea and `cancel` reports `not_running` when no stop
/// button is mounted; v4 = rev61: `firstFrame` / `refImages` go into the composer file input
/// before the prompt is sent.
pub const SITE_SCRIPT_VERSION: u32 = 4;

/// Composer attachment selectors (probed on muse.ai 2026-12-21):
/// - the composer root (`[data-hatch-composer-chrome="true"]`) holds the textarea, the file
///   input and the attachment strip — a sent user message in the thread also shows
///   `img[alt="<name>"]` (same file names), so thumbnails must be looked up INSIDE this root
/// - the hidden multi-file input lives in the composer row next to the textarea
/// - an attached image is rendered as `img[alt="<file name>"]` (blob: src)
/// - every attachment carries its own remove button
pub const COMPOSER_ROOT_SELECTOR: &str = "[data-hatch-composer-chrome=\"true\"]";
pub const FILE_INPUT_SELECTOR: &str = "input[type=\"file\"]";
pub const REMOVE_ATTACHMENT_SELECTOR: &str = "button[aria-label=\"移除附件\"]";

/// Per-image and total caps for `firstFrame` / `refImages` (the base64 is inlined into the
/// attach eval, so the payload is carried to the page in one script string).
pub const MAX_REF_IMAGE_BYTES: usize = 6 * 1024 * 1024;
pub const MAX_REF_TOTAL_BYTES: usize = 12 * 1024 * 1024;

/// How long the Rust side polls for the attachment thumbnails after the attach eval.
pub const REF_ATTACH_TIMEOUT_MS: u64 = 6_000;
pub const REF_ATTACH_POLL_MS: u64 = 150;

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

/// One image on its way into the composer file input: the `File` name (= the `img[alt]` the
/// site renders), the MIME type and the base64 the attach script turns back into bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefImage {
    pub name: String,
    pub mime: String,
    pub base64: String,
}

fn image_mime_of(name: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// `[A-Za-z0-9._-]` only — the name is written into a `File` and matched back with an
/// `img[alt="<name>"]` attribute selector, so quotes / spaces / non-ASCII are mapped to `_`
/// (the extension stays, so the MIME type still matches the bytes). Falls back to `ref-<n>`.
fn safe_ref_name(raw: &str, index: usize) -> String {
    let mapped: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let trimmed = mapped.trim_matches(|c| matches!(c, '.' | '_' | '-')).to_string();
    if trimmed.is_empty() {
        format!("ref-{index}")
    } else {
        trimmed
    }
}

/// Two refs with the same file name (e.g. `a/ref.png` and `b/ref.png`) must still show up as two
/// distinct thumbnails, otherwise the attach probe counts one and reports a missing image.
fn unique_ref_name(name: &str, taken: &[RefImage]) -> String {
    if !taken.iter().any(|r| r.name == name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    for k in 2..1000 {
        let cand = match ext {
            Some(e) => format!("{stem}-{k}.{e}"),
            None => format!("{stem}-{k}"),
        };
        if !taken.iter().any(|r| r.name == cand) {
            return cand;
        }
    }
    format!("{stem}-{}", taken.len() + 1)
}

/// Resolves one `firstFrame` / `refImages` value: a `data:` URL (base64), a filesystem path
/// (absolute or containing `/` / `\`), otherwise an artifact name in this project's
/// `artifacts/` dir. Returns `(file name, mime, bytes)`.
fn resolve_one(
    store: &Store,
    project_id: &str,
    raw: &str,
    index: usize,
) -> Result<(String, &'static str, Vec<u8>), VideoError> {
    if let Some(rest) = raw.strip_prefix("data:") {
        let (head, payload) = rest.split_once(',').ok_or_else(|| {
            // char-wise truncation: a byte slice can land inside a multi-byte char and panic
            let shown: String = raw.chars().take(64).collect();
            VideoError::Config(format!("ref image data URL has no comma: {shown}"))
        })?;
        if !head.split(';').any(|p| p.trim().eq_ignore_ascii_case("base64")) {
            return Err(VideoError::Config(
                "ref image data URL must be base64 (data:image/png;base64,...)".into(),
            ));
        }
        let mime_raw = head.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let ext = match mime_raw.as_str() {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            other => {
                return Err(VideoError::Config(format!(
                    "unsupported ref image data URL type: {other} (image/png, image/jpeg, image/webp, image/gif)"
                )))
            }
        };
        let mime = image_mime_of(&format!("x.{ext}")).unwrap_or("image/png");
        let bytes = b64_decode(payload.trim())
            .map_err(|e| VideoError::Config(format!("ref image data URL: {e}")))?;
        return Ok((format!("ref-{index}.{ext}"), mime, bytes));
    }
    if raw.contains('/') || raw.contains('\\') || std::path::Path::new(raw).is_absolute() {
        let path = std::path::Path::new(raw);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let mime = image_mime_of(&name).ok_or_else(|| {
            VideoError::Config(format!(
                "unsupported ref image type: {raw} (png / jpg / jpeg / webp / gif)"
            ))
        })?;
        let bytes = std::fs::read(path)
            .map_err(|e| VideoError::Config(format!("cannot read ref image {raw}: {e}")))?;
        return Ok((name, mime, bytes));
    }
    let mime = image_mime_of(raw).ok_or_else(|| {
        VideoError::Config(format!(
            "unsupported ref image type: {raw} (png / jpg / jpeg / webp / gif)"
        ))
    })?;
    let bytes = store
        .read_artifact_bytes(project_id, raw)
        .map_err(|e| VideoError::Config(format!("ref image artifact {raw}: {e}")))?;
    Ok((raw.to_string(), mime, bytes))
}

/// v4: turns `submit.firstFrame` + `submit.refImages` into composer attachments. `firstFrame`
/// comes first (the chat composer has one file input and no first-frame slot, so it is uploaded
/// as the first attachment), then `refImages` in order. Empty refs resolve to an empty list —
/// the submit then still clears leftover composer attachments before running `submit_script`.
pub fn resolve_ref_images(
    store: &Store,
    project_id: &str,
    s: &VideoSubmit,
) -> Result<Vec<RefImage>, VideoError> {
    let mut out: Vec<RefImage> = Vec::new();
    let mut total = 0usize;
    let values = s
        .first_frame
        .iter()
        .map(String::as_str)
        .chain(s.ref_images.iter().map(String::as_str));
    for (i, raw) in values.enumerate() {
        let raw = raw.trim();
        let index = i + 1;
        if raw.is_empty() {
            return Err(VideoError::Config(format!("ref image #{index} is empty")));
        }
        let (name, mime, bytes) = resolve_one(store, project_id, raw, index)?;
        if bytes.is_empty() {
            return Err(VideoError::Config(format!("ref image {name} is empty ({raw})")));
        }
        if bytes.len() > MAX_REF_IMAGE_BYTES {
            return Err(VideoError::Config(format!(
                "ref image {name} is {} bytes, max {MAX_REF_IMAGE_BYTES} per image",
                bytes.len()
            )));
        }
        total += bytes.len();
        if total > MAX_REF_TOTAL_BYTES {
            return Err(VideoError::Config(format!(
                "ref images total {total} bytes, max {MAX_REF_TOTAL_BYTES}"
            )));
        }
        let name = unique_ref_name(&safe_ref_name(&name, index), &out);
        out.push(RefImage {
            name,
            mime: mime.to_string(),
            base64: b64_encode(&bytes),
        });
    }
    Ok(out)
}

/// v4: clicks ONE `移除附件` button inside the composer root (the composer may still hold
/// attachments from a failed attempt or a manual upload). One click per eval: React commits
/// between evals, so the next call sees fresh buttons. While a reply is generating the stop
/// button is mounted and the composer is left alone (`{ status: "busy", removed: false }` —
/// the submit bails out as busy right after). A missing composer root is `siteChanged` (same
/// as `attach_script` / `attach_state_script`): the strip cannot be proven empty without it.
/// Returns `{ status: "clearing", removed: true, left }` while buttons remain (left = buttons
/// still mounted AFTER this click) and `{ status: "clear", removed: false, left: 0 }` once the
/// composer is empty.
pub fn clear_attachment_script() -> String {
    format!(
        r#"(function(){{
  var v = {ver};
  if (document.querySelector('[data-hatch-composer-action="stop"]')) {{
    return {{ status: "busy", removed: false, left: 0 }};
  }}
  var root = document.querySelector('{root}');
  if (!root) return {{ error: "siteChanged", message: "composer root not found (script v" + v + ")" }};
  var btns = root.querySelectorAll('{rm}');
  if (!btns.length) return {{ status: "clear", removed: false, left: 0 }};
  btns[0].click();
  return {{ status: "clearing", removed: true, left: btns.length - 1 }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        root = COMPOSER_ROOT_SELECTOR,
        rm = REMOVE_ATTACHMENT_SELECTOR,
    )
}

/// v4: puts every resolved image into the composer's file input in one `DataTransfer` and fires
/// `change` — what a file picker does, without the native dialog. Returns
/// `{ status: "attached", count }` or `{ error: "busy" | "siteChanged" | "io", message }`.
pub fn attach_script(refs: &[RefImage]) -> String {
    let items = Value::Array(
        refs.iter()
            .map(|r| serde_json::json!({ "name": r.name, "mime": r.mime, "b64": r.base64 }))
            .collect(),
    )
    .to_string();
    format!(
        r#"(function(){{
  var v = {ver};
  var items = {items};
  if (!items.length) return {{ status: "attached", count: 0 }};
  var promptEl = document.querySelector('textarea[data-hatch-composer-prehydration-input]');
  if (!promptEl) return {{ error: "siteChanged", message: "composer not found (script v" + v + ")" }};
  if (document.querySelector('[data-hatch-composer-action="stop"]')) {{
    return {{ error: "busy", message: "the site is still generating the previous reply" }};
  }}
  var root = document.querySelector('{root}');
  if (!root) return {{ error: "siteChanged", message: "composer root not found (script v" + v + ")" }};
  var input = root.querySelector('{file_input}');
  if (!input) return {{ error: "siteChanged", message: "composer file input not found (script v" + v + ")" }};
  var left = root.querySelectorAll('{rm}').length;
  if (left) return {{ error: "io", message: "the composer still holds " + left + " attachment(s) (script v" + v + ")" }};
  var dt = new DataTransfer();
  try {{
    for (var i = 0; i < items.length; i++) {{
      var bin = atob(items[i].b64);
      var bytes = new Uint8Array(bin.length);
      for (var j = 0; j < bin.length; j++) bytes[j] = bin.charCodeAt(j);
      dt.items.add(new File([bytes], items[i].name, {{ type: items[i].mime }}));
    }}
  }} catch (e) {{
    return {{ error: "siteChanged", message: "cannot build the attachment list: " + e + " (script v" + v + ")" }};
  }}
  input.files = dt.files;
  if (!input.files || input.files.length !== items.length) {{
    return {{ error: "siteChanged", message: "the file input kept " + (input.files ? input.files.length : 0) + " of " + items.length + " file(s) (script v" + v + ")" }};
  }}
  input.dispatchEvent(new Event("change", {{ bubbles: true }}));
  return {{ status: "attached", count: items.length }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        items = items,
        file_input = FILE_INPUT_SELECTOR,
        rm = REMOVE_ATTACHMENT_SELECTOR,
        root = COMPOSER_ROOT_SELECTOR,
    )
}

/// v4: reads the composer back — one `img[alt="<name>"]` per attached image (the page resets
/// `input.files` right after `change`, so the thumbnail is the confirmation) and how many
/// `移除附件` buttons are mounted. The lookup is scoped to the composer root: a sent message in
/// the thread keeps an `img[alt="<name>"]` with the same file name, so a document-wide query
/// would report the attachment as present on a later submit that never attached anything.
/// Returns `{ status: "attaching", ready, missing, present, leftovers }` or
/// `{ error: "siteChanged" }` when the composer root is gone.
pub fn attach_state_script(names: &[String]) -> String {
    let names = Value::Array(names.iter().map(|n| Value::String(n.clone())).collect()).to_string();
    format!(
        r#"(function(){{
  var v = {ver};
  var names = {names};
  var root = document.querySelector('{root}');
  if (!root) return {{ error: "siteChanged", message: "composer root not found (script v" + v + ")" }};
  var missing = [];
  for (var i = 0; i < names.length; i++) {{
    if (!root.querySelector('img[alt="' + names[i] + '"]')) missing.push(names[i]);
  }}
  return {{ status: "attaching", ready: missing.length === 0, missing: missing,
            present: names.length - missing.length,
            leftovers: root.querySelectorAll('{rm}').length }};
}})()"#,
        ver = SITE_SCRIPT_VERSION,
        names = names,
        rm = REMOVE_ATTACHMENT_SELECTOR,
        root = COMPOSER_ROOT_SELECTOR,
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
        // (rev61: v4 = attachment flow, so the pinned version moved from 3 to 4)
        assert_eq!(SITE_SCRIPT_VERSION, 4);
        let s = submit_script(&submit());
        assert!(s.contains("var v = 4;"), "{s}");
        let p = poll_script(None);
        assert!(p.contains("var v = 4;"), "{p}");
    }

    fn ref_img(name: &str, mime: &str) -> RefImage {
        RefImage {
            name: name.into(),
            mime: mime.into(),
            base64: b64_encode(b"png-bytes"),
        }
    }

    #[test]
    fn rev61_attach_script_puts_every_image_into_the_file_input() {
        let refs = vec![
            ref_img("frame.png", "image/png"),
            ref_img("a_ref.jpg", "image/jpeg"),
        ];
        let s = attach_script(&refs);
        assert!(s.contains("var v = 4;"), "script version: {s}");
        assert!(s.contains(FILE_INPUT_SELECTOR), "file input selector: {s}");
        // rev61 rev2 (#3): the file input is looked up inside the composer root only
        assert!(
            s.contains(&format!("root.querySelector('{FILE_INPUT_SELECTOR}')")),
            "the file input is taken from the composer root: {s}"
        );
        assert!(
            !s.contains(&format!("document.querySelector('{FILE_INPUT_SELECTOR}')")),
            "no document-wide file input lookup: {s}"
        );
        assert!(s.contains("new DataTransfer()"), "{s}");
        assert!(s.contains("dt.items.add(new File([bytes]"), "{s}");
        assert!(s.contains("type: items[i].mime"), "{s}");
        assert!(s.contains("i < items.length"), "every image goes in: {s}");
        assert!(s.contains("atob(items[i].b64)"), "{s}");
        assert!(s.contains("input.files = dt.files;"), "{s}");
        assert!(s.contains("input.files.length !== items.length"), "short list is siteChanged: {s}");
        assert!(s.contains("new Event(\"change\", { bubbles: true })"), "{s}");
        assert!(s.contains("\"name\":\"frame.png\""), "first ref name is inlined: {s}");
        assert!(s.contains("\"mime\":\"image/png\""), "first ref mime is inlined: {s}");
        assert!(s.contains("\"name\":\"a_ref.jpg\""), "second ref name is inlined: {s}");
        assert!(s.contains("\"mime\":\"image/jpeg\""), "second ref mime is inlined: {s}");
        assert!(s.contains(REMOVE_ATTACHMENT_SELECTOR), "leftover guard: {s}");
        let rm_scoped = format!("root.querySelectorAll('{REMOVE_ATTACHMENT_SELECTOR}').length");
        assert!(s.contains(&rm_scoped), "the leftover guard looks inside the composer root: {s}");
        assert!(s.contains("composer root not found"), "{s}");
        assert!(s.contains("composer file input not found"), "{s}");
        assert!(s.contains("error: \"busy\""), "a running reply is busy: {s}");
        assert!(s.contains("error: \"io\""), "leftover attachments are retryable: {s}");
        assert!(!s.contains("async"), "scripts must be synchronous: {s}");
        assert!(!s.contains("await"), "scripts must be synchronous: {s}");
        // empty refs: no DataTransfer, no error — the plain v3 submit path
        let empty = attach_script(&[]);
        assert!(empty.contains("if (!items.length) return { status: \"attached\", count: 0 };"), "{empty}");
    }

    #[test]
    fn rev61_attach_state_script_matches_each_thumbnail_by_alt() {
        let s = attach_state_script(&["frame.png".into(), "a_ref.jpg".into()]);
        assert!(s.contains("var v = 4;"), "script version: {s}");
        assert!(s.contains("img[alt=\"' + names[i] + '\"]"), "alt lookup: {s}");
        // rev61 review #1 (high): a sent message in the thread keeps an img[alt] with the
        // same file name, so the lookup MUST be scoped to the composer root
        assert!(
            s.contains("root.querySelector('img[alt=\"' + names[i] + '\"]')"),
            "thumbnails are looked up inside the composer root only: {s}"
        );
        assert!(
            !s.contains("document.querySelector('img[alt=\"' + names[i]"),
            "no document-wide thumbnail lookup: {s}"
        );
        assert!(
            s.contains(&format!("leftovers: root.querySelectorAll('{REMOVE_ATTACHMENT_SELECTOR}').length")),
            "leftovers are counted inside the root: {s}"
        );
        assert!(s.contains("error: \"siteChanged\""), "a missing composer root is siteChanged: {s}");
        assert!(s.contains("composer root not found (script v\" + v + \")"), "{s}");
        assert!(s.contains("\"frame.png\",\"a_ref.jpg\""), "{s}");
        assert!(s.contains("ready: missing.length === 0"), "{s}");
        assert!(s.contains("missing: missing"), "{s}");
        assert!(s.contains(REMOVE_ATTACHMENT_SELECTOR), "{s}");
        assert!(!s.contains("async") && !s.contains("await"), "sync only: {s}");
        let none = attach_state_script(&[]);
        assert!(none.contains("var names = [];"), "{none}");
    }

    #[test]
    fn rev61_clear_attachment_script_clicks_one_remove_button() {
        let s = clear_attachment_script();
        assert!(s.contains("var v = 4;"), "script version: {s}");
        assert!(s.contains("var root = document.querySelector('"), "root scoped: {s}");
        assert!(
            s.contains(&format!("root.querySelectorAll('{REMOVE_ATTACHMENT_SELECTOR}')")),
            "only the composer's own remove buttons: {s}"
        );
        assert_eq!(s.matches(".click()").count(), 1, "one click per eval: {s}");
        assert!(s.contains("btns[0].click();"), "{s}");
        assert!(s.contains("status: \"busy\", removed: false, left: 0"), "a generating reply is busy: {s}");
        assert!(s.contains("status: \"clear\", removed: false, left: 0"), "{s}");
        assert!(s.contains("status: \"clearing\", removed: true, left: btns.length - 1"), "{s}");
        // rev61 rev2 (#1): a missing composer root is siteChanged, NEVER "already clear" —
        // otherwise a renamed attribute would let a dirty strip through a no-refs submit
        assert!(s.contains("error: \"siteChanged\""), "missing root is siteChanged: {s}");
        assert!(s.contains("composer root not found (script v\" + v + \")"), "{s}");
        assert!(
            !s.contains("if (!root) return { status: \"clear\""),
            "a missing root must not read as an empty strip: {s}"
        );
        assert!(!s.contains("async") && !s.contains("await"), "sync only: {s}");
    }

    #[test]
    fn rev61_submit_runs_the_attach_step_before_the_send_script() {
        // v3's Submit branch evaluated submit_script directly. v4 must resolve the refs from
        // the project store, attach them under the same turn lock, and only then send — and
        // clear the composer on the no-refs path too (rev61 review #3).
        let src = include_str!("bot_cmds.rs");
        let i_resolve = src
            .find("let refs = crate::video_site::resolve_ref_images(&store, &s.project_id, s)?;")
            .expect("video_submit resolves firstFrame/refImages from the store");
        // everything after the resolve, so an earlier match in another function cannot count
        let after_resolve = &src[i_resolve..];
        let i_page = after_resolve
            .find("crate::video_site::ensure_video_page(&win, &account.url).await?;")
            .expect("video_submit opens the composer first");
        let i_attach = after_resolve
            .find("attach_ref_images(&win, &refs).await?;")
            .expect("video_submit runs the attach step");
        let i_send = after_resolve
            .find("let script = crate::video_site::submit_script(s);")
            .expect("video_submit sends after the attach");
        assert!(
            i_page < i_attach && i_attach < i_send,
            "resolve -> open composer -> attach -> send ({i_page} {i_attach} {i_send})"
        );
        let between = &after_resolve[i_page..i_send];
        assert!(
            between.contains("if refs.is_empty() {"),
            "the composer branch is decided after the page is ready: {between}"
        );
        assert!(
            between.contains("clear_composer_leftovers(&win).await?;"),
            "no refs still clears leftover attachments before sending"
        );
        assert!(
            !between.contains("if !refs.is_empty() {"),
            "the attach step must not be the only path that touches the composer"
        );
        // both failed attach attempts clear the strip, not just the retry
        let i_fn = src.find("async fn attach_ref_images(").expect("attach_ref_images exists");
        let fn_tail = &src[i_fn..];
        assert_eq!(
            fn_tail.matches("clear_composer_leftovers(win).await").count(),
            2,
            "attach clears once before the attempts and once after each failed attempt"
        );
        assert!(
            !fn_tail.contains("if attempt == 0 {\n            clear_composer_leftovers"),
            "the final failure clears the composer too"
        );
        // the clear helper confirms the strip is empty instead of assuming it after N ticks
        let i_clear = src.find("async fn clear_composer_leftovers(").expect("clear helper exists");
        let clear_src = &src[i_clear..i_fn];
        assert!(clear_src.contains("CLEAR_TICKS"), "{clear_src}");
        assert!(
            clear_src.contains("the composer still holds attachment(s) after"),
            "a strip that never empties is a siteChanged: {clear_src}"
        );
        assert!(
            clear_src.contains("let removed = v.get(\"removed\")")
                && clear_src.contains("if last_left == 0 && !removed {"),
            "an empty strip is read from `left` (not from `removed`): {clear_src}"
        );
        assert!(
            clear_src.contains("tokio::time::sleep(std::time::Duration::from_millis(150)).await;"),
            "the last remove click still sleeps one tick before the next eval: {clear_src}"
        );
        assert!(
            src.contains("let raw = video_submit(&self.app, s, 30_000)?;"),
            "the Submit action goes through video_submit"
        );
        assert!(
            !src.contains("let script = crate::video_site::submit_script(s);\n                let raw = video_eval("),
            "the v3 direct submit eval is gone"
        );
    }

    #[test]
    fn rev61_resolve_ref_images_reads_artifact_path_and_data_url_in_order() {
        let dir = std::env::temp_dir().join(format!("musedesk-ref-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir);
        let project = "proj-ref";
        let arts = store.project_dir(project).join("artifacts");
        std::fs::create_dir_all(&arts).unwrap();
        std::fs::write(arts.join("ref.png"), b"ARTIFACT-PNG").unwrap();
        let disk = dir.join("on disk.jpg");
        std::fs::write(&disk, b"DISK-JPG").unwrap();
        let data_url = format!("data:image/webp;base64,{}", b64_encode(b"DATA-WEBP"));

        let mut s = submit();
        s.first_frame = Some("ref.png".into());
        s.ref_images = vec![disk.to_string_lossy().to_string(), data_url];
        let refs = resolve_ref_images(&store, project, &s).unwrap();
        assert_eq!(
            refs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["ref.png", "on_disk.jpg", "ref-3.webp"],
            "firstFrame first, then refImages; non [A-Za-z0-9._-] becomes _"
        );
        assert_eq!(
            refs.iter().map(|r| r.mime.as_str()).collect::<Vec<_>>(),
            vec!["image/png", "image/jpeg", "image/webp"]
        );
        assert_eq!(b64_decode(&refs[0].base64).unwrap(), b"ARTIFACT-PNG");
        assert_eq!(b64_decode(&refs[1].base64).unwrap(), b"DISK-JPG");
        assert_eq!(b64_decode(&refs[2].base64).unwrap(), b"DATA-WEBP");

        // no refs -> empty list (the plain v3 submit path)
        assert!(resolve_ref_images(&store, project, &submit()).unwrap().is_empty());

        // same file name twice gets a distinct thumbnail (otherwise one alt counts for both)
        let mut dup = submit();
        dup.ref_images = vec!["ref.png".into(), "ref.png".into(), "ref.png".into()];
        let names: Vec<String> = resolve_ref_images(&store, project, &dup)
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, vec!["ref.png", "ref-2.png", "ref-3.png"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rev61_unique_ref_name_numbers_duplicates_and_keeps_the_extension() {
        let named = |n: &str| RefImage {
            name: n.into(),
            mime: "image/png".into(),
            base64: String::new(),
        };
        assert_eq!(unique_ref_name("ref.png", &[]), "ref.png");
        assert_eq!(
            unique_ref_name("ref.png", &[named("ref.png")]),
            "ref-2.png",
            "the extension stays so the MIME type still matches the bytes"
        );
        assert_eq!(
            unique_ref_name("ref.png", &[named("ref.png"), named("ref-2.png")]),
            "ref-3.png",
            "the counter skips names already taken"
        );
        assert_eq!(
            unique_ref_name("noname", &[named("noname")]),
            "noname-2",
            "a name without a dot still gets a distinct suffix"
        );
    }

    #[test]
    fn rev61_resolve_ref_images_rejects_bad_or_oversized_input() {
        let dir = std::env::temp_dir().join(format!("musedesk-ref-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir);
        let project = "proj-bad";
        std::fs::create_dir_all(store.project_dir(project).join("artifacts")).unwrap();

        let mut s = submit();
        s.ref_images = vec!["missing.png".into()];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(matches!(e, VideoError::Config(_)), "{e}");
        assert!(e.message().contains("artifact not found"), "{e}");

        s.ref_images = vec!["notes.txt".into()];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(e.message().contains("unsupported ref image type"), "{e}");

        // a path (anything with a separator) is read straight off the filesystem, not joined
        // to the project: a missing one is a config error that names the file
        let missing_path = dir.join("no-such-dir").join("escape.png");
        s.ref_images = vec![missing_path.to_string_lossy().to_string()];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(matches!(e, VideoError::Config(_)), "{e}");
        assert!(e.message().contains("cannot read ref image"), "{e}");

        s.ref_images = vec!["data:image/png,not-base64".into()];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(e.message().contains("must be base64"), "{e}");

        // rev61 review #2 (medium): the truncation shown in the error must not slice a
        // multi-byte char in half — 5 + 58 = 63 bytes, so byte 64 is inside 画
        let mut no_comma = String::from("data:");
        no_comma.push_str(&"a".repeat(58));
        no_comma.push('画');
        no_comma.push_str("tail");
        s.ref_images = vec![no_comma];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(matches!(e, VideoError::Config(_)), "{e}");
        assert!(e.message().contains("has no comma"), "{e}");

        s.ref_images = vec![format!("data:image/png;base64,{}", b64_encode(b""))];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(e.message().contains("is empty"), "{e}");

        s.ref_images = vec![format!("data:image/bmp;base64,{}", b64_encode(b"BMP"))];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(e.message().contains("unsupported ref image data URL type"), "{e}");

        // one byte over the per-image cap is refused before any base64 reaches the page
        let big = dir.join("big.png");
        std::fs::write(&big, vec![7u8; MAX_REF_IMAGE_BYTES + 1]).unwrap();
        s.ref_images = vec![big.to_string_lossy().to_string()];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(e.message().contains("max"), "{e}");
        assert!(e.message().contains("per image"), "{e}");

        // exactly at the per-image cap is fine, but the third one breaks the total cap
        let cap = dir.join("cap.png");
        std::fs::write(&cap, vec![7u8; MAX_REF_IMAGE_BYTES]).unwrap();
        let cap_path = cap.to_string_lossy().to_string();
        s.ref_images = vec![cap_path.clone(), cap_path.clone(), cap_path];
        let e = resolve_ref_images(&store, project, &s).unwrap_err();
        assert!(matches!(e, VideoError::Config(_)), "{e}");
        assert!(e.message().contains("ref images total"), "{e}");
        assert!(
            e.message().contains(&MAX_REF_TOTAL_BYTES.to_string()),
            "the total cap is quoted: {e}"
        );

        let _ = std::fs::remove_dir_all(&dir);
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
