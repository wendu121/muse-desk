use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContractStatus {
    Done,
    NeedsInput,
    Blocked,
    Unknown,
}

/// Parsed `## ARTIFACT` block appended by a bot at the end of its reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutputContract {
    pub status: ContractStatus,
    pub files: Vec<String>,
    pub diff: Option<String>,
    /// Text before the `## ARTIFACT` marker.
    pub body: String,
    pub raw: String,
}

const MARKER: &str = "## ARTIFACT";
/// The same heading after a Markdown renderer flattened it: muse.ai renders `## ARTIFACT` to
/// `<h2>ARTIFACT</h2>`, and the webview extractor reads `innerText`, which drops the `## ` prefix
/// (and the `- ` bullets). Real-site replies therefore carry a bare `ARTIFACT` line.
const RENDERED_MARKER: &str = "ARTIFACT";

/// Parses the trailing output contract. Missing contract -> `status = Unknown`,
/// `body = whole text`, no files, no diff.
pub fn parse_output_contract(text: &str) -> OutputContract {
    let marker = find_marker(text);
    let (body, block) = match marker {
        Some((start, after)) => (text[..start].trim().to_string(), &text[after..]),
        None => (text.trim().to_string(), ""),
    };
    let status = parse_status(block);
    let files = parse_files(block);
    let diff = parse_diff(block).or_else(|| parse_diff(text));
    OutputContract {
        status,
        files,
        diff,
        body,
        raw: text.to_string(),
    }
}

fn find_marker(text: &str) -> Option<(usize, usize)> {
    if let Some(m) = marker_lines(text, MARKER).into_iter().next() {
        return Some(m);
    }
    // Rendered replies have no `## `: take the last bare `ARTIFACT` line whose block actually
    // carries `status:` / `files:` so a body heading that happens to read `ARTIFACT` (or a
    // trailing word on the last line) is not mistaken for the contract.
    marker_lines(text, RENDERED_MARKER)
        .into_iter()
        .rev()
        .find(|(_, after)| has_contract_fields(&text[*after..]))
}

fn marker_lines(text: &str, marker: &str) -> Vec<(usize, usize)> {
    let mut hits = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if line.trim().eq_ignore_ascii_case(marker) {
            hits.push((offset, offset + line.len()));
        }
        offset += line.len();
    }
    hits
}

fn has_contract_fields(block: &str) -> bool {
    block.lines().any(|line| {
        let l = line.trim().trim_start_matches('-').trim();
        l.starts_with("status:")
            || l.starts_with("Status:")
            || l.starts_with("files:")
            || l.starts_with("Files:")
    })
}

fn parse_status(block: &str) -> ContractStatus {
    for line in block.lines() {
        let l = line.trim().trim_start_matches('-').trim();
        let rest = l
            .strip_prefix("status:")
            .or_else(|| l.strip_prefix("Status:"));
        if let Some(v) = rest {
            let v = v.trim().to_ascii_uppercase();
            if v.starts_with("NEEDS_INPUT") || v.starts_with("NEEDS INPUT") {
                return ContractStatus::NeedsInput;
            }
            if v.starts_with("BLOCKED") {
                return ContractStatus::Blocked;
            }
            if v.starts_with("DONE") {
                return ContractStatus::Done;
            }
        }
    }
    let up = block.to_ascii_uppercase();
    if up.contains("NEEDS_INPUT") {
        ContractStatus::NeedsInput
    } else if up.contains("BLOCKED") {
        ContractStatus::Blocked
    } else if up.contains("DONE") {
        ContractStatus::Done
    } else {
        ContractStatus::Unknown
    }
}

fn parse_files(block: &str) -> Vec<String> {
    for line in block.lines() {
        let l = line.trim().trim_start_matches('-').trim();
        if let Some(rest) = l
            .strip_prefix("files:")
            .or_else(|| l.strip_prefix("Files:"))
        {
            return rest
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "-" && *s != "none")
                .map(|s| s.to_string())
                .collect();
        }
    }
    Vec::new()
}

fn parse_diff(text: &str) -> Option<String> {
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        if l.trim_start().starts_with("```diff") {
            let mut buf = String::new();
            for l2 in lines.by_ref() {
                if l2.trim() == "```" {
                    break;
                }
                buf.push_str(l2);
                buf.push('\n');
            }
            let trimmed = buf.trim_end().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}
