//! Site predicates ported from `electron/profileSync.ts` (`isMuseHost`).

/// True for muse.ai / museai.cc / musedam.cc and their subdomains (mirrors `isMuseHost`).
///
/// Debug builds also honour `MUSEDESK_TEST_MUSE_HOSTS` (comma-separated `host[:port]` entries,
/// e.g. `127.0.0.1:8799`): those origins count as muse hosts so the muse-only paths (side chat,
/// post-send stamp pass, the 30 s stall resend) can be exercised against the local mock page.
/// Release builds ignore the variable.
pub fn is_muse_host(raw_url: &str) -> bool {
    #[cfg(debug_assertions)]
    let extra = test_muse_hosts();
    #[cfg(not(debug_assertions))]
    let extra: Vec<String> = Vec::new();
    is_muse_host_with(raw_url, &extra)
}

fn is_muse_host_with(raw_url: &str, extra: &[String]) -> bool {
    if !raw_url.starts_with("http") {
        return false;
    }
    match url::Url::parse(raw_url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
            if host == "muse.ai"
                || host.ends_with(".muse.ai")
                || host == "museai.cc"
                || host.ends_with(".museai.cc")
                || host == "musedam.cc"
                || host.ends_with(".musedam.cc")
            {
                return true;
            }
            // the override matches the authority exactly (`host:port`, or bare `host` when the URL
            // has no explicit port), so a test origin never drags other mock ports along
            let authority = match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            };
            extra.iter().any(|entry| entry == &authority)
        }
        Err(_) => {
            let lower = raw_url.to_ascii_lowercase();
            lower.contains("muse.ai") || lower.contains("museai.cc") || lower.contains("musedam.cc")
        }
    }
}

#[cfg(debug_assertions)]
fn test_muse_hosts() -> Vec<String> {
    std::env::var("MUSEDESK_TEST_MUSE_HOSTS")
        .map(|value| {
            value
                .split(',')
                .map(|entry| entry.trim().to_ascii_lowercase())
                .filter(|entry| !entry.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_override_matches_only_the_listed_authority() {
        let extra = vec!["127.0.0.1:8799".to_string()];
        assert!(is_muse_host_with("http://127.0.0.1:8799/chat?tag=NOREPLY&noreply=1", &extra));
        assert!(!is_muse_host_with("http://127.0.0.1:8765/chat?tag=A", &extra), "other mock ports stay mock");
        assert!(!is_muse_host_with("http://127.0.0.1:8799/chat", &[]), "no override, no muse");
        assert!(is_muse_host_with("https://muse.ai/chat", &[]), "real muse hosts unaffected");
        assert!(is_muse_host_with("https://app.muse.ai/chat", &[]));
        assert!(!is_muse_host_with("http://", &extra), "an unparsable url stays false");
        assert!(!is_muse_host_with("not-a-url muse.ai", &extra), "non-http stays false");
        assert!(is_muse_host_with("http://127.0.0.1:8799/chat", &["127.0.0.1:8799".into(), "x".into()]));
    }
}
