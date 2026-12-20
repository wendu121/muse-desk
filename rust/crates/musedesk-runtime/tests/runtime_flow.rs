use musedesk_runtime::account::*;
use musedesk_runtime::accounts_store::*;
use musedesk_runtime::hibernate::{choose_victims, hibernate_group_targets};
use musedesk_runtime::view_spec::*;
use std::collections::{BTreeMap, BTreeSet};

fn draft(name: &str, url: &str) -> AccountDraft {
    AccountDraft {
        name: name.into(),
        url: url.into(),
        ..Default::default()
    }
}

fn book_with(accounts: &[(&str, bool)]) -> (AccountBook, Vec<Account>) {
    let mut book = AccountBook::default();
    let mut out = Vec::new();
    for (i, (id, pinned)) in accounts.iter().enumerate() {
        let mut a = Account {
            id: (*id).to_string(),
            name: (*id).to_string(),
            url: "https://muse.ai".to_string(),
            color: "sage".into(),
            note: String::new(),
            group: None,
            pinned: *pinned,
            proxy_url: String::new(),
            user_agent_mode: UserAgentMode::Auto,
            custom_user_agent: String::new(),
            zoom_factor: 1.0,
            muted: false,
            created_at: i as i64,
        };
        a.id = (*id).to_string();
        out.push(a.clone());
        book.accounts.push(a);
    }
    (book, out)
}

// ---------------------------------------------------------------------------
// Account model
// ---------------------------------------------------------------------------

#[test]
fn normalize_url_prefixes_https_and_rejects_bad_schemes() {
    assert_eq!(normalize_url(" muse.ai ").unwrap(), "https://muse.ai");
    assert_eq!(normalize_url("http://localhost:3000").unwrap(), "http://localhost:3000");
    assert!(normalize_url("ftp://example.com").is_err());
    assert!(normalize_url("   ").is_err());
}

#[test]
fn create_account_applies_defaults_and_validates() {
    let mut book = AccountBook::default();
    let acc = create_account(&mut book, draft("阿墨", "muse.ai"), 1000).unwrap();
    assert_eq!(acc.url, "https://muse.ai");
    assert_eq!(acc.name, "阿墨");
    assert_eq!(acc.color, "sage");
    assert_eq!(acc.user_agent_mode, UserAgentMode::Auto);
    assert_eq!(acc.zoom_factor, 1.0);
    assert!(!acc.id.is_empty());
    assert_eq!(book.accounts.len(), 1);

    // empty name falls back to the normalized url
    let acc2 = create_account(&mut book, draft("", "https://kimi.moonshot.cn"), 1001).unwrap();
    assert_eq!(acc2.name, "https://kimi.moonshot.cn");

    // bad proxy is rejected at creation
    let mut bad = draft("x", "https://a.com");
    bad.proxy_url = Some("ftp://127.0.0.1:21".into());
    assert!(create_account(&mut book, bad, 1002).is_err());
    assert_eq!(book.accounts.len(), 2);
}

#[test]
fn account_ids_are_unique() {
    let mut book = AccountBook::default();
    let a = create_account(&mut book, draft("a", "https://a.com"), 1000).unwrap();
    let b = create_account(&mut book, draft("b", "https://b.com"), 1000).unwrap();
    assert_ne!(a.id, b.id);
}

#[test]
fn patch_updates_and_validates() {
    let mut book = AccountBook::default();
    let acc = create_account(&mut book, draft("old", "https://a.com"), 1).unwrap();

    let updated = update_account(
        &mut book,
        &acc.id,
        AccountPatch {
            name: Some("new".into()),
            url: Some("b.com".into()),
            pinned: Some(true),
            user_agent_mode: Some(UserAgentMode::Chrome),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(updated.name, "new");
    assert_eq!(updated.url, "https://b.com");
    assert!(updated.pinned);
    assert_eq!(updated.user_agent_mode, UserAgentMode::Chrome);

    // invalid url rejected, original value kept
    let err = update_account(
        &mut book,
        &acc.id,
        AccountPatch {
            url: Some("ftp://x".into()),
            ..Default::default()
        },
    );
    assert!(err.is_err());
    assert_eq!(book.accounts[0].url, "https://b.com");

    // unknown id
    assert!(update_account(&mut book, "nope", AccountPatch::default()).is_err());
}

#[test]
fn original_account_settings_survive_create_and_patch() {
    let mut book = AccountBook::default();
    let mut d = draft("阿墨", "muse.ai");
    d.color = Some(" rose ".into());
    d.note = Some("主号".into());
    d.group = Some(" 工作 ".into());
    d.pinned = Some(true);
    d.muted = Some(true);
    d.zoom_factor = Some(1.25);
    let acc = create_account(&mut book, d, 100).unwrap();
    assert_eq!(acc.color, "rose");
    assert_eq!(acc.note, "主号");
    assert_eq!(acc.group.as_deref(), Some("工作"));
    assert!(acc.pinned && acc.muted);
    assert_eq!(acc.zoom_factor, 1.25);

    let up = update_account(
        &mut book,
        &acc.id,
        AccountPatch {
            color: Some("sky".into()),
            zoom_factor: Some(0.8),
            muted: Some(false),
            group: Some("  ".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(up.color, "sky");
    assert_eq!(up.zoom_factor, 0.8);
    assert!(!up.muted);
    assert_eq!(up.group, None);

    // unknown color / out-of-range zoom are rejected and leave the stored account untouched
    assert!(update_account(
        &mut book,
        &acc.id,
        AccountPatch { color: Some("neon".into()), ..Default::default() }
    )
    .is_err());
    assert!(update_account(
        &mut book,
        &acc.id,
        AccountPatch { zoom_factor: Some(9.0), ..Default::default() }
    )
    .is_err());
    assert_eq!(book.accounts[0].color, "sky");
    assert_eq!(book.accounts[0].zoom_factor, 0.8);
}

#[test]
fn delete_clears_active_pointer() {
    let mut book = AccountBook::default();
    let acc = create_account(&mut book, draft("a", "https://a.com"), 1).unwrap();
    book.settings.active_account_id = Some(acc.id.clone());
    assert!(delete_account(&mut book, &acc.id));
    assert!(book.accounts.is_empty());
    assert_eq!(book.settings.active_account_id, None);
    assert!(!delete_account(&mut book, &acc.id));
}

#[test]
fn store_roundtrip() {
    let dir = std::env::temp_dir().join(format!("musedesk-runtime-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("accounts.json");
    let store = AccountStore::new(&path);

    // missing file -> default book
    let empty = store.load().unwrap();
    assert_eq!(empty, AccountBook::default());

    let mut book = AccountBook::default();
    create_account(&mut book, draft("阿墨", "muse.ai"), 1).unwrap();
    book.settings.active_account_id = Some(book.accounts[0].id.clone());
    store.save(&book).unwrap();

    let loaded = store.load().unwrap();
    assert_eq!(loaded, book);

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// View spec / isolation
// ---------------------------------------------------------------------------

#[test]
fn view_specs_isolate_each_account() {
    let app_data = std::path::PathBuf::from("C:/data/musedesk");
    let mut book = AccountBook::default();
    let a = create_account(&mut book, draft("a", "https://muse.ai"), 1).unwrap();
    let mut d = draft("b", "https://gemini.google.com");
    d.user_agent_mode = Some(UserAgentMode::Chrome);
    d.proxy_url = Some("http://127.0.0.1:10808".into());
    let b = create_account(&mut book, d, 2).unwrap();

    let sa = view_spec(&a, &app_data).unwrap();
    let sb = view_spec(&b, &app_data).unwrap();

    assert_ne!(sa.label, sb.label);
    assert_ne!(sa.data_dir, sb.data_dir);
    assert_eq!(sa.data_dir, app_data.join("accounts").join(&a.id));
    assert_eq!(sa.user_agent, None);
    assert_eq!(sb.user_agent.as_deref(), Some(CHROME_UA));
    assert_eq!(sb.proxy_url.as_deref(), Some("http://127.0.0.1:10808"));
    assert_eq!(sa.proxy_url, None);
    assert_eq!(sa.url, "https://muse.ai");
}

#[test]
fn user_agent_and_proxy_resolution() {
    assert_eq!(resolve_user_agent(UserAgentMode::Auto, "whatever"), None);
    assert_eq!(
        resolve_user_agent(UserAgentMode::Firefox, ""),
        Some(FIREFOX_UA.to_string())
    );
    assert_eq!(resolve_user_agent(UserAgentMode::Custom, "  "), None);
    assert_eq!(
        resolve_user_agent(UserAgentMode::Custom, "MyUA/1.0"),
        Some("MyUA/1.0".to_string())
    );

    assert_eq!(resolve_proxy("").unwrap(), None);
    assert_eq!(
        resolve_proxy("socks5://127.0.0.1:7890").unwrap().as_deref(),
        Some("socks5://127.0.0.1:7890")
    );
    assert!(resolve_proxy("https://127.0.0.1:443").is_err());
}

#[test]
fn stage_rect_conversion_handles_scale_factor() {
    let stage = LogicalRect::new(240.0, 48.0, 1000.0, 700.0);
    let r = stage_screen_rect((200, 100), 2.0, stage);
    assert_eq!(r, LogicalRect::new(340.0, 98.0, 1000.0, 700.0));

    let r1 = stage_screen_rect((200, 100), 1.0, stage);
    assert_eq!(r1, LogicalRect::new(440.0, 148.0, 1000.0, 700.0));

    // degenerate scale factor falls back to 1.0
    let r0 = stage_screen_rect((100, 50), 0.0, stage);
    assert_eq!(r0, LogicalRect::new(340.0, 98.0, 1000.0, 700.0));
}

// ---------------------------------------------------------------------------
// Hibernation policy
// ---------------------------------------------------------------------------

#[test]
fn hibernation_picks_lru_skipping_pinned_and_active() {
    let (book, accounts) = book_with(&[("a", false), ("b", true), ("c", false), ("d", false)]);
    let mut last_active = BTreeMap::new();
    last_active.insert("a".to_string(), 100);
    last_active.insert("b".to_string(), 50);
    last_active.insert("c".to_string(), 300);
    last_active.insert("d".to_string(), 200);
    let live: Vec<String> = book.accounts.iter().map(|a| a.id.clone()).collect();

    // max 2 -> 2 victims: among non-pinned non-active (a, c, d) oldest is a(100) then d(200)
    let victims = choose_victims(&accounts, &last_active, &live, Some("c"), 2);
    assert_eq!(victims, vec!["a".to_string(), "d".to_string()]);

    // pinned "b" and active "c" are never victims; only a and d remain eligible
    let victims = choose_victims(&accounts, &last_active, &live, Some("c"), 1);
    assert!(!victims.contains(&"b".to_string()));
    assert_eq!(victims.len(), 2);
    assert!(victims.contains(&"a".to_string()) && victims.contains(&"d".to_string()));
    assert!(!victims.contains(&"c".to_string()));

    // within limit -> nothing
    assert!(choose_victims(&accounts, &last_active, &live, Some("c"), 4).is_empty());

    // active never picked
    let victims = choose_victims(&accounts, &last_active, &live, Some("a"), 3);
    assert_eq!(victims.len(), 1);
    assert!(!victims.contains(&"a".to_string()));
}


// ---------------------------------------------------------------------------
// Sidebar order + group hibernate (P8.32)
// ---------------------------------------------------------------------------

#[test]
fn reorder_accounts_follows_order_and_appends_unlisted() {
    let (mut book, _) = book_with(&[("a", false), ("b", false), ("c", false)]);
    let ids = |book: &AccountBook| -> Vec<String> {
        book.accounts.iter().map(|a| a.id.clone()).collect()
    };

    reorder_accounts(&mut book, &["c".to_string(), "a".to_string()]);
    assert_eq!(ids(&book), vec!["c", "a", "b"]);

    // unknown + repeated ids are ignored, unlisted accounts keep their relative order
    reorder_accounts(&mut book, &["ghost".into(), "c".into(), "c".into()]);
    assert_eq!(ids(&book), vec!["c", "a", "b"]);

    // an empty order leaves the book unchanged
    reorder_accounts(&mut book, &[]);
    assert_eq!(ids(&book), vec!["c", "a", "b"]);
}

#[test]
fn hibernate_group_targets_only_same_group_unpinned_non_active() {
    let (mut book, _) = book_with(&[
        ("a", false),
        ("b", false),
        ("c", false),
        ("d", false),
        ("e", false),
        ("f", false),
    ]);
    book.accounts[0].group = Some("work".to_string()); // active
    book.accounts[1].group = Some(" work ".to_string()); // already hibernated
    book.accounts[2].group = Some("work".to_string());
    book.accounts[2].pinned = true;
    book.accounts[3].group = Some("personal".to_string());
    book.accounts[4].group = None; // ungrouped
    book.accounts[5].group = Some("work".to_string());
    let mut hibernated = BTreeSet::new();
    hibernated.insert("b".to_string());

    let victims = hibernate_group_targets(&book.accounts, &hibernated, Some("a"), " work ");
    assert_eq!(victims, vec!["f".to_string()]);

    let ungrouped = hibernate_group_targets(&book.accounts, &hibernated, Some("a"), "");
    assert_eq!(ungrouped, vec!["e".to_string()]);

    let personal = hibernate_group_targets(&book.accounts, &hibernated, Some("a"), "personal");
    assert_eq!(personal, vec!["d".to_string()]);

    assert!(hibernate_group_targets(&book.accounts, &hibernated, Some("a"), "ghost").is_empty());
}
