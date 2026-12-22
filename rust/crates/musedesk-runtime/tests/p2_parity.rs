use musedesk_runtime::account::{Account, UserAgentMode};
use musedesk_runtime::broadcast::*;
use musedesk_runtime::extensions::*;
use musedesk_runtime::handoff::*;
use musedesk_runtime::theater::*;
use musedesk_runtime::webdav::*;
use serde_json::json;
use std::collections::BTreeMap;

fn acct(id: &str) -> Account {
    Account {
        id: id.to_string(),
        name: format!("name-{id}"),
        url: "https://muse.ai".to_string(),
        color: "sage".into(),
        note: String::new(),
        group: None,
        pinned: false,
        proxy_url: String::new(),
        user_agent_mode: UserAgentMode::Auto,
        custom_user_agent: String::new(),
        zoom_factor: 1.0,
        muted: false,
        created_at: 0,
    }
}

fn msg(role: Role, text: &str) -> ConversationMessage {
    ConversationMessage {
        role,
        text: text.to_string(),
    }
}

// ---------------------------------------------------------------------------
// theater
// ---------------------------------------------------------------------------

#[test]
fn theater_scripts_keep_electron_selectors() {
    assert!(HAS_COMPOSER_SCRIPT.contains(r#"textarea[aria-label="消息"]"#));
    assert!(FOCUS_COMPOSER_SCRIPT.contains("textarea[aria-label=\"Message\"]"));
    assert!(FALLBACK_CLICK_SEND_SCRIPT.contains("EXPLICIT_SEND_RE"));
    assert!(COMPOSER_NON_EMPTY_SCRIPT.contains("val.trim().length > 0"));
    assert!(DISPATCH_ENTER_SCRIPT.contains("keyCode: 13"));
    assert!(IS_EMPTY_NEW_SIDE_CHAT_SCRIPT.contains("新旁聊"));
    assert!(TOP_LEFT_BACK_BTN_SCRIPT.contains("hatch-chat-switcher-trigger"));
    // template literals were unescaped: regexes carry single backslashes
    assert!(EXTRACT_LAST_REPLY_TEMPLATE.contains(r"\d{1,2}:\d{2}"));
    assert!(!EXTRACT_LAST_REPLY_TEMPLATE.contains(r"\\d"));
    assert!(EXTRACT_CONVERSATION_TEMPLATE.contains("hatch-chat-groupable-bubble"));
    // 2026-12-22 live /thread/new (muse-B, Rust shell, follow-up #5): a freshly loaded empty side
    // chat shows the participant chip with the 「正在预热」 warm-up hint ("haha\n正在预热"). Without
    // it in HEADER_CHIP_RE the tier-2 extractor returned that chip as an assistant reply, so
    // open_new_side_chat's !has_reply guard answered false on the very page it exists to accept.
    assert!(EXTRACT_LAST_REPLY_TEMPLATE.contains("正在预热"));
    // P8.26: the chrome-error probe only looks at Chromium's error document, and identifies it
    // by its own timeOrigin so a reload in flight is not mistaken for a new error page
    assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("location.protocol === 'chrome-error:'"));
    assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("document.getElementById('main-frame-error')"));
    assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("classList.contains('neterror')"));
    assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("String(performance.timeOrigin)"));
    assert!(ERROR_PAGE_ORIGIN_SCRIPT.contains("return '';"));
    assert!(!ERROR_PAGE_ORIGIN_SCRIPT.contains("textarea"));
}

#[test]
fn new_side_chat_script_finds_the_panel_entry() {
    // 2026-12-22 live DOM: the dedicated compose button is gone; the entry is a 「新旁聊」 button
    // inside [data-testid="hatch-side-chats-panel-content"], opened by the chat-switcher trigger.
    assert!(NEW_SIDE_CHAT_SCRIPT.contains(r#"[data-testid="hatch-chat-compose"]"#));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains(r#"[data-testid="hatch-side-chats-panel-content"]"#));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("新旁聊"));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains(r"New\s*side\s*chat"));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains(r#"closest('button, [role="button"], a')"#));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("return 'compose';"));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("return 'trigger';"));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("return 'none';"));
    // P8.47 follow-up #3 (reviewer-rev67w2): a visible panel whose entry has not rendered yet is
    // retryable ('pending'), not a dead end ('none'); and the panel branch (selector + pending
    // return) must sit BEFORE the trigger branch, otherwise a retry would click the trigger and
    // close the panel again. Order assertions catch that reorder, which plain contains() cannot.
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("return 'pending';"));
    let panel_at = NEW_SIDE_CHAT_SCRIPT
        .find(r#"[data-testid="hatch-side-chats-panel-content"]"#)
        .expect("panel selector");
    let pending_at = NEW_SIDE_CHAT_SCRIPT
        .find("return 'pending';")
        .expect("pending return");
    let trigger_at = NEW_SIDE_CHAT_SCRIPT
        .find(r#"[data-testid="hatch-chat-switcher-trigger"]"#)
        .expect("trigger selector");
    let none_at = NEW_SIDE_CHAT_SCRIPT
        .find("return 'none';")
        .expect("trailing none");
    assert!(
        panel_at < pending_at && pending_at < trigger_at,
        "panel entry / pending retry must run before the trigger branch"
    );
    assert!(trigger_at < none_at, "the trailing 'none' must come after the trigger branch");
    // P8.47 follow-up #6 (2026-12-22 live DOM): the trigger sometimes opens the chat switcher
    // (主聊天 / 旁聊 tabs) instead of the side-chats list, so the script clicks the 「旁聊」 tab
    // and stays 'pending' — inside the panel branch and again before the trigger branch, so the
    // caller's 2 s / 150 ms poll picks the list up instead of burning the budget on 'trigger'.
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("主聊天"));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("旁聊"));
    let tab_helper_at = NEW_SIDE_CHAT_SCRIPT
        .find("const clickSideTab = () => {")
        .expect("switcher tab helper");
    let tab_in_panel_at = NEW_SIDE_CHAT_SCRIPT
        .find("clickSideTab();")
        .expect("tab click inside the panel branch");
    let tab_before_trigger_at = NEW_SIDE_CHAT_SCRIPT
        .find("if (clickSideTab()) return 'pending';")
        .expect("tab click before the trigger branch");
    assert!(
        tab_helper_at < tab_in_panel_at && tab_in_panel_at < pending_at,
        "clickSideTab() must sit inside the panel branch before the pending return"
    );
    assert!(
        pending_at < tab_before_trigger_at && tab_before_trigger_at < trigger_at,
        "the document-wide tab click must sit between the panel branch and the trigger branch"
    );
    // rev67w7 (2026-12-22 live side-chats panel, Electron 40.9.3): the 「主聊天」 row is a thread
    // row (DIV[role="button"][data-testid="hatch-thread-row"]) and the 「旁聊」 section header is
    // H3 > BUTTON. Neither is a switcher tab, so clickSideTab must skip both (live: the header
    // was clicked once when the panel had no compose / entry yet).
    assert!(NEW_SIDE_CHAT_SCRIPT.contains(r#"if (el.closest('[data-testid="hatch-thread-row"]')) continue;"#));
    assert!(NEW_SIDE_CHAT_SCRIPT.contains("if (el.closest('h1, h2, h3, h4, h5, h6')) continue;"));
}

#[test]
fn extract_last_reply_script_clamps_and_substitutes() {
    let s = extract_last_reply_script(50);
    assert!(s.contains("const MAX_LEN = 200;"));
    assert!(s.contains("hatch-agent-bubble-bg"));
    // rendered <pre> code blocks lose their fence in innerText; the extractor rebuilds them
    assert!(s.contains("const withFences = (el, text) => {"));
    assert!(s.contains("data-hatch-code-block"));
    assert!(s.contains("block.querySelector('.hatch-md-code-header')"));
    assert!(s.contains("ch.tagName === 'SPAN'"));
    assert!(s.contains("data-hatch-markdown-streaming=\"true\""));
    assert!(s.contains("aria-busy"));
    assert!(s.contains("let cursor = 0;"));
    assert!(s.contains("const findAt = (ndl) => {"));
    assert!(s.contains("text[i - 1] === '\\n'"));
    assert!(s.contains("cursor = at + fenced.length;"));
    assert!(s.contains("language-"));
    assert!(s.contains("diffLike"));
    assert!(s.contains("'```' + lang + '\\n' + body + '\\n```'"));
    assert!(s.contains("text.slice(0, at) + fenced + text.slice(origAt + needle.length)"));
    assert_eq!(s.matches("withFences(").count(), 3); // tier 1 (2 returns) + tier 2 return
    // side-chat panel header chip ("wendy", "wendy\n空闲中", "haha\n正在预热") must not be taken as
    // the reply — the last one is the live /thread/new warm-up hint (follow-up #5)
    assert!(s.contains("const HEADER_CHIP_RE = /^(?:[^\\n]{1,40}\\n)?(空闲中|在线|离线|输入中|正在输入|思考中|正在预热)$/;"));
    assert_eq!(s.matches("HEADER_CHIP_RE.test(text)").count(), 1); // tier 2 only
    assert!(s.contains(r#"el.closest('[class*="pointer-events-none"]')"#));
    assert_eq!(s.matches("el.closest('[class*=\"pointer-events-none\"]') &&").count(), 1); // both T2 skips are scoped
    assert!(s.contains("text.length <= 24 && !text.includes('\\n')"));

    let s2 = extract_last_reply_script(9_000);
    assert!(s2.contains("const MAX_LEN = 9000;"));
    assert!(!s2.contains("__MAX_LEN__"));
}

#[test]
fn dom_set_composer_script_embeds_json_escaped_literal() {
    let s = dom_set_composer_script("he said \"hi\"\nline2");
    assert!(s.contains(r#"const TEXT = "he said \"hi\"\nline2";"#));
    assert!(!s.contains("__TEXT__"));
    // round-trips as a JS string literal
    let lit = s
        .split("const TEXT = ")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let parsed: String = serde_json::from_str(lit).unwrap();
    assert_eq!(parsed, "he said \"hi\"\nline2");
}

#[test]
fn extract_conversation_script_clamps_message_count() {
    assert!(extract_conversation_script(0).contains("const MAX_MSGS = 1;"));
    assert!(extract_conversation_script(50).contains("const MAX_MSGS = 20;"));
    assert!(extract_conversation_script(6).contains("const MAX_MSGS = 6;"));
}

#[test]
fn parse_conversation_filters_and_defaults_role() {
    let raw = json!([
        { "role": "user", "text": "  hello  " },
        { "role": "assistant", "text": "world" },
        { "role": "system", "text": "treated as assistant" },
        { "role": "user", "text": "   " },
        { "role": "user" },
        "nope"
    ])
    .to_string();
    let parsed = parse_conversation(&raw);
    assert_eq!(
        parsed,
        vec![
            msg(Role::User, "hello"),
            msg(Role::Assistant, "world"),
            msg(Role::Assistant, "treated as assistant"),
        ]
    );
    assert!(parse_conversation("not json").is_empty());
    assert!(parse_conversation("{}").is_empty());
}

#[test]
fn clip_conversation_keeps_newest_within_budget() {
    let a = "a".repeat(100);
    let b = "b".repeat(100);
    let c = "c".repeat(100);
    let messages = vec![msg(Role::User, &a), msg(Role::Assistant, &b), msg(Role::User, &c)];

    // each line costs 100 + 14 = 114; budget 250 fits two, the third would exceed it
    let ctx = clip_conversation(&messages, 250);
    assert_eq!(ctx.messages.len(), 2);
    assert_eq!(ctx.messages[0].text, b);
    assert_eq!(ctx.messages[1].text, c);
    assert!(ctx.formatted.starts_with("Assistant: bbb"));
    assert!(ctx.formatted.contains("\n\nUser: ccc"));

    // generous budget keeps everything in original order
    let all = clip_conversation(&messages, 10_000);
    assert_eq!(all.messages.len(), 3);
    assert_eq!(all.messages[0].text, a);
}

#[test]
fn clip_conversation_clips_oversized_single_message() {
    let long = "x".repeat(500);
    let ctx = clip_conversation(&[msg(Role::Assistant, &long)], 100);
    assert_eq!(ctx.messages.len(), 1);
    assert_eq!(ctx.messages[0].text.chars().count(), 100);
    assert!(ctx.messages[0].text.ends_with('…'));
    assert!(ctx.formatted.starts_with("Assistant: xxx"));
}

#[test]
fn conversation_from_raw_and_fallback() {
    let raw = json!([{ "role": "assistant", "text": "answer" }]).to_string();
    let ctx = conversation_from_raw(&raw, 200);
    assert_eq!(ctx.formatted, "Assistant: answer");

    assert_eq!(conversation_from_raw("null", 200), ConversationContext::default());

    let fb = fallback_context(Some("  last reply  "), 200);
    assert_eq!(fb.messages, vec![msg(Role::Assistant, "last reply")]);
    assert_eq!(fb.formatted, "Assistant: last reply");
    assert_eq!(fallback_context(None, 200), ConversationContext::default());
    assert_eq!(fallback_context(Some("   "), 200), ConversationContext::default());
}

// ---------------------------------------------------------------------------
// handoff
// ---------------------------------------------------------------------------

#[test]
fn handoff_plan_validates_and_trims() {
    let accounts = vec![acct("a"), acct("b")];
    let req = HandoffRequest {
        source_account_id: "a".into(),
        target_account_id: "b".into(),
        text: "  take over please  ".into(),
        auto_send: true,
        open_new_side_chat: true,
        source_cooldown_minutes: Some(5),
    };
    let plan = plan_handoff(&accounts, &req).unwrap();
    assert_eq!(plan.text, "take over please");
    assert_eq!(plan.target_name, "name-b");
    assert_eq!(plan.source_cooldown_ms, Some(300_000));
    assert!(plan.boosts_target_watch());
    assert_eq!(plan.watch_boost_until(1_000), Some(1_000 + WATCH_BOOST_MS));

    let mut missing_source = req.clone();
    missing_source.source_account_id = "zzz".into();
    assert_eq!(plan_handoff(&accounts, &missing_source), Err(HandoffError::SourceMissing));

    let mut missing_target = req.clone();
    missing_target.target_account_id = "zzz".into();
    assert_eq!(plan_handoff(&accounts, &missing_target), Err(HandoffError::TargetMissing));

    let mut empty = req.clone();
    empty.text = "   ".into();
    assert_eq!(plan_handoff(&accounts, &empty), Err(HandoffError::EmptyText));
    assert_eq!(HandoffError::EmptyText.to_string(), "接力内容不能为空");
}

#[test]
fn handoff_plan_without_cooldown_or_autosend() {
    let accounts = vec![acct("a"), acct("b")];
    let req = HandoffRequest {
        source_account_id: "a".into(),
        target_account_id: "b".into(),
        text: "go".into(),
        auto_send: false,
        open_new_side_chat: false,
        source_cooldown_minutes: Some(0),
    };
    let plan = plan_handoff(&accounts, &req).unwrap();
    assert_eq!(plan.source_cooldown_ms, None);
    assert!(!plan.boosts_target_watch());
    assert_eq!(plan.watch_boost_until(1_000), None);
}

// ---------------------------------------------------------------------------
// broadcast
// ---------------------------------------------------------------------------

#[test]
fn broadcast_plan_dedupes_targets_and_splits() {
    let accounts = vec![acct("a"), acct("b"), acct("c")];
    let ids: Vec<String> = ["a", "zzz", "b", "a", "c", "b"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(dedupe_targets(&ids, &accounts), vec!["a", "b", "c"]);

    let plan = plan_broadcast(
        &ids,
        &accounts,
        "  hello everyone  ",
        BroadcastOptions {
            open_new_side_chat: true,
            split_first_two: true,
        },
    )
    .unwrap();
    assert_eq!(plan.text, "hello everyone");
    assert_eq!(plan.target_ids(), vec!["a", "b", "c"]);
    assert_eq!(plan.protected_ids, vec!["a", "b", "c"]);
    assert!(plan.open_new_side_chat);
    let split = plan.split.unwrap();
    assert_eq!(split.primary_id, "a");
    assert_eq!(split.secondary_id, "b");
    assert_eq!(split.focused_pane, "primary");

    // split needs at least two targets
    let single: Vec<String> = vec!["b".into()];
    let one = plan_broadcast(&single, &accounts, "hi", BroadcastOptions { split_first_two: true, ..Default::default() }).unwrap();
    assert!(one.split.is_none());
}

#[test]
fn broadcast_plan_is_none_when_nothing_to_send() {
    let accounts = vec![acct("a")];
    let ids: Vec<String> = vec!["a".into()];
    assert!(plan_broadcast(&ids, &accounts, "   ", BroadcastOptions::default()).is_none());
    let unknown: Vec<String> = vec!["zzz".into()];
    assert!(plan_broadcast(&unknown, &accounts, "hi", BroadcastOptions::default()).is_none());
    let empty: Vec<String> = vec![];
    assert!(plan_broadcast(&empty, &accounts, "hi", BroadcastOptions::default()).is_none());
}

#[test]
fn broadcast_target_result_serializes_error_only_when_failed() {
    let ok = serde_json::to_value(BroadcastTargetResult::ok("a")).unwrap();
    assert_eq!(ok, json!({ "accountId": "a", "ok": true }));
    let bad = serde_json::to_value(BroadcastTargetResult::fail("b", ERR_COMPOSER_NOT_READY)).unwrap();
    assert_eq!(
        bad,
        json!({ "accountId": "b", "ok": false, "error": "页面输入框未就绪" })
    );
}

// ---------------------------------------------------------------------------
// extensions
// ---------------------------------------------------------------------------

#[test]
fn audit_prompt_switches_language() {
    assert!(get_audit_extensions_prompt(Lang::ZhCn).contains("请盘点你当前账号环境下"));
    assert!(get_audit_extensions_prompt(Lang::EnUs).contains("Please list all custom tools"));
    assert_eq!(Lang::from_tag("en-US"), Lang::EnUs);
    assert_eq!(Lang::from_tag("zh-CN"), Lang::ZhCn);
    assert_eq!(Lang::from_tag("whatever"), Lang::ZhCn);
}

#[test]
fn parse_audit_reply_handles_fenced_json_and_defaults() {
    let reply = r#"好的，结果如下：
```json
[
  { "kind": "skill", "name": " 代码审查 ", "description": "review code", "skillContent": "  # Steps\n1. read  " },
  { "kind": "mcp", "name": "Remote MCP", "mcpUrl": " https://mcp.example.com/sse ", "mcpTransport": "sse", "mcpAuth": "api-key" },
  { "kind": "mcp", "name": "Local MCP", "mcpCommand": "npx foo" },
  { "kind": "other", "name": "ignored" },
  { "kind": "skill", "name": "" }
]
```"#;
    let drafts = parse_audit_reply(reply, "acct-1");
    assert_eq!(drafts.len(), 3);

    assert_eq!(drafts[0].kind, ExtensionKind::Skill);
    assert_eq!(drafts[0].name, "代码审查");
    assert_eq!(drafts[0].description, "review code");
    assert_eq!(drafts[0].skill_content.as_deref(), Some("# Steps\n1. read"));
    assert_eq!(drafts[0].mcp_transport, None);
    assert_eq!(drafts[0].installed_account_ids, vec!["acct-1"]);
    assert_eq!(drafts[0].source_account_id.as_deref(), Some("acct-1"));

    assert_eq!(drafts[1].kind, ExtensionKind::Mcp);
    assert_eq!(drafts[1].mcp_url.as_deref(), Some("https://mcp.example.com/sse"));
    assert_eq!(drafts[1].mcp_transport, Some(McpTransport::Sse));
    assert_eq!(drafts[1].mcp_auth, Some(McpAuth::ApiKey));

    // no url -> stdio + auth none
    assert_eq!(drafts[2].mcp_url, None);
    assert_eq!(drafts[2].mcp_transport, Some(McpTransport::Stdio));
    assert_eq!(drafts[2].mcp_auth, Some(McpAuth::None));
    assert_eq!(drafts[2].mcp_command.as_deref(), Some("npx foo"));
}

#[test]
fn parse_audit_reply_falls_back_to_bare_array_and_rejects_garbage() {
    let bare = r#"blah [{"kind":"skill","name":"S","skillContent":"x"}] trailing"#;
    let drafts = parse_audit_reply(bare, "acct-2");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].name, "S");

    assert!(parse_audit_reply("no json here", "a").is_empty());
    assert!(parse_audit_reply("```json\nnot json\n```", "a").is_empty());
    assert!(parse_audit_reply("", "a").is_empty());
    assert!(parse_audit_reply(r#"{"kind":"skill","name":"S"}"#, "a").is_empty());
}

fn ext(kind: ExtensionKind, name: &str) -> SharedExtension {
    SharedExtension {
        id: format!("ext-{name}"),
        kind,
        name: name.to_string(),
        description: "desc".to_string(),
        mcp_url: None,
        mcp_transport: None,
        mcp_auth: None,
        mcp_command: None,
        skill_content: None,
        installed_account_ids: vec![],
        source_account_id: None,
        created_at: 0,
        updated_at: 0,
    }
}

#[test]
fn build_sync_prompt_covers_skill_and_mcp_variants() {
    let skill = ext(ExtensionKind::Skill, "审查");
    let zh = build_sync_prompt(&skill, Lang::ZhCn);
    assert!(zh.contains("请帮我在你当前的环境中安装并保存以下自定义技能（Skill）：「审查」"));
    assert!(zh.contains("```markdown\n# 审查\n\ndesc\n```"));
    let en = build_sync_prompt(&skill, Lang::EnUs);
    assert!(en.contains("Please install and save the following custom Skill in your environment: \"审查\""));
    assert!(en.contains("```markdown\n# 审查\n\ndesc\n```"));

    let mut remote = ext(ExtensionKind::Mcp, "Remote");
    remote.mcp_url = Some("https://x.example/mcp".into());
    remote.mcp_transport = Some(McpTransport::Sse);
    remote.mcp_auth = Some(McpAuth::OAuth);
    let r = build_sync_prompt(&remote, Lang::ZhCn);
    assert!(r.contains("Name: Remote"));
    assert!(r.contains("Transport: remote SSE"));
    assert!(r.contains("URL: https://x.example/mcp"));
    assert!(r.contains("Auth: OAuth"));
    assert!(r.contains("Purpose: desc"));

    let mut local = ext(ExtensionKind::Mcp, "Local");
    local.mcp_command = Some("npx foo".into());
    let l = build_sync_prompt(&local, Lang::ZhCn);
    assert!(l.contains("本地 / stdio MCP 工具：「Local」"));
    assert!(l.contains("安装/启动方式参考：npx foo"));
    let le = build_sync_prompt(&local, Lang::EnUs);
    assert!(le.contains("local / stdio MCP tool in your cloud VM environment: \"Local\""));
    assert!(le.contains("Install / Launch command: npx foo"));
}

#[test]
fn build_batch_sync_prompt_groups_and_counts() {
    let mut remote = ext(ExtensionKind::Mcp, "R1");
    remote.mcp_url = Some("https://r.example/mcp".into());
    remote.mcp_transport = Some(McpTransport::StreamableHttp);
    remote.mcp_auth = Some(McpAuth::ApiKey);
    let mut local = ext(ExtensionKind::Mcp, "L1");
    local.mcp_command = Some("uvx tool".into());
    let mut skill = ext(ExtensionKind::Skill, "S1");
    skill.skill_content = Some("  # S1 steps  ".into());

    let zh = build_batch_sync_prompt(&[remote.clone(), local.clone(), skill.clone()], Lang::ZhCn);
    assert!(zh.starts_with("请帮我批量在你当前账号环境中安装并配置以下 3 项扩展能力"));
    assert!(zh.contains("### 一、远程 MCP / Custom Connectors（共 1 项）"));
    assert!(zh.contains("1. Name: R1"));
    assert!(zh.contains("   Auth: API Key / Bearer Token"));
    assert!(zh.contains("### 本地 / VM 内置 MCP 工具（共 1 项，请在当前环境内安装并配置好）"));
    assert!(zh.contains("1. 名称：L1"));
    assert!(zh.contains("   安装/启动方式：uvx tool"));
    assert!(zh.contains("### 自定义 Skills（共 1 项，请保存为持久化 Skill）"));
    assert!(zh.contains("```markdown\n# S1 steps\n```"));

    let en = build_batch_sync_prompt(&[remote, local, skill], Lang::EnUs);
    assert!(en.starts_with("Please batch-install and configure the following 3 extensions"));
    assert!(en.contains("### Remote MCP / Custom Connectors (1)"));
    assert!(en.contains("### Local / VM Stdio MCP Tools (1 — install & register in your VM)"));
    assert!(en.contains("1. Name：L1"));
    assert!(en.contains("### Custom Skills (1 — save as persistent Skills)"));
}

// ---------------------------------------------------------------------------
// webdav
// ---------------------------------------------------------------------------

#[test]
fn normalize_webdav_file_url_handles_json_and_directory() {
    let dir = normalize_webdav_file_url(" https://dav.example.com/remote.php/dav/files/me/ ").unwrap();
    assert_eq!(dir.dir_url, "https://dav.example.com/remote.php/dav/files/me/");
    assert_eq!(
        dir.file_url,
        "https://dav.example.com/remote.php/dav/files/me/musedesk-sync.enc.json"
    );

    let file = normalize_webdav_file_url("https://dav.example.com/dir/custom.json").unwrap();
    assert_eq!(file.file_url, "https://dav.example.com/dir/custom.json");
    assert_eq!(file.dir_url, "https://dav.example.com/dir/");

    let root = normalize_webdav_file_url("https://dav.example.com").unwrap();
    assert_eq!(root.dir_url, "https://dav.example.com/");
    assert_eq!(root.file_url, "https://dav.example.com/musedesk-sync.enc.json");

    assert!(normalize_webdav_file_url("ftp://dav.example.com/x").is_err());
    assert!(normalize_webdav_file_url("not a url").is_err());
}

#[test]
fn encrypt_decrypt_roundtrip_and_envelope_shape() {
    let plaintext = r#"{"version":1,"accounts":[],"note":"中文 ok"}"#;
    let envelope_json = encrypt_sync_payload(plaintext, "  s3cret pass  ", 1_700_000_000_000).unwrap();
    let env: serde_json::Value = serde_json::from_str(&envelope_json).unwrap();
    assert_eq!(env["format"], "musedesk-e2ee-v1");
    assert_eq!(env["kdf"], "scrypt");
    assert_eq!(env["alg"], "aes-256-gcm");
    assert_eq!(env["updatedAt"], 1_700_000_000_000u64);
    // 16-byte salt, 12-byte iv, 16-byte tag -> 24 / 16 / 24 base64 chars
    assert_eq!(env["salt"].as_str().unwrap().len(), 24);
    assert_eq!(env["iv"].as_str().unwrap().len(), 16);
    assert_eq!(env["tag"].as_str().unwrap().len(), 24);
    assert!(!envelope_json.contains("accounts")); // ciphertext only

    // passphrase is trimmed on both sides
    let out = decrypt_sync_payload(&envelope_json, "s3cret pass").unwrap();
    assert_eq!(out, plaintext);
    assert!(decrypt_sync_payload(&envelope_json, "wrong pass").is_err());
    assert!(decrypt_sync_payload(&envelope_json, "   ").is_err());

    // tampered ciphertext must fail authentication
    let mut tampered: serde_json::Value = serde_json::from_str(&envelope_json).unwrap();
    let ct = tampered["ciphertext"].as_str().unwrap().to_string();
    // flip the first character deterministically (never a no-op, whatever the random ciphertext is)
    let flipped = if ct.starts_with('A') {
        format!("B{}", &ct[1..])
    } else {
        format!("A{}", &ct[1..])
    };
    assert_ne!(flipped, ct);
    tampered["ciphertext"] = serde_json::Value::String(flipped);
    assert!(decrypt_sync_payload(&tampered.to_string(), "s3cret pass").is_err());

    // wrong envelope header is rejected
    let mut bad_header: serde_json::Value = serde_json::from_str(&envelope_json).unwrap();
    bad_header["format"] = serde_json::Value::String("other-v1".into());
    assert!(decrypt_sync_payload(&bad_header.to_string(), "s3cret pass").is_err());
}

#[test]
fn encrypt_uses_fresh_salt_and_iv_each_time() {
    let a = encrypt_sync_payload("{}", "pw", 1).unwrap();
    let b = encrypt_sync_payload("{}", "pw", 1).unwrap();
    let av: serde_json::Value = serde_json::from_str(&a).unwrap();
    let bv: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_ne!(av["salt"], bv["salt"]);
    assert_ne!(av["iv"], bv["iv"]);
    assert_eq!(decrypt_sync_payload(&a, "pw").unwrap(), "{}");
    assert_eq!(decrypt_sync_payload(&b, "pw").unwrap(), "{}");
}

#[test]
fn decrypts_envelope_produced_by_node_crypto() {
    // Vector generated with Node v22 (same calls as electron/webdavSync.ts):
    //   salt=00112233445566778899aabbccddeeff, iv=00112233445566778899aabb,
    //   scryptSync('pw', salt, 32) -> aes-256-gcm over '{"hello":"世界"}'
    let node_envelope = r#"{
  "format": "musedesk-e2ee-v1",
  "kdf": "scrypt",
  "alg": "aes-256-gcm",
  "salt": "ABEiM0RVZneImaq7zN3u/w==",
  "iv": "ABEiM0RVZneImaq7",
  "tag": "HBzWfPm6Hpoug1AUJ0DFYw==",
  "ciphertext": "A+y8ts4h2MkN0ll2RHS90e6E",
  "updatedAt": 0
}"#;
    assert_eq!(
        decrypt_sync_payload(node_envelope, "pw").unwrap(),
        r#"{"hello":"世界"}"#
    );
}

#[test]
fn extract_portable_settings_keeps_only_portable_keys() {
    let settings = json!({
        "theme": "dark",
        "language": "zh-CN",
        "defaultUrl": "https://muse.ai",
        "windowBounds": { "x": 1 },
        "webdavPassword": "secret",
        "enableMica": true
    });
    let out = extract_portable_settings(settings.as_object().unwrap());
    let keys: BTreeMap<&str, &serde_json::Value> = out.iter().map(|(k, v)| (k.as_str(), v)).collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.contains_key("theme"));
    assert!(keys.contains_key("enableMica"));
    assert!(!keys.contains_key("windowBounds"));
    assert!(!keys.contains_key("webdavPassword"));
}
