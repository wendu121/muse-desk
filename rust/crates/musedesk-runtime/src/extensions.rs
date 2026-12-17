//! Port of `electron/extensions.ts` — the shared Skills / MCP hub: the audit prompt, the parser
//! that turns an account's audit reply into extension drafts, and the two sync prompts
//! (single extension and batch).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl Lang {
    /// Accepts `en-US` / `en` → `EnUs`, everything else → `ZhCn` (mirrors `ResolvedLanguage`).
    pub fn from_tag(tag: &str) -> Self {
        let t = tag.trim().to_ascii_lowercase();
        if t == "en-us" || t == "en" {
            Lang::EnUs
        } else {
            Lang::ZhCn
        }
    }

    pub fn is_en(self) -> bool {
        matches!(self, Lang::EnUs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionKind {
    Skill,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpTransport {
    StreamableHttp,
    Sse,
    Stdio,
}

impl McpTransport {
    fn parse(v: Option<&Value>) -> Option<Self> {
        match v.and_then(Value::as_str) {
            Some("streamable-http") => Some(McpTransport::StreamableHttp),
            Some("sse") => Some(McpTransport::Sse),
            Some("stdio") => Some(McpTransport::Stdio),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            McpTransport::Sse => "remote SSE",
            _ => "remote streamable HTTP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpAuth {
    OAuth,
    ApiKey,
    None,
}

impl McpAuth {
    fn parse(v: Option<&Value>) -> Option<Self> {
        match v.and_then(Value::as_str) {
            Some("oauth") => Some(McpAuth::OAuth),
            Some("api-key") => Some(McpAuth::ApiKey),
            Some("none") => Some(McpAuth::None),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            McpAuth::ApiKey => "API Key / Bearer Token",
            McpAuth::None => "None",
            McpAuth::OAuth => "OAuth",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedExtension {
    #[serde(default)]
    pub id: String,
    pub kind: ExtensionKind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_transport: Option<McpTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_auth: Option<McpAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_content: Option<String>,
    #[serde(default)]
    pub installed_account_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_account_id: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// Result of `parse_audit_reply` — same fields as `SharedExtension` minus id / timestamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedExtensionDraft {
    pub kind: ExtensionKind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_transport: Option<McpTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_auth: Option<McpAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_content: Option<String>,
    #[serde(default)]
    pub installed_account_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_account_id: Option<String>,
}

pub fn get_audit_extensions_prompt(lang: Lang) -> String {
    if lang.is_en() {
        [
            "Please list all custom tools, Skills (SKILL.md workflows), and Custom Connectors / MCP servers currently installed or configured in your account environment (exclude default built-in platform features, and NEVER output any API keys, tokens, cookies, passwords, or secrets).",
            "Respond strictly with a single ```json code block containing a JSON array (no extra prose), formatted as:",
            "```json",
            "[",
            "  {",
            "    \"kind\": \"skill\",",
            "    \"name\": \"Skill Name\",",
            "    \"description\": \"One-sentence summary\",",
            "    \"skillContent\": \"Full SKILL.md or core step-by-step instructions\"",
            "  },",
            "  {",
            "    \"kind\": \"mcp\",",
            "    \"name\": \"MCP or Connector Name\",",
            "    \"description\": \"One-sentence summary\",",
            "    \"mcpUrl\": \"https://... for remote servers; omit for local VM tools\",",
            "    \"mcpTransport\": \"streamable-http | sse | stdio\",",
            "    \"mcpAuth\": \"oauth\"",
            "  }",
            "]",
            "```",
            "If no custom Skills or MCPs are installed, output an empty array `[]`.",
        ]
        .join("\n")
    } else {
        [
            "请盘点你当前账号环境下已经安装或配置的所有自定义工具、Skill（技能文档）以及自定义 Connector / MCP 服务（不要包含官方自带默认能力，也绝不要输出任何 API Key、Token、Cookie、密码等敏感凭证）。",
            "请严格仅用一个 ```json 代码块输出 JSON 数组（不要有多余说明），每一项格式如下：",
            "```json",
            "[",
            "  {",
            "    \"kind\": \"skill\",",
            "    \"name\": \"技能名称\",",
            "    \"description\": \"一句话用途说明\",",
            "    \"skillContent\": \"完整的 SKILL.md 或核心指令步骤（若无详细文本可填简要流程）\"",
            "  },",
            "  {",
            "    \"kind\": \"mcp\",",
            "    \"name\": \"MCP 或 Connector 名称\",",
            "    \"description\": \"一句话用途说明\",",
            "    \"mcpUrl\": \"远程服务填 https://...，本地 VM 安装的工具留空\",",
            "    \"mcpTransport\": \"streamable-http | sse | stdio\",",
            "    \"mcpCommand\": \"若为 stdio/本地工具可填安装或启动命令（如 npx / 二进制路径），远程留空\",",
            "    \"mcpAuth\": \"oauth\"",
            "  }",
            "]",
            "```",
            "如果当前没有安装任何自定义 Skill 或 MCP，请输出空数组 `[]`。",
        ]
        .join("\n")
    }
}

/// Extracts the JSON payload from a reply: a fenced ```json block if present, otherwise the
/// first `[` … last `]` slice. Returns `None` when neither yields anything.
pub fn extract_json_candidate(reply_text: &str) -> Option<String> {
    let trimmed = reply_text.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(open) = trimmed.find("```") {
        let rest = &trimmed[open + 3..];
        if let Some(close) = rest.find("```") {
            let inner = rest[..close].trim_start();
            // strip an optional language tag on the fence line (`json`)
            let inner = if let Some(stripped) = inner.strip_prefix("json") {
                stripped.trim_start()
            } else {
                inner
            };
            let candidate = inner.trim();
            if !candidate.is_empty() {
                return Some(candidate.to_string());
            }
        }
    }

    let start = trimmed.find('[')?;
    let end = trimmed.rfind(']')?;
    if end > start {
        Some(trimmed[start..=end].to_string())
    } else {
        None
    }
}

/// Parses an account's audit reply into extension drafts (mirrors `parseAuditReply`).
pub fn parse_audit_reply(reply_text: &str, account_id: &str) -> Vec<SharedExtensionDraft> {
    let Some(candidate) = extract_json_candidate(reply_text) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&candidate) else {
        return Vec::new();
    };
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };

    let mut results = Vec::new();
    for raw in items {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let kind = match obj.get("kind").and_then(Value::as_str) {
            Some("mcp") => ExtensionKind::Mcp,
            Some("skill") => ExtensionKind::Skill,
            _ => continue,
        };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let mcp_url = if kind == ExtensionKind::Mcp {
            obj.get("mcpUrl")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let mcp_transport = if kind == ExtensionKind::Mcp {
            Some(
                McpTransport::parse(obj.get("mcpTransport")).unwrap_or(if mcp_url.is_some() {
                    McpTransport::StreamableHttp
                } else {
                    McpTransport::Stdio
                }),
            )
        } else {
            None
        };
        let mcp_auth = if kind == ExtensionKind::Mcp {
            Some(
                McpAuth::parse(obj.get("mcpAuth")).unwrap_or(if mcp_url.is_some() {
                    McpAuth::OAuth
                } else {
                    McpAuth::None
                }),
            )
        } else {
            None
        };
        let mcp_command = if kind == ExtensionKind::Mcp {
            obj.get("mcpCommand")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let skill_content = if kind == ExtensionKind::Skill {
            obj.get("skillContent")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string)
        } else {
            None
        };

        results.push(SharedExtensionDraft {
            kind,
            name: name.to_string(),
            description,
            mcp_url,
            mcp_transport,
            mcp_auth,
            mcp_command,
            skill_content,
            installed_account_ids: vec![account_id.to_string()],
            source_account_id: Some(account_id.to_string()),
        });
    }
    results
}

fn skill_body(ext: &SharedExtension) -> String {
    ext.skill_content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("# {}\n\n{}", ext.name, ext.description))
}

/// Prompt that asks one account to install a single extension (mirrors `buildSyncPrompt`).
pub fn build_sync_prompt(ext: &SharedExtension, lang: Lang) -> String {
    let is_en = lang.is_en();

    if ext.kind == ExtensionKind::Mcp {
        if let Some(url) = ext.mcp_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let transport = ext.mcp_transport.unwrap_or(McpTransport::StreamableHttp).label();
            let auth = ext.mcp_auth.unwrap_or(McpAuth::OAuth).label();
            let purpose = if ext.description.is_empty() {
                String::new()
            } else {
                format!("Purpose: {}", ext.description)
            };
            return [
                "Create a Custom Connector for a new remote MCP server, then connect to it:".to_string(),
                format!("Name: {}", ext.name),
                format!("Transport: {transport}"),
                format!("URL: {url}"),
                format!("Auth: {auth}"),
                purpose,
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        }

        if is_en {
            return [
                format!(
                    "Please install and configure the following local / stdio MCP tool in your cloud VM environment: \"{}\"",
                    ext.name
                ),
                if ext.description.is_empty() {
                    String::new()
                } else {
                    format!("Description: {}", ext.description)
                },
                ext.mcp_command
                    .as_deref()
                    .map(|c| format!("Install / Launch command: {c}"))
                    .unwrap_or_default(),
                "Search for or install this tool, register it as an MCP in your environment, and report back once ready.".to_string(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        }

        return [
            format!(
                "请帮我在你当前的云端环境中安装并配置同名本地 / stdio MCP 工具：「{}」",
                ext.name
            ),
            if ext.description.is_empty() {
                String::new()
            } else {
                format!("功能与版本说明：{}", ext.description)
            },
            ext.mcp_command
                .as_deref()
                .map(|c| format!("安装/启动方式参考：{c}"))
                .unwrap_or_default(),
            "请你在当前环境中自动检索或安装该工具并完成 MCP 注册，配置完成后告诉我状态。".to_string(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    }

    if is_en {
        return [
            format!(
                "Please install and save the following custom Skill in your environment: \"{}\"",
                ext.name
            ),
            if ext.description.is_empty() {
                String::new()
            } else {
                format!("Purpose: {}", ext.description)
            },
            "Save the full SKILL.md specification below as a persistent Skill for future conversations:".to_string(),
            "```markdown".to_string(),
            skill_body(ext),
            "```".to_string(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    }

    [
        format!(
            "请帮我在你当前的环境中安装并保存以下自定义技能（Skill）：「{}」",
            ext.name
        ),
        if ext.description.is_empty() {
            String::new()
        } else {
            format!("用途说明：{}", ext.description)
        },
        "请将下面完整的 SKILL.md 规则保存为持久化 Skill，并在后续对话中按此规范触发执行：".to_string(),
        "```markdown".to_string(),
        skill_body(ext),
        "```".to_string(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

/// Prompt that asks one account to install many extensions (mirrors `buildBatchSyncPrompt`).
pub fn build_batch_sync_prompt(extensions: &[SharedExtension], lang: Lang) -> String {
    let is_en = lang.is_en();
    let remote_mcps: Vec<&SharedExtension> = extensions
        .iter()
        .filter(|e| e.kind == ExtensionKind::Mcp && e.mcp_url.as_deref().map(str::trim).is_some_and(|u| !u.is_empty()))
        .collect();
    let local_mcps: Vec<&SharedExtension> = extensions
        .iter()
        .filter(|e| e.kind == ExtensionKind::Mcp && !e.mcp_url.as_deref().map(str::trim).is_some_and(|u| !u.is_empty()))
        .collect();
    let skills: Vec<&SharedExtension> = extensions
        .iter()
        .filter(|e| e.kind == ExtensionKind::Skill)
        .collect();

    let total = remote_mcps.len() + local_mcps.len() + skills.len();
    let mut sections: Vec<String> = vec![if is_en {
        format!(
            "Please batch-install and configure the following {total} extensions in your environment (prompt me if any OAuth sign-in or confirmation is needed):"
        )
    } else {
        format!("请帮我批量在你当前账号环境中安装并配置以下 {total} 项扩展能力（如需 OAuth 授权或确认安装请提示我）：")
    }];

    if !remote_mcps.is_empty() {
        sections.push(String::new());
        sections.push(if is_en {
            format!("### Remote MCP / Custom Connectors ({})", remote_mcps.len())
        } else {
            format!("### 一、远程 MCP / Custom Connectors（共 {} 项）", remote_mcps.len())
        });
        for (i, ext) in remote_mcps.iter().enumerate() {
            let transport = ext.mcp_transport.unwrap_or(McpTransport::StreamableHttp).label();
            let auth = ext.mcp_auth.unwrap_or(McpAuth::OAuth).label();
            sections.push(format!("{}. Name: {}", i + 1, ext.name));
            sections.push(format!("   Transport: {transport}"));
            sections.push(format!("   URL: {}", ext.mcp_url.as_deref().unwrap_or("").trim()));
            sections.push(format!("   Auth: {auth}"));
            if !ext.description.is_empty() {
                sections.push(format!("   Purpose: {}", ext.description));
            }
        }
    }

    if !local_mcps.is_empty() {
        sections.push(String::new());
        sections.push(if is_en {
            format!(
                "### Local / VM Stdio MCP Tools ({} — install & register in your VM)",
                local_mcps.len()
            )
        } else {
            format!(
                "### 本地 / VM 内置 MCP 工具（共 {} 项，请在当前环境内安装并配置好）",
                local_mcps.len()
            )
        });
        for (i, ext) in local_mcps.iter().enumerate() {
            sections.push(format!(
                "{}. {}：{}",
                i + 1,
                if is_en { "Name" } else { "名称" },
                ext.name
            ));
            if !ext.description.is_empty() {
                sections.push(format!(
                    "   {}：{}",
                    if is_en { "Description" } else { "说明" },
                    ext.description
                ));
            }
            if let Some(cmd) = ext.mcp_command.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                sections.push(format!(
                    "   {}：{cmd}",
                    if is_en { "Command" } else { "安装/启动方式" }
                ));
            }
        }
    }

    if !skills.is_empty() {
        sections.push(String::new());
        sections.push(if is_en {
            format!(
                "### Custom Skills ({} — save as persistent Skills)",
                skills.len()
            )
        } else {
            format!("### 自定义 Skills（共 {} 项，请保存为持久化 Skill）", skills.len())
        });
        for (i, ext) in skills.iter().enumerate() {
            sections.push(format!(
                "{}. {}：{}",
                i + 1,
                if is_en { "Skill" } else { "Skill 名称" },
                ext.name
            ));
            if !ext.description.is_empty() {
                sections.push(format!(
                    "   {}：{}",
                    if is_en { "Purpose" } else { "用途说明" },
                    ext.description
                ));
            }
            sections.push("```markdown".to_string());
            sections.push(skill_body(ext));
            sections.push("```".to_string());
        }
    }

    sections.join("\n")
}
