pub const MAX_SUMMARY_CHARS: usize = 2000;
pub const MAX_ARTIFACT_CHARS: usize = 4000;
pub const MAX_MEMORY_CHARS: usize = 1000;

/// Char-boundary safe truncation with a visible marker.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}…(truncated)")
}

pub const OUTPUT_CONTRACT_HINT: &str = "\
# 输出契约（必须遵守）
回复正文之后，另起一行附上：

## ARTIFACT
- status: DONE | NEEDS_INPUT | BLOCKED
- files: 你改动或产出的文件路径（逗号分隔，没有就写 -）

如有代码改动，在 ARTIFACT 块里再给一个 ```diff 代码块（unified diff）。";

pub struct PromptCtx<'a> {
    pub role_card: &'a str,
    pub output_format: &'a str,
    pub private_memory: &'a str,
    pub brief: &'a str,
    pub rolling_summary: &'a str,
    pub artifacts: &'a [String],
    pub task_title: &'a str,
    pub task_brief: &'a str,
}

/// Assembles the dispatch prompt sent to one bot. Every dispatch starts a fresh chat.
pub fn assemble_prompt(ctx: &PromptCtx) -> String {
    let mut out = String::new();

    out.push_str("# 你的角色\n");
    out.push_str(ctx.role_card.trim());
    out.push('\n');

    let memory = ctx.private_memory.trim();
    if !memory.is_empty() {
        out.push_str("\n# 私有记忆\n");
        out.push_str(&truncate_chars(memory, MAX_MEMORY_CHARS));
        out.push('\n');
    }

    out.push_str("\n# 项目背景\n");
    out.push_str(ctx.brief.trim());
    out.push('\n');

    out.push_str("\n# 当前进展（自动汇总）\n");
    let summary = ctx.rolling_summary.trim();
    if summary.is_empty() {
        out.push_str("（无）\n");
    } else {
        out.push_str(&truncate_chars(summary, MAX_SUMMARY_CHARS));
        out.push('\n');
    }

    out.push_str("\n# 上游产出\n");
    if ctx.artifacts.is_empty() {
        out.push_str("（无）\n");
    } else {
        for (i, a) in ctx.artifacts.iter().enumerate() {
            out.push_str(&format!("## 产出 {}\n", i + 1));
            out.push_str(&truncate_chars(a.trim(), MAX_ARTIFACT_CHARS));
            out.push_str("\n\n");
        }
    }

    out.push_str("# 本次任务\n");
    out.push_str(&format!("标题：{}\n", ctx.task_title.trim()));
    out.push_str(&format!("说明：{}\n", ctx.task_brief.trim()));

    out.push_str("\n# 输出要求\n");
    let fmt = ctx.output_format.trim();
    if fmt.is_empty() {
        out.push_str("直接给结果，Markdown，不要客套。\n");
    } else {
        out.push_str(fmt);
        out.push('\n');
    }

    out.push('\n');
    out.push_str(OUTPUT_CONTRACT_HINT);
    out.push('\n');

    out
}
