//! Node palette catalog: what the canvas editor is allowed to create.
//!
//! Single source of truth for node labels, ports (mirrors `domain::node_ports`), default
//! config and whether the executor can actually run the kind today. The desktop UI fetches
//! this through the `graph_catalog` command instead of hard-coding a port table in JS.

use crate::domain::{node_ports, NodeKind, PortType};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortInfo {
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeKindInfo {
    pub kind: String,
    pub label: String,
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
    /// `true` when `Executor` can run this kind today: pure nodes, BotChat, BotPool, the merge
    /// nodes, branch/transform, and HumanGate (reducer-driven).
    pub executable: bool,
    pub default_config: Value,
}

/// Kinds the executor (or the reducer, for `HumanGate`) actually handles today.
/// P7: every kind in the palette has an execution path — pure nodes, BotChat, BotPool, the merge
/// nodes (keyword or `judgeBotId`), branch/transform, `input_file` / `loop_map` /
/// `trigger_schedule`, `subgraph`, and `HumanGate` (reducer-driven).
pub fn is_executable(kind: NodeKind) -> bool {
    NodeKind::ALL.contains(&kind)
}

fn label(kind: NodeKind) -> &'static str {
    use NodeKind::*;
    match kind {
        InputText => "任务输入",
        InputFile => "文件输入",
        BotChat => "Bot 对话",
        BotPool => "Bot 池（扇出）",
        GroupChat => "Bot 群聊（圆桌）",
        VideoGenerate => "视频生成（站点任务）",
        VideoCompose => "视频合成（ffmpeg）",
        MergeConcat => "合并·拼接",
        MergeVote => "合并·投票",
        MergeJudge => "合并·评审",
        BranchIf => "条件分支",
        LoopMap => "循环展开",
        HumanGate => "人工闸门",
        Transform => "转换",
        OutputFile => "产出文件",
        TriggerSchedule => "定时触发",
        Subgraph => "子图",
    }
}

fn default_config(kind: NodeKind) -> Value {
    use NodeKind::*;
    match kind {
        InputText => json!({ "text": "" }),
        InputFile => json!({ "path": "" }),
        BotChat => json!({ "botId": "" }),
        BotPool => json!({ "botIds": [] }),
        // P8.35: every key the executor reads has a default here so the inspector's typed fields
        // and a hand-written config agree. `mode`: round_robin | lead | auto.
        // rev67w11: `allBots: true` = every enabled Bot is a member (the UI turns it on for new
        // group nodes); lead / decider / reviewer left empty fall back to the members' Bot roles.
        GroupChat => json!({
            "allBots": false,
            "botIds": [],
            "mode": "round_robin",
            "leadBotId": "",
            "deciderBotId": "",
            "reviewerBotId": "",
            "reworkFrom": "",
            "maxReworks": 3,
            "maxTurns": 12,
            "delegateBotIds": [],
        }),
        // P8.36: video_generate — every key the executor reads has a default here.
        // `durationSec` ∈ {5,6,8,10}; `aspect` ∈ {"9:16","16:9"}; `pollMs` default 3 s;
        // `timeoutSec` total budget from submit; `busyRetries` over-load retries.
        VideoGenerate => json!({
            "botId": "",
            "model": "",
            "durationSec": 8,
            "aspect": "9:16",
            "prompt": "",
            "timeoutSec": 600,
            "pollMs": 3000,
            "busyRetries": 3,
            "maxRefImages": 3,
        }),
        // P8.36: video_compose — `height` + `aspect` fix the output canvas; `fit` is
        // contain (letterbox, default) or cover (crop). Never a bare stretch.
        // rev64: `timeoutSec` is the wall-clock cap for the ffmpeg child (kill at the cap).
        VideoCompose => json!({
            "aspect": "9:16",
            "height": 1920,
            "fps": 30,
            "fit": "contain",
            "ffmpegPath": "",
            "timeoutSec": 120,
        }),
        MergeConcat => json!({}),
        MergeVote => json!({}),
        MergeJudge => json!({ "criteria": "" }),
        BranchIf => json!({ "field": "", "equals": "" }),
        LoopMap => json!({ "maxItems": 10 }),
        HumanGate => json!({}),
        Transform => json!({ "template": "" }),
        OutputFile => json!({}),
        TriggerSchedule => json!({ "cron": "" }),
        Subgraph => json!({ "projectId": "" }),
    }
}

fn port_list(ports: &[(&str, PortType)]) -> Vec<PortInfo> {
    ports
        .iter()
        .map(|(name, ty)| PortInfo {
            name: (*name).to_string(),
            ty: ty.as_str().to_string(),
        })
        .collect()
}

pub fn kind_info(kind: NodeKind) -> NodeKindInfo {
    let (ins, outs) = node_ports(kind);
    NodeKindInfo {
        kind: kind.as_str().to_string(),
        label: label(kind).to_string(),
        inputs: port_list(ins),
        outputs: port_list(outs),
        executable: is_executable(kind),
        default_config: default_config(kind),
    }
}

/// All node kinds in palette order.
pub fn node_catalog() -> Vec<NodeKindInfo> {
    NodeKind::ALL.iter().map(|k| kind_info(*k)).collect()
}
