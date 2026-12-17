//! Site predicates ported from `electron/profileSync.ts` (`isMuseHost`).

/// True for muse.ai / museai.cc / musedam.cc and their subdomains (mirrors `isMuseHost`).
pub fn is_muse_host(raw_url: &str) -> bool {
    if !raw_url.starts_with("http") {
        return false;
    }
    match url::Url::parse(raw_url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
            host == "muse.ai"
                || host.ends_with(".muse.ai")
                || host == "museai.cc"
                || host.ends_with(".museai.cc")
                || host == "musedam.cc"
                || host.ends_with(".musedam.cc")
        }
        Err(_) => {
            let lower = raw_url.to_ascii_lowercase();
            lower.contains("muse.ai") || lower.contains("museai.cc") || lower.contains("musedam.cc")
        }
    }
}
