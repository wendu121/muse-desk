// Headless UI smoke test for apps/desktop/ui (P4 workbench).
//
// Runs the real `app.js` + `index.html` in headless Chrome/Edge against a fake
// `window.__TAURI__` backend (no Rust process involved), clicks through the whole flow and
// asserts the DOM. Usage: node rust/scripts/ui_smoke.mjs
//
// What it covers: tab switch (accounts ↔ workbench, accounts_set_visible), bot form →
// create_bot draft, project form → create_project draft, canvas (cards + edges + layering),
// project_start → node states / events / artifacts, artifact preview, card dragging +
// localStorage layout, human gate approve, completion disables start.

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, copyFileSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const uiDir = join(here, "..", "apps", "desktop", "ui");

// Browser discovery: CHROME_PATH / CHROME_BIN override first, then the usual Windows / macOS /
// Linux locations (GitHub runners ship google-chrome on ubuntu-latest).
const BROWSERS = [
  process.env.CHROME_PATH,
  process.env.CHROME_BIN,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
  "/usr/bin/google-chrome",
  "/usr/bin/google-chrome-stable",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
  "/usr/bin/microsoft-edge",
  "/snap/bin/chromium",
].filter(Boolean);
const browser = BROWSERS.find((p) => existsSync(p));
if (!browser) {
  console.error("no Chrome / Edge found (set CHROME_PATH to a Chromium binary)");
  process.exit(2);
}

const FAKE_TAURI = String.raw`
(function () {
  const calls = [];
  window.__calls = calls;
  const listeners = {};
  const db = {
    accounts: [{
      id: "acc-1", name: "阿墨", url: "https://muse.ai", color: "sage", note: "", group: null,
      pinned: false, proxyUrl: "", userAgentMode: "auto", customUserAgent: "", zoomFactor: 1,
      muted: false, createdAt: 1,
    }],
    hibernated: [],
    activeAccountId: null,
    bots: [], projects: [], state: {}, events: {}, artifacts: {}, artifactText: {}, artifactMedia: {}, bigMedia: {},
  };
  let seq = 0;
  window.__db = db;
  // P8.47: the account webview side of the chat tab (theater_* command layer)
  db.theater = {
    convo: [
      { role: "user", text: "你好" },
      { role: "assistant", text: "在的，今天想做什么？" },
    ],
    waits: [], injects: [], extracts: [], newSide: [],
    failExtract: false, delayExtractMs: 0, tagExtract: false, failNewSide: false,
  };

  function graphOf(botId) {
    return {
      nodes: [
        { id: "in", type: "input_text", title: "任务输入", config: { text: "" } },
        { id: "bot", type: "bot_chat", title: "执行", config: { botId: botId } },
        { id: "out", type: "output_file", title: "产出", config: {} },
      ],
      edges: [
        { from: { node: "in", port: "out" }, to: { node: "bot", port: "task" } },
        { from: { node: "bot", port: "out" }, to: { node: "out", port: "content" } },
      ],
    };
  }
  function gateGraph(botId) {
    return {
      nodes: [
        { id: "in", type: "input_text", title: "任务输入", config: { text: "" } },
        { id: "gate", type: "human_gate", title: "人工确认", config: {} },
        { id: "bot", type: "bot_chat", title: "执行", config: { botId: botId } },
        { id: "out", type: "output_file", title: "产出", config: {} },
      ],
      edges: [
        { from: { node: "in", port: "out" }, to: { node: "gate", port: "in" } },
        { from: { node: "gate", port: "out" }, to: { node: "bot", port: "task" } },
        { from: { node: "bot", port: "out" }, to: { node: "out", port: "content" } },
      ],
    };
  }
  function makeState(p) {
    const runs = {};
    for (const n of p.graph.nodes) {
      runs[n.id] = {
        nodeId: n.id, state: "idle", attempt: 0, maxAttempts: 2, output: null, inputs: {},
        cacheKey: null, error: null, startedAt: null, finishedAt: null,
      };
    }
    return {
      projectId: p.id, runs: runs, dispatches: 0, maxDispatches: p.maxDispatches,
      roleSalt: "0000000000000000", started: false, paused: false, completed: false,
      failed: false, cancelled: false, updatedAt: 0,
    };
  }
  function ev(projectId, type, extra) {
    (db.events[projectId] = db.events[projectId] || []).push(
      Object.assign({ id: "ev-" + (++seq), projectId: projectId, ts: Date.now(), type: type, taskId: null, botId: null, text: null }, extra || {})
    );
  }
  function emit(name, payload) {
    for (const cb of listeners[name] || []) cb({ payload: payload });
  }
  window.__emit = emit;
  function report(p, st, notes) {
    return { project: p, state: st, notifications: notes || [] };
  }
  function finishArtifacts(projectId) {
    db.artifacts[projectId] = [
      { name: "bot-1.md", bytes: 42, modifiedMs: 2 },
      { name: "out-1.md", bytes: 12, modifiedMs: 1 },
    ];
    db.artifactText[projectId] = {
      "bot-1.md": "好的，README 已写好。\n\n## ARTIFACT\n- status: DONE\n- files: README.md\n",
      "out-1.md": "好的，README 已写好。",
    };
  }
  function startProject(projectId) {
    const p = db.projects.find((x) => x.id === projectId);
    const st = db.state[projectId] || makeState(p);
    db.state[projectId] = st;
    st.started = true;
    ev(projectId, "project.started");
    const gate = p.graph.nodes.find((n) => n.type === "human_gate");
    for (const n of p.graph.nodes) {
      if (gate && n.id === gate.id) {
        st.runs[n.id].state = "waiting_human";
        ev(projectId, "node.awaiting_human", { taskId: n.id });
        p.status = "running";
        p.dispatches = st.dispatches;
        return report(p, st, []);
      }
      st.runs[n.id].state = "done";
      st.runs[n.id].attempt = 1;
      st.runs[n.id].output = { out: n.id === "bot" ? "好的，README 已写好。" : "写 README", status: "done" };
      st.dispatches += 1;
      ev(projectId, "node.completed", { taskId: n.id });
    }
    finishArtifacts(projectId);
    st.completed = true;
    p.status = "completed";
    p.completedAt = Date.now();
    p.dispatches = st.dispatches;
    ev(projectId, "project.completed");
    const r = report(p, st, [{ level: "success", message: "project completed" }]);
    emit("project-changed", r);
    return r;
  }
  function decide(projectId, nodeId, approve) {
    const p = db.projects.find((x) => x.id === projectId);
    const st = db.state[projectId];
    const run = st.runs[nodeId];
    if (!run || run.state !== "waiting_human") return report(p, st, []);
    run.state = approve ? "done" : "failed";
    if (!approve) run.error = "rejected";
    ev(projectId, approve ? "node.human_approved" : "node.human_rejected", { taskId: nodeId });
    for (const id of ["bot", "out"]) {
      st.runs[id].state = approve ? "done" : "skipped";
      if (approve) {
        st.runs[id].attempt = 1;
        st.runs[id].output = { out: "内容" };
      }
    }
    if (approve) {
      st.completed = true;
      p.status = "completed";
      finishArtifacts(projectId);
      ev(projectId, "project.completed");
    } else {
      st.failed = true;
      p.status = "failed";
      ev(projectId, "project.failed");
    }
    const r = report(p, st, []);
    emit("project-changed", r);
    return r;
  }

  const CATALOG = [
    { kind: "input_text", label: "任务输入", inputs: [], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: { text: "" } },
    { kind: "input_file", label: "文件输入", inputs: [], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: { path: "" } },
    { kind: "bot_chat", label: "Bot 对话", inputs: [{ name: "task", ty: "text" }, { name: "context", ty: "text" }], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: { botId: "" } },
    { kind: "bot_pool", label: "Bot 池（扇出）", inputs: [{ name: "task", ty: "text" }, { name: "context", ty: "text" }], outputs: [{ name: "out", ty: "json" }], executable: true, defaultConfig: { botIds: [] } },
    { kind: "group_chat", label: "Bot 群聊（圆桌）", inputs: [{ name: "task", ty: "text" }, { name: "context", ty: "text" }], outputs: [{ name: "out", ty: "text" }, { name: "transcript", ty: "json" }], executable: true, defaultConfig: { allBots: false, botIds: [], mode: "round_robin", leadBotId: "", deciderBotId: "", reviewerBotId: "", reworkFrom: "", maxReworks: 3, maxTurns: 12, delegateBotIds: [] } },
    { kind: "video_generate", label: "视频生成（站点任务）", inputs: [{ name: "prompt", ty: "text" }, { name: "firstFrame", ty: "text" }, { name: "refImages", ty: "json" }, { name: "context", ty: "text" }], outputs: [{ name: "video", ty: "json" }, { name: "file", ty: "text" }], executable: true, defaultConfig: { botId: "", model: "", durationSec: 8, aspect: "9:16", prompt: "", timeoutSec: 600, pollMs: 3000, busyRetries: 3, maxRefImages: 3 } },
    { kind: "video_compose", label: "视频合成（ffmpeg）", inputs: [{ name: "clips", ty: "json" }, { name: "audio", ty: "text" }], outputs: [{ name: "video", ty: "json" }, { name: "file", ty: "text" }], executable: true, defaultConfig: { aspect: "9:16", height: 1920, fps: 30, fit: "contain", ffmpegPath: "", timeoutSec: 120 } },
    { kind: "merge_concat", label: "合并·拼接", inputs: [{ name: "candidates", ty: "json" }], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: {} },
    { kind: "merge_vote", label: "合并·投票", inputs: [{ name: "candidates", ty: "json" }], outputs: [{ name: "out", ty: "json" }], executable: true, defaultConfig: {} },
    { kind: "merge_judge", label: "合并·评审", inputs: [{ name: "candidates", ty: "json" }, { name: "criteria", ty: "text" }], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: { criteria: "" } },
    { kind: "branch_if", label: "条件分支", inputs: [{ name: "in", ty: "text" }], outputs: [{ name: "true", ty: "text" }, { name: "false", ty: "text" }], executable: true, defaultConfig: { field: "", equals: "" } },
    { kind: "loop_map", label: "循环展开", inputs: [{ name: "list", ty: "json" }, { name: "template", ty: "text" }], outputs: [{ name: "out", ty: "json" }], executable: true, defaultConfig: { maxItems: 10 } },
    { kind: "human_gate", label: "人工闸门", inputs: [{ name: "in", ty: "any" }], outputs: [{ name: "out", ty: "any" }], executable: true, defaultConfig: {} },
    { kind: "transform", label: "转换", inputs: [{ name: "in", ty: "text" }], outputs: [{ name: "out", ty: "json" }], executable: true, defaultConfig: { template: "" } },
    { kind: "output_file", label: "产出文件", inputs: [{ name: "content", ty: "any" }], outputs: [], executable: true, defaultConfig: {} },
    { kind: "trigger_schedule", label: "定时触发", inputs: [], outputs: [{ name: "out", ty: "text" }], executable: true, defaultConfig: { cron: "" } },
    { kind: "subgraph", label: "子图", inputs: [{ name: "in", ty: "any" }], outputs: [{ name: "out", ty: "any" }], executable: true, defaultConfig: { projectId: "" } },
  ];
  // mirrors musedesk_core::graph::validate (ids / ports / direction / types / cycle)
  function validateGraph(g) {
    if (!g || !Array.isArray(g.nodes) || g.nodes.length === 0) return "graph has no nodes";
    const ids = new Set();
    for (const n of g.nodes) {
      if (ids.has(n.id)) return "duplicate node id: " + n.id;
      ids.add(n.id);
    }
    const typeOf = (n, port, dir) => {
      const info = CATALOG.find((c) => c.kind === n.type);
      if (!info) return null;
      const hit = (dir === "outs" ? info.outputs : info.inputs).find((p) => p.name === port);
      return hit ? hit.ty : null;
    };
    for (const e of g.edges || []) {
      const a = g.nodes.find((n) => n.id === e.from.node);
      const b = g.nodes.find((n) => n.id === e.to.node);
      if (!a) return "unknown node: " + e.from.node;
      if (!b) return "unknown node: " + e.to.node;
      const ft = typeOf(a, e.from.port, "outs");
      if (!ft) return "unknown port " + e.from.node + "." + e.from.port;
      const tt = typeOf(b, e.to.port, "ins");
      if (!tt) return "unknown port " + e.to.node + "." + e.to.port;
      if (ft !== "any" && tt !== "any" && ft !== tt) {
        return "port type mismatch: " + e.from.node + "." + e.from.port + " -> " + e.to.node + "." + e.to.port;
      }
    }
    const indeg = {};
    const adj = {};
    g.nodes.forEach((n) => { indeg[n.id] = 0; adj[n.id] = []; });
    (g.edges || []).forEach((e) => { indeg[e.to.node] += 1; adj[e.from.node].push(e.to.node); });
    const q = g.nodes.filter((n) => indeg[n.id] === 0).map((n) => n.id);
    let seen = 0;
    while (q.length) {
      const id = q.shift();
      seen++;
      for (const t of adj[id]) if (--indeg[t] === 0) q.push(t);
    }
    if (seen !== g.nodes.length) return "graph contains a cycle";
    return null;
  }

  const handlers = {
    get_state: () => ({ accounts: db.accounts, activeAccountId: db.activeAccountId, hibernated: db.hibernated, maxActiveAccounts: 3 }),
    list_bots: () => db.bots,
    create_bot: (a) => {
      const b = Object.assign({ id: "bot-" + (db.bots.length + 1), enabled: true, createdAt: 1, updatedAt: 1 }, a.draft);
      db.bots.push(b);
      return b;
    },
    delete_bot: (a) => {
      db.bots = db.bots.filter((b) => b.id !== a.id);
      return true;
    },
    // rev67w11: role editor (update_bot) + project delete
    update_bot: (a) => {
      const b = db.bots.find((x) => x.id === a.id);
      if (!b) throw new Error("unknown bot: " + a.id);
      Object.assign(b, a.patch || {});
      b.updatedAt = 2;
      return b;
    },
    delete_project: (a) => {
      const before = db.projects.length;
      db.projects = db.projects.filter((p) => p.id !== a.id);
      delete db.state[a.id];
      delete db.events[a.id];
      delete db.artifacts[a.id];
      delete db.artifactText[a.id];
      return db.projects.length !== before;
    },
    list_projects: () => db.projects,
    create_project: (a) => {
      const d = a.draft || {};
      const botId = (d.memberBotIds || [])[0] || "";
      const p = {
        id: "proj-" + (db.projects.length + 1),
        name: d.name, brief: d.brief || "", goal: d.goal || "", rollingSummary: "",
        memberBotIds: d.memberBotIds || [],
        graph: d.graph || (d.name.indexOf("闸门") >= 0 ? gateGraph(botId) : graphOf(botId)),
        status: "idle", requireHumanApproval: false,
        maxDispatches: d.maxDispatches || 24, dispatches: 0,
        createdAt: 1, updatedAt: 1, completedAt: null,
      };
      db.projects.push(p);
      return p;
    },
    get_project: (a) => db.projects.find((p) => p.id === a.id),
    graph_catalog: () => CATALOG,
    update_project: (a) => {
      const p = db.projects.find((x) => x.id === a.id);
      if (!p) throw new Error("project not found");
      const patch = a.patch || {};
      if (patch.graph) {
        const err = validateGraph(patch.graph);
        if (err) throw new Error("invalid graph: " + err);
        if (JSON.stringify(patch.graph) !== JSON.stringify(p.graph)) {
          p.graph = patch.graph;
          delete db.state[p.id];
          p.status = "idle";
          p.dispatches = 0;
          p.completedAt = null;
          ev(p.id, "project.graph_updated", {
            text: patch.graph.nodes.length + " nodes / " + patch.graph.edges.length + " edges",
          });
        }
      }
      if (patch.name) p.name = patch.name;
      if (patch.brief !== undefined) p.brief = patch.brief;
      if (patch.memberBotIds) p.memberBotIds = patch.memberBotIds;
      p.updatedAt = Date.now();
      return p;
    },
    project_graph_state: (a) => db.state[a.projectId] || null,
    project_events: (a) => db.events[a.projectId] || [],
    project_artifacts: (a) => db.artifacts[a.projectId] || [],
    project_artifact_text: (a) => (db.artifactText[a.projectId] || {})[a.name] || "",
    project_artifact_media: (a) => {
      const big = db.bigMedia[a.name];
      const out = big
        ? { name: a.name, mime: "video/mp4", bytes: big, assetPath: "C:\\Users\\smoke\\AppData\\Roaming\\com.musedesk.rust\\workspace\\projects\\" + a.projectId + "\\artifacts\\" + a.name }
        : { name: a.name, mime: "video/mp4", bytes: 14, base64: btoa("fake-mp4-bytes") };
      (db.artifactMedia[a.projectId] = db.artifactMedia[a.projectId] || {})[a.name] = out;
      window.__lastMedia = out;
      return out;
    },
    project_start: (a) => startProject(a.projectId),
    project_resume: (a) => startProject(a.projectId),
    project_pause: (a) => {
      const p = db.projects.find((x) => x.id === a.projectId);
      p.status = "paused";
      return report(p, db.state[a.projectId] || null, []);
    },
    project_cancel: (a) => {
      const p = db.projects.find((x) => x.id === a.projectId);
      const st = db.state[a.projectId] || makeState(p);
      db.state[a.projectId] = st;
      st.cancelled = true;
      st.paused = false;
      for (const r of Object.values(st.runs)) {
        if (["idle", "queued", "running", "waiting_human"].indexOf(r.state) >= 0) r.state = "cancelled";
      }
      p.status = "cancelled";
      ev(a.projectId, "project.cancelled");
      return report(p, st, [{ level: "info", message: "project cancelled" }]);
    },
    project_human_decision: (a) => decide(a.projectId, a.nodeId, a.approve),
    // P8.47: chat tab -> theater_* commands (same arg names the Rust commands take)
    theater_wait_composer: (a) => {
      db.theater.waits.push(a);
      return true;
    },
    theater_inject_message: (a) => {
      db.theater.injects.push(a);
      if (String(a.text || "").indexOf("FAIL") >= 0) return false;
      if (a.autoSend) {
        db.theater.convo.push({ role: "user", text: a.text });
        db.theater.convo.push({ role: "assistant", text: "收到：" + a.text });
      }
      return true;
    },
    theater_extract_conversation: (a) => {
      db.theater.extracts.push(a);
      if (db.theater.failExtract) throw new Error("账号页面没有响应");
      const max = a.maxMessages || 6;
      const tag = db.theater.tagExtract ? "[" + a.accountId + "] " : "";
      const out = { messages: db.theater.convo.slice(-max).map((m) => ({ role: m.role, text: tag + m.text })), formatted: "" };
      if (db.theater.delayExtractMs) {
        const ms = db.theater.delayExtractMs;
        db.theater.delayExtractMs = 0;
        return new Promise((r) => setTimeout(() => r(out), ms));
      }
      return out;
    },
    theater_extract_reply: () => "ok",
    theater_new_side_chat: (a) => {
      db.theater.newSide.push(a);
      if (db.theater.failNewSide) return false;
      db.theater.convo = [];
      return true;
    },
    accounts_set_visible: () => null,
    stage_set_bounds: () => null,
    window_minimize: () => null,
    window_toggle_maximize: () => null,
    window_close: () => null,
    window_hide_to_tray: () => null,
    activate_account: (a) => {
      if (!db.accounts.some((x) => x.id === a.id)) throw new Error("unknown account: " + a.id);
      db.activeAccountId = a.id;
      db.hibernated = db.hibernated.filter((x) => x !== a.id);
      return { accounts: db.accounts, activeAccountId: db.activeAccountId, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    hibernate_account: (a) => {
      if (!db.accounts.some((x) => x.id === a.id)) throw new Error("unknown account: " + a.id);
      if (!db.hibernated.includes(a.id)) db.hibernated.push(a.id);
      if (db.activeAccountId === a.id) db.activeAccountId = null;
      return { accounts: db.accounts, activeAccountId: db.activeAccountId, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    create_account: (a) => {
      const d = a.draft || {};
      const acc = {
        id: "acc-" + (db.accounts.length + 1), name: d.name || d.url || "", url: d.url || "",
        color: d.color || "sage", note: d.note || "", group: d.group || null,
        pinned: !!d.pinned, proxyUrl: d.proxyUrl || "", userAgentMode: d.userAgentMode || "auto",
        customUserAgent: d.customUserAgent || "", zoomFactor: d.zoomFactor || 1,
        muted: !!d.muted, createdAt: 1,
      };
      db.accounts.push(acc);
      return { accounts: db.accounts, activeAccountId: null, hibernated: [], maxActiveAccounts: 3 };
    },
    update_account: (a) => {
      const acc = db.accounts.find((x) => x.id === a.id);
      if (!acc) throw new Error("unknown account: " + a.id);
      const p = a.patch || {};
      for (const k of Object.keys(p)) acc[k] = p[k];
      if (acc.group === "") acc.group = null;
      return { accounts: db.accounts, activeAccountId: db.activeAccountId, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    reorder_accounts: (a) => {
      const pool = db.accounts.slice();
      const out = [];
      for (const id of a.orderedIds || []) {
        const i = pool.findIndex((x) => x.id === id);
        if (i >= 0) out.push(pool.splice(i, 1)[0]);
      }
      db.accounts = out.concat(pool);
      return { accounts: db.accounts, activeAccountId: null, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    hibernate_group: (a) => {
      for (const acc of db.accounts) {
        const g = (acc.group || "").trim();
        if (g === String(a.group || "").trim() && !acc.pinned && !db.hibernated.includes(acc.id)) db.hibernated.push(acc.id);
      }
      return { accounts: db.accounts, activeAccountId: null, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    reload_account: (a) => {
      if (!db.accounts.some((x) => x.id === a.id)) throw new Error("unknown account: " + a.id);
      if (db.hibernated.includes(a.id)) throw new Error("account window is not open: " + a.id);
      return null;
    },
    clear_account_data: (a) => {
      if (!db.accounts.some((x) => x.id === a.id)) throw new Error("unknown account: " + a.id);
      if (!db.hibernated.includes(a.id)) db.hibernated.push(a.id);
      return { accounts: db.accounts, activeAccountId: null, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
    delete_account: (a) => {
      const i = db.accounts.findIndex((x) => x.id === a.id);
      if (i < 0) throw new Error("unknown account: " + a.id);
      db.accounts.splice(i, 1);
      return { accounts: db.accounts, activeAccountId: null, hibernated: db.hibernated, maxActiveAccounts: 3 };
    },
  };

  window.__TAURI__ = {
    core: {
      invoke: function (cmd, args) {
        calls.push({ cmd: cmd, args: args || {} });
        const h = handlers[cmd];
        if (!h) return Promise.reject(new Error("unknown command " + cmd));
        try {
          return Promise.resolve(h(args || {}));
        } catch (e) {
          return Promise.reject(e);
        }
      },
      convertFileSrc: function (p, protocol) {
        return "http://" + (protocol || "asset") + ".localhost/" + encodeURIComponent(p);
      },
    },
    event: {
      listen: function (name, cb) {
        (listeners[name] = listeners[name] || []).push(cb);
        return Promise.resolve(function () {});
      },
    },
  };
})();
`;

const TEST_SRC = String.raw`
(async () => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const results = [];
  const ok = (name, cond, extra) => results.push({ name: name, pass: !!cond, extra: extra === undefined ? "" : String(extra) });
  const $ = (id) => document.getElementById(id);
  window.confirm = () => true;
  const portBtn = (node, port, dir) =>
    document.querySelector('.port.' + dir + '[data-node-id="' + node + '"][data-port="' + port + '"]');
  const updCalls = () => window.__calls.filter((c) => c.cmd === "update_project");
  const lastGraph = () => {
    const c = updCalls().pop();
    return c && c.args.patch.graph;
  };

  for (let i = 0; i < 60 && $("account-list").children.length === 0; i++) await sleep(50);
  ok("boot: account list rendered", $("account-list").children.length === 1, $("account-list").children.length);
  ok("boot: default tab is accounts", !$("pane-accounts").classList.contains("hidden") && $("pane-workbench").classList.contains("hidden"));

  // ---- switch to workbench
  document.querySelector('.tab[data-tab="workbench"]').click();
  await sleep(80);
  ok("workbench visible", !$("workbench").classList.contains("hidden"));
  ok("accounts pane hidden", $("pane-accounts").classList.contains("hidden"));
  ok("stage placeholder hidden on workbench", $("stage-placeholder").style.display === "none");
  ok("accounts_set_visible(false) called", window.__calls.some((c) => c.cmd === "accounts_set_visible" && c.args.visible === false));
  ok("workbench empty state title", $("wb-title").textContent === "工作台", $("wb-title").textContent);
  // ---- sidebar sections: 上下收缩（点标题栏收起 / 展开；"+" 仍是新建；状态入 localStorage）
  const botsHead = document.querySelector('.sec-head[data-sec="bots"]');
  const projHead = document.querySelector('.sec-head[data-sec="projects"]');
  const collapsedMap = () => JSON.parse(localStorage.getItem("musedesk.wb.sections.collapsed") || "{}");
  ok("sections: two collapsible heads", !!botsHead && !!projHead);
  ok(
    "sections: start expanded",
    !$("bots-sec-body").classList.contains("collapsed") && !$("projects-sec-body").classList.contains("collapsed") &&
      botsHead.getAttribute("aria-expanded") === "true" && projHead.getAttribute("aria-expanded") === "true"
  );
  botsHead.querySelector(".sidebar-title").click();
  ok("sections: bot header click collapses", $("bots-sec-body").classList.contains("collapsed") && botsHead.getAttribute("aria-expanded") === "false");
  ok("sections: collapsed body is display:none", getComputedStyle($("bots-sec-body")).display === "none", getComputedStyle($("bots-sec-body")).display);
  ok("sections: project section untouched", !$("projects-sec-body").classList.contains("collapsed"));
  ok("sections: collapse persisted to localStorage", collapsedMap().bots === true, JSON.stringify(collapsedMap()));
  $("btn-add-bot").click();
  ok("sections: + opens form and expands a collapsed section", !$("bots-sec-body").classList.contains("collapsed") && !$("bot-form").classList.contains("hidden"));
  ok("sections: + cleared the collapsed flag", collapsedMap().bots !== true, JSON.stringify(collapsedMap()));
  $("btn-cancel-bot").click();
  projHead.click();
  ok("sections: project header click collapses", $("projects-sec-body").classList.contains("collapsed") && projHead.getAttribute("aria-expanded") === "false");
  ok("sections: bot section still expanded", !$("bots-sec-body").classList.contains("collapsed"));
  projHead.click();
  ok("sections: project header click re-expands", !$("projects-sec-body").classList.contains("collapsed") && projHead.getAttribute("aria-expanded") === "true");
  projHead.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  ok("sections: Enter key toggles too", $("projects-sec-body").classList.contains("collapsed"));
  projHead.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true }));
  ok("sections: Space key toggles back", !$("projects-sec-body").classList.contains("collapsed"));



  // ---- P8.46: in-panel round-table tutorial (#wb-guide)
  ok("guide: overlay hidden at boot", $("wb-guide").classList.contains("hidden"));
  ok(
    "guide: overlay sits inside #workbench (sidebar stays usable)",
    $("wb-guide").parentElement === $("workbench") && $("wb-guide").closest("#workbench") === $("workbench")
  );
  ok(
    "guide: header button exists",
    !!$("wb-guide-btn") && $("wb-guide-btn").textContent.indexOf("圆桌教程") >= 0,
    $("wb-guide-btn") && $("wb-guide-btn").textContent
  );
  const gSteps = Array.from(document.querySelectorAll("#wb-guide details.guide-step"));
  ok(
    "guide: 9 steps numbered 0..8",
    gSteps.length === 9 && gSteps.every((d, i) => d.dataset.step === String(i)),
    gSteps.length
  );
  ok("guide: step 0 open, the rest closed", gSteps[0].open && gSteps.slice(1).every((d) => !d.open));
  ok("guide: toggle-all label starts as 展开全部", $("wb-guide-toggle").textContent === "展开全部", $("wb-guide-toggle").textContent);
  ok(
    "guide: content covers the round-table rules",
    ["VERDICT: PASS", "VERDICT: REWORK", "no_reviewer", "NEXT:", "DELEGATE:", "max_turns", "round_robin", "config（JSON 对象）", "只有最后连的那条生效", "按派发次数算", "state.json", "warnings", "整场群聊跑完才停"].every(
      (k) => $("wb-guide-body").textContent.indexOf(k) >= 0
    )
  );
  ok(
    "guide: 2 step action buttons (#guide-fill-bot / #guide-fill-project)",
    document.querySelectorAll("#wb-guide .guide-btn").length === 2 && !!$("guide-fill-bot") && !!$("guide-fill-project")
  );
  $("wb-guide-btn").click();
  ok("guide: header button opens the overlay", !$("wb-guide").classList.contains("hidden"));
  $("wb-guide-toggle").click();
  ok(
    "guide: toggle-all opens all 9 steps",
    gSteps.every((d) => d.open) && $("wb-guide-toggle").textContent === "收起全部",
    $("wb-guide-toggle").textContent
  );
  gSteps[2].open = false;
  let gLabel = $("wb-guide-toggle").textContent;
  for (let i = 0; i < 50 && gLabel !== "展开全部"; i++) {
    await sleep(10);
    gLabel = $("wb-guide-toggle").textContent;
  }
  ok("guide: closing one step by hand flips the label back", gLabel === "展开全部", gLabel);
  $("wb-guide-toggle").click();
  ok(
    "guide: toggle-all re-opens the hand-closed step",
    gSteps.every((d) => d.open) && $("wb-guide-toggle").textContent === "收起全部",
    $("wb-guide-toggle").textContent
  );
  $("wb-guide-toggle").click();
  ok(
    "guide: toggle-all closes all 9 steps",
    gSteps.every((d) => !d.open) && $("wb-guide-toggle").textContent === "展开全部",
    $("wb-guide-toggle").textContent
  );
  $("wb-guide-btn").click();
  ok("guide: header button closes the overlay again", $("wb-guide").classList.contains("hidden"));
  $("wb-guide-btn").click();
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  ok("guide: Escape closes the overlay", $("wb-guide").classList.contains("hidden"));

  // guide step 0 action -> the real Bot form, prefilled with the reviewer sample
  $("wb-guide-btn").click();
  $("guide-fill-bot").click();
  const guideCard = $("guide-reviewer-card").textContent.trim();
  ok("guide: fill-bot opens the Bot form", !$("bot-form").classList.contains("hidden"));
  ok(
    "guide: fill-bot prefills role/name/card from the sample",
    $("b-role").value === "reviewer" &&
      $("b-name").value === "圆桌主编" &&
      $("b-card").value === guideCard &&
      guideCard.indexOf("VERDICT: PASS") >= 0 &&
      guideCard.indexOf("VERDICT: REWORK |") >= 0,
    $("b-role").value + " | " + $("b-name").value + " | " + $("b-card").value
  );
  ok("guide: overlay stays open next to the filled sidebar form", !$("wb-guide").classList.contains("hidden"));
  $("guide-fill-bot").click();
  ok("guide: fill-bot is force-open, not a toggle", !$("bot-form").classList.contains("hidden"));
  $("btn-cancel-bot").click();
  ok("guide: cancel closes the prefilled Bot form", $("bot-form").classList.contains("hidden"));
  // P8.46: a collapsed sidebar section must expand when a guide button opens its form
  botsHead.querySelector(".sidebar-title").click();
  ok("guide: bots section collapsed before the step-0 button", $("bots-sec-body").classList.contains("collapsed"));
  $("guide-fill-bot").click();
  ok(
    "guide: fill-bot expands a collapsed bots section",
    !$("bots-sec-body").classList.contains("collapsed") && collapsedMap().bots !== true && getComputedStyle($("bot-form")).display !== "none",
    getComputedStyle($("bot-form")).display
  );
  $("btn-cancel-bot").click();

  // guide step 1 action -> the real project form
  $("guide-fill-project").click();
  ok("guide: fill-project opens the project form", !$("project-form").classList.contains("hidden"));
  $("guide-fill-project").click();
  ok("guide: fill-project is force-open, not a toggle", !$("project-form").classList.contains("hidden"));
  $("btn-cancel-project").click();
  projHead.querySelector(".sidebar-title").click();
  ok("guide: projects section collapsed before the step-1 button", $("projects-sec-body").classList.contains("collapsed"));
  $("guide-fill-project").click();
  ok(
    "guide: fill-project expands a collapsed projects section",
    !$("projects-sec-body").classList.contains("collapsed") && collapsedMap().projects !== true && getComputedStyle($("project-form")).display !== "none",
    getComputedStyle($("project-form")).display
  );
  $("btn-cancel-project").click();
  $("wb-guide-close").click();
  ok("guide: close button hides the overlay", $("wb-guide").classList.contains("hidden"));


  // ---- create bot
  $("btn-add-bot").click();
  ok("bot form: account select filled", $("b-account").options.length === 1 && $("b-account").options[0].value === "acc-1", $("b-account").options.length);
  $("b-name").value = "主程";
  $("b-role").value = "lead";
  $("b-card").value = "你是首席工程师";
  $("b-format").value = "Markdown";
  $("bot-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(120);
  const botCall = window.__calls.find((c) => c.cmd === "create_bot");
  ok(
    "create_bot draft payload",
    botCall && botCall.args.draft.accountId === "acc-1" && botCall.args.draft.name === "主程" && botCall.args.draft.role === "lead" &&
      botCall.args.draft.roleCard === "你是首席工程师" && botCall.args.draft.outputFormat === "Markdown",
    JSON.stringify(botCall && botCall.args)
  );
  ok("bot form closed after submit", $("bot-form").classList.contains("hidden"));
  ok("bot list has 1 item", document.querySelectorAll("#bot-list .item").length === 1, document.querySelectorAll("#bot-list .item").length);
  ok("bot item shows account name", $("bot-list").textContent.indexOf("阿墨") >= 0, $("bot-list").textContent);
  ok("bot item shows role chip", document.querySelector("#bot-list .chip.role") && document.querySelector("#bot-list .chip.role").textContent === "lead");

  // ---- create project
  $("btn-add-project").click();
  ok("project form: bot select filled", $("p-bot").options.length === 1 && $("p-bot").options[0].value === "bot-1", $("p-bot").options.length);
  $("p-name").value = "M1 单兵任务";
  $("p-brief").value = "写 README";
  $("p-bot").value = "bot-1";
  $("project-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(200);
  const projCall = window.__calls.find((c) => c.cmd === "create_project");
  ok(
    "create_project draft payload",
    projCall && projCall.args.draft.name === "M1 单兵任务" && projCall.args.draft.brief === "写 README" &&
      projCall.args.draft.memberBotIds[0] === "bot-1" && projCall.args.draft.graph === null &&
      projCall.args.draft.maxDispatches === 24,
    JSON.stringify(projCall && projCall.args)
  );
  ok("project auto-selected", $("wb-title").textContent === "M1 单兵任务", $("wb-title").textContent);
  ok("project list has 1 item", document.querySelectorAll("#project-list .item").length === 1);
  ok("canvas has 3 cards", document.querySelectorAll("#wb-canvas .node-card").length === 3, document.querySelectorAll("#wb-canvas .node-card").length);
  ok("canvas has 2 edges", document.querySelectorAll("#wb-edges path.edge-line").length === 2, document.querySelectorAll("#wb-edges path.edge-line").length);
  ok("all cards idle", document.querySelectorAll(".node-card.state-idle").length === 3);
  ok("card kind label", document.querySelector('.node-card[data-node-id="bot"] .node-kind').textContent === "bot_chat");
  ok("card bot name in meta", document.querySelector('.node-card[data-node-id="bot"] .node-meta').textContent.indexOf("主程") >= 0);
  const lefts = [...document.querySelectorAll("#wb-canvas .node-card")].map((c) => parseFloat(c.style.left));
  ok("layered left-to-right", lefts[0] < lefts[1] && lefts[1] < lefts[2], lefts.join(","));
  ok("start enabled, pause/resume disabled", !$("wb-start").disabled && $("wb-pause").disabled && $("wb-resume").disabled);

  // ---- start
  $("wb-start").click();
  await sleep(200);
  ok("project_start called", window.__calls.some((c) => c.cmd === "project_start" && c.args.projectId === "proj-1"));
  ok("all cards done", document.querySelectorAll(".node-card.state-done").length === 3, document.querySelectorAll(".node-card.state-done").length);
  ok("card shows output text", document.querySelector('.node-card[data-node-id="bot"] .node-out') && document.querySelector('.node-card[data-node-id="bot"] .node-out').textContent.indexOf("README") >= 0);
  ok("events listed (>=5)", document.querySelectorAll("#wb-events li").length >= 5, document.querySelectorAll("#wb-events li").length);
  ok("newest event first", document.querySelector("#wb-events li .ev-kind").textContent === "project.completed", document.querySelector("#wb-events li .ev-kind").textContent);
  ok("artifacts listed (2)", document.querySelectorAll("#wb-artifacts li").length === 2, document.querySelectorAll("#wb-artifacts li").length);
  ok("sub line shows completed", $("wb-sub").textContent.indexOf("completed") >= 0, $("wb-sub").textContent);
  ok("start disabled after completion", $("wb-start").disabled);
  ok("project chip completed", document.querySelector("#project-list .chip").textContent === "completed", document.querySelector("#project-list .chip").textContent);

  // ---- artifact preview
  document.querySelector("#wb-artifacts li").click();
  await sleep(80);
  ok("preview opened", !$("wb-preview").classList.contains("hidden"));
  ok("preview name set", $("wb-preview-name").textContent.length > 0, $("wb-preview-name").textContent);
  ok("preview text loaded", $("wb-preview-text").textContent.indexOf("ARTIFACT") >= 0, $("wb-preview-text").textContent.slice(0, 40));
  $("wb-preview-close").click();
  ok("preview closed", $("wb-preview").classList.contains("hidden"));

  // ---- drag a card + persist layout
  const c0 = document.querySelector('.node-card[data-node-id="bot"]');
  const before = c0.style.left;
  const r = c0.getBoundingClientRect();
  c0.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + 20, clientY: r.top + 10, pointerId: 1 }));
  c0.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: r.left + 140, clientY: r.top + 100, pointerId: 1 }));
  c0.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: r.left + 140, clientY: r.top + 100, pointerId: 1 }));
  await sleep(40);
  ok("drag moved the card", c0.style.left !== before, before + " -> " + c0.style.left);
  ok("drag saved to localStorage", Object.keys(JSON.parse(localStorage.getItem("musedesk.layout.proj-1") || "{}")).indexOf("bot") >= 0);

  // ---- human gate project
  $("btn-add-project").click();
  $("p-name").value = "带闸门的项目";
  $("p-brief").value = "要人确认";
  $("p-bot").value = "bot-1";
  $("project-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(250);
  ok("gate project has 4 cards", document.querySelectorAll("#wb-canvas .node-card").length === 4, document.querySelectorAll("#wb-canvas .node-card").length);
  ok("gate project has 3 edges", document.querySelectorAll("#wb-edges path.edge-line").length === 3, document.querySelectorAll("#wb-edges path.edge-line").length);
  $("wb-start").click();
  await sleep(200);
  ok("gate card waiting_human", document.querySelectorAll(".node-card.state-waiting_human").length === 1, document.querySelectorAll(".node-card.state-waiting_human").length);
  ok("gate renders approve/reject", document.querySelectorAll(".node-gate button").length === 2);
  ok("pause enabled while running", !$("wb-pause").disabled);
  ok("start disabled while running", $("wb-start").disabled);
  document.querySelector(".node-gate button.ok").click();
  await sleep(250);
  const dec = window.__calls.filter((c) => c.cmd === "project_human_decision").pop();
  ok("human_decision approve sent", dec && dec.args.approve === true && dec.args.nodeId === "gate" && dec.args.projectId === "proj-2", JSON.stringify(dec && dec.args));
  ok("gate project all done", document.querySelectorAll(".node-card.state-done").length === 4, document.querySelectorAll(".node-card.state-done").length);
  ok("gate project completed", $("wb-sub").textContent.indexOf("completed") >= 0, $("wb-sub").textContent);

  // ================= P5: editable canvas =================
  // a second bot so bot_chat select / bot_pool checkboxes have something to switch to
  $("btn-add-bot").click();
  $("b-name").value = "评审";
  $("b-account").value = "acc-1";
  $("b-role").value = "reviewer";
  $("bot-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(150);
  ok("P5: second bot created", document.querySelectorAll("#bot-list .item").length === 2, document.querySelectorAll("#bot-list .item").length);

  // ---- palette + add node
  ok("P5: palette hidden initially", $("wb-palette").classList.contains("hidden"));
  $("wb-add-node").click();
  await sleep(30);
  ok("P5: palette opens with 17 kinds", !$("wb-palette").classList.contains("hidden") && document.querySelectorAll("#wb-palette .palette-item").length === 17, document.querySelectorAll("#wb-palette .palette-item").length);
  ok("P7: every palette kind is executable (0 reducer-only)", document.querySelectorAll("#wb-palette .palette-item.reducer-only").length === 0, document.querySelectorAll("#wb-palette .palette-item.reducer-only").length);
  document.querySelector('#wb-palette .palette-item[data-kind="bot_pool"]').click();
  await sleep(150);
  const g1 = lastGraph();
  const poolNode1 = g1 && g1.nodes.find((n) => n.id === "pool");
  ok("P5: add node → update_project with bot_pool", !!poolNode1 && poolNode1.type === "bot_pool" && poolNode1.title === "Bot 池（扇出）", JSON.stringify(poolNode1));
  ok("P5: new bot_pool defaults to first bot", poolNode1 && JSON.stringify(poolNode1.config.botIds) === JSON.stringify(["bot-1"]), JSON.stringify(poolNode1 && poolNode1.config));
  ok("P5: palette closes after adding", $("wb-palette").classList.contains("hidden"));
  ok("P5: canvas now has 5 cards", document.querySelectorAll("#wb-canvas .node-card").length === 5, document.querySelectorAll("#wb-canvas .node-card").length);
  ok("P5: new node auto-selected + inspector open", !$("wb-inspector").classList.contains("hidden") && $("ins-id").textContent === "pool", $("ins-id").textContent);
  ok("P5: pool inspector shows bot checkboxes, hides bot select", !$("ins-bots-row").classList.contains("hidden") && $("ins-bot-row").classList.contains("hidden") && document.querySelectorAll("#ins-bots input[type=checkbox]").length === 2, document.querySelectorAll("#ins-bots input[type=checkbox]").length);
  ok("P5: memberBotIds collected from graph", JSON.stringify(updCalls().pop().args.patch.memberBotIds) === JSON.stringify(["bot-1"]), JSON.stringify(updCalls().pop().args.patch.memberBotIds));
  ok("P5: graph edit resets run state (5 idle, start enabled)", document.querySelectorAll(".node-card.state-idle").length === 5 && !$("wb-start").disabled, document.querySelectorAll(".node-card.state-idle").length + "/" + $("wb-start").disabled);
  ok("P5: graph_updated event listed first", document.querySelector("#wb-events li .ev-kind").textContent === "project.graph_updated", document.querySelector("#wb-events li .ev-kind").textContent);
  ok("P5: cards render ports from catalog", portBtn("pool", "out", "out") && portBtn("pool", "task", "in") && document.querySelectorAll('.node-card[data-node-id="in"] .port').length === 1, document.querySelectorAll("#wb-canvas .port").length);

  // ---- add merge_concat, then try a type-mismatched link (text -> json)
  $("wb-add-node").click();
  await sleep(30);
  document.querySelector('#wb-palette .palette-item[data-kind="merge_concat"]').click();
  await sleep(150);
  ok("P5: second add node → 6 cards", document.querySelectorAll("#wb-canvas .node-card").length === 6 && lastGraph().nodes.some((n) => n.id === "concat" && n.type === "merge_concat"), document.querySelectorAll("#wb-canvas .node-card").length);

  const nUpdBeforeMismatch = updCalls().length;
  portBtn("in", "out", "out").click();
  await sleep(20);
  ok("P5: clicking an out port starts linking (hint + active)", !$("wb-link-hint").classList.contains("hidden") && $("wb-link-hint").textContent.indexOf("in.out") >= 0 && portBtn("in", "out", "out").classList.contains("active"), $("wb-link-hint").textContent);
  ok("P5: input ports get target highlight while linking", document.querySelectorAll(".port.in.target").length > 0, document.querySelectorAll(".port.in.target").length);
  portBtn("concat", "candidates", "in").click();
  await sleep(80);
  ok("P5: type mismatch blocked locally (no update_project)", updCalls().length === nUpdBeforeMismatch, updCalls().length - nUpdBeforeMismatch);
  ok("P5: type mismatch error shown", $("wb-edit-error").textContent.indexOf("端口类型不匹配") >= 0 && $("wb-edit-error").textContent.indexOf("text") >= 0 && $("wb-edit-error").textContent.indexOf("json") >= 0, $("wb-edit-error").textContent);
  ok("P5: linking cancelled after a bad link", $("wb-link-hint").classList.contains("hidden"));

  // ---- valid link: pool.out (json) -> concat.candidates (json)
  portBtn("pool", "out", "out").click();
  await sleep(20);
  portBtn("concat", "candidates", "in").click();
  await sleep(150);
  const g2 = lastGraph();
  ok("P5: valid link persisted via update_project", g2 && g2.edges.some((e) => e.from.node === "pool" && e.from.port === "out" && e.to.node === "concat" && e.to.port === "candidates"), JSON.stringify(g2 && g2.edges));
  ok("P5: 4 edges drawn", document.querySelectorAll("#wb-edges path.edge-line").length === 4, document.querySelectorAll("#wb-edges path.edge-line").length);
  ok("P5: error bar cleared after a good save", $("wb-edit-error").classList.contains("hidden"));
  ok("P5: link hint gone after connecting", $("wb-link-hint").classList.contains("hidden"));

  // ---- duplicate link rejected locally
  const nUpdBeforeDup = updCalls().length;
  portBtn("pool", "out", "out").click();
  await sleep(20);
  portBtn("concat", "candidates", "in").click();
  await sleep(80);
  ok("P5: duplicate edge rejected locally", updCalls().length === nUpdBeforeDup && $("wb-edit-error").textContent.indexOf("已经存在") >= 0, $("wb-edit-error").textContent);

  // ---- cycle rejected by the backend (concat.out -> pool.task)
  portBtn("concat", "out", "out").click();
  await sleep(20);
  portBtn("pool", "task", "in").click();
  await sleep(150);
  ok("P5: backend cycle rejection surfaces in error bar", $("wb-edit-error").textContent.indexOf("cycle") >= 0, $("wb-edit-error").textContent);
  ok("P5: rejected graph not applied (still 4 edges)", document.querySelectorAll("#wb-edges path.edge-line").length === 4, document.querySelectorAll("#wb-edges path.edge-line").length);

  // ---- in-port click without a source
  portBtn("out", "content", "in").click();
  await sleep(30);
  ok("P5: in-port click without source explains what to do", $("wb-edit-error").textContent.indexOf("先点一个输出端口") >= 0, $("wb-edit-error").textContent);

  // ---- inspector: select card, switch bot, rename, save
  document.querySelector('.node-card[data-node-id="bot"]').click();
  await sleep(60);
  ok("P5: clicking a card selects it", document.querySelector('.node-card[data-node-id="bot"]').classList.contains("selected"));
  ok("P5: bot node inspector shows bot select", !$("ins-bot-row").classList.contains("hidden") && $("ins-bots-row").classList.contains("hidden") && $("ins-id").textContent === "bot", $("ins-id").textContent);
  ok("P5: bot select lists both bots", $("ins-bot").options.length === 2, $("ins-bot").options.length);
  $("ins-bot").value = "bot-2";
  $("ins-bot").dispatchEvent(new Event("change"));
  ok("P5: bot select syncs the config JSON", JSON.parse($("ins-config").value).botId === "bot-2", $("ins-config").value);
  $("ins-title").value = "评审员";
  $("ins-save").click();
  await sleep(150);
  const g3 = lastGraph();
  const botNode3 = g3 && g3.nodes.find((n) => n.id === "bot");
  ok("P5: inspector save writes title + config.botId", !!botNode3 && botNode3.title === "评审员" && botNode3.config.botId === "bot-2", JSON.stringify(botNode3));
  ok("P5: card re-renders title + bot name", document.querySelector('.node-card[data-node-id="bot"] .node-title').textContent === "评审员" && document.querySelector('.node-card[data-node-id="bot"] .node-meta').textContent.indexOf("评审") >= 0, document.querySelector('.node-card[data-node-id="bot"] .node-meta').textContent);
  ok("P5: memberBotIds picks up bot-2 and pool bot-1", JSON.stringify(updCalls().pop().args.patch.memberBotIds) === JSON.stringify(["bot-2", "bot-1"]), JSON.stringify(updCalls().pop().args.patch.memberBotIds));

  // ---- inspector: pool multi-select checkboxes
  document.querySelector('.node-card[data-node-id="pool"]').click();
  await sleep(60);
  ok("P5: pool inspector shows 2 checkboxes", !$("ins-bots-row").classList.contains("hidden") && document.querySelectorAll("#ins-bots input[type=checkbox]").length === 2, document.querySelectorAll("#ins-bots input[type=checkbox]").length);
  const cbs = document.querySelectorAll("#ins-bots input[type=checkbox]");
  cbs[1].checked = true;
  cbs[1].dispatchEvent(new Event("change"));
  ok("P5: pool checkbox syncs config JSON", JSON.parse($("ins-config").value).botIds.length === 2, $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const poolNode4 = lastGraph().nodes.find((n) => n.id === "pool");
  ok("P5: pool save writes both botIds", JSON.stringify(poolNode4.config.botIds) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify(poolNode4.config));
  ok("P5: pool card meta shows 2 bots", document.querySelector('.node-card[data-node-id="pool"] .node-meta').textContent.indexOf("2 个 Bot") >= 0, document.querySelector('.node-card[data-node-id="pool"] .node-meta').textContent);

  // ---- delete a node (✕ on the card) removes it + its edges
  const nUpdBeforeDel = updCalls().length;
  document.querySelector('.node-card[data-node-id="concat"] .node-x').click();
  await sleep(150);
  const g5 = lastGraph();
  ok("P5: card ✕ calls update_project once", updCalls().length === nUpdBeforeDel + 1, updCalls().length - nUpdBeforeDel);
  ok("P5: deleted node removed from graph", !g5.nodes.some((n) => n.id === "concat"));
  ok("P5: incident edges removed with the node", !g5.edges.some((e) => e.from.node === "concat" || e.to.node === "concat"), JSON.stringify(g5.edges));
  ok("P5: canvas back to 5 cards / 3 edges", document.querySelectorAll("#wb-canvas .node-card").length === 5 && document.querySelectorAll("#wb-edges path.edge-line").length === 3, document.querySelectorAll("#wb-canvas .node-card").length + "/" + document.querySelectorAll("#wb-edges path.edge-line").length);

  // ---- delete an edge by clicking the path
  const nUpdBeforeEdge = updCalls().length;
  document.querySelector('#wb-edges path[data-edge-index="0"]').dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await sleep(150);
  const g6 = lastGraph();
  ok("P5: edge click calls update_project", updCalls().length === nUpdBeforeEdge + 1, updCalls().length - nUpdBeforeEdge);
  ok("P5: clicked edge removed, others kept", g6.edges.length === 2 && !g6.edges.some((e) => e.from.node === "in" && e.to.node === "gate") && g6.edges.some((e) => e.from.node === "gate" && e.to.node === "bot"), JSON.stringify(g6.edges));
  ok("P5: edges redrawn (2 paths)", document.querySelectorAll("#wb-edges path.edge-line").length === 2, document.querySelectorAll("#wb-edges path.edge-line").length);

  // ---- inspector delete button
  document.querySelector('.node-card[data-node-id="pool"]').click();
  await sleep(60);
  $("ins-delete").click();
  await sleep(150);
  ok("P5: inspector delete removes the node", !lastGraph().nodes.some((n) => n.id === "pool"));
  ok("P5: inspector hidden after deleting the selected node", $("wb-inspector").classList.contains("hidden"));

  // ---- relayout clears saved positions
  localStorage.setItem("musedesk.layout.proj-2", JSON.stringify({ in: { x: 500, y: 500 } }));
  $("wb-relayout").click();
  ok("P5: relayout drops saved positions", localStorage.getItem("musedesk.layout.proj-2") === null);

  // ---- Escape cancels a pending link
  portBtn("in", "out", "out").click();
  await sleep(20);
  ok("P5: linking started before Escape", !$("wb-link-hint").classList.contains("hidden"));
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  await sleep(30);
  ok("P5: Escape cancels linking", $("wb-link-hint").classList.contains("hidden") && !portBtn("in", "out", "out").classList.contains("active"));

  // ---- invalid config JSON rejected client-side
  document.querySelector('.node-card[data-node-id="bot"]').click();
  await sleep(60);
  $("ins-config").value = "{not json";
  const nUpdBeforeBadJson = updCalls().length;
  $("ins-save").click();
  await sleep(80);
  ok("P5: invalid config JSON rejected client-side", updCalls().length === nUpdBeforeBadJson && $("ins-error").textContent.indexOf("JSON") >= 0, $("ins-error").textContent);

  // ---- P7.1: typed inspector fields for the new kinds + input_file's text out port
  const addKind = async (kind) => {
    $("wb-add-node").click();
    await sleep(30);
    document.querySelector('#wb-palette .palette-item[data-kind="' + kind + '"]').click();
    await sleep(150);
  };

  await addKind("input_file");
  ok("P7.1: input_file node added + path row shown", $("ins-id").textContent === "file" && !$("ins-path-row").classList.contains("hidden"), $("ins-id").textContent);
  ok("P7.1: input_file inspector hides the other kind rows", $("ins-judge-row").classList.contains("hidden") && $("ins-loop-row").classList.contains("hidden") && $("ins-sub-row").classList.contains("hidden") && $("ins-cron-row").classList.contains("hidden") && $("ins-bot-row").classList.contains("hidden"));
  ok("P7.1: input_file out port is text (was file)", portBtn("file", "out", "out").dataset.ty === "text", portBtn("file", "out", "out").dataset.ty);
  $("ins-path").value = "notes/brief.txt";
  $("ins-path").dispatchEvent(new Event("input"));
  ok("P7.1: path field syncs config JSON", JSON.parse($("ins-config").value).path === "notes/brief.txt", $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const fileNode = lastGraph().nodes.find((n) => n.id === "file");
  ok("P7.1: input_file save persists config.path", !!fileNode && fileNode.config.path === "notes/brief.txt", JSON.stringify(fileNode && fileNode.config));

  await addKind("merge_judge");
  ok("P7.1: merge_judge inspector shows the judge select only", $("ins-id").textContent === "judge" && !$("ins-judge-row").classList.contains("hidden") && $("ins-path-row").classList.contains("hidden"));
  ok("P7.1: judge select = none + 2 bots, defaults to none", $("ins-judge").options.length === 3 && $("ins-judge").value === "", $("ins-judge").options.length + "/" + $("ins-judge").value);
  $("ins-judge").value = "bot-1";
  $("ins-judge").dispatchEvent(new Event("change"));
  ok("P7.1: judge select syncs config.judgeBotId", JSON.parse($("ins-config").value).judgeBotId === "bot-1", $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const judgeNode = lastGraph().nodes.find((n) => n.id === "judge");
  ok("P7.1: merge_judge save persists config.judgeBotId", !!judgeNode && judgeNode.config.judgeBotId === "bot-1", JSON.stringify(judgeNode && judgeNode.config));
  ok("P7.1: memberBotIds picks up the judge bot", JSON.stringify(updCalls().pop().args.patch.memberBotIds) === JSON.stringify(["bot-2", "bot-1"]), JSON.stringify(updCalls().pop().args.patch.memberBotIds));

  await addKind("loop_map");
  ok("P7.1: loop_map inspector shows template + maxItems", $("ins-id").textContent === "loop" && !$("ins-loop-row").classList.contains("hidden") && $("ins-template").value === "" && $("ins-max-items").value === "10", $("ins-template").value + "|" + $("ins-max-items").value);
  $("ins-template").value = "{{index}}={{item}}";
  $("ins-template").dispatchEvent(new Event("input"));
  $("ins-max-items").value = "";
  $("ins-max-items").dispatchEvent(new Event("input"));
  ok("P7.1: blank maxItems removes the key (default 10 applies)", !("maxItems" in JSON.parse($("ins-config").value)), $("ins-config").value);
  $("ins-max-items").value = "3";
  $("ins-max-items").dispatchEvent(new Event("input"));
  ok("P7.1: template + maxItems sync config JSON", JSON.parse($("ins-config").value).template === "{{index}}={{item}}" && JSON.parse($("ins-config").value).maxItems === 3, $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const loopNode = lastGraph().nodes.find((n) => n.id === "loop");
  ok("P7.1: loop_map save persists template + maxItems", !!loopNode && loopNode.config.template === "{{index}}={{item}}" && loopNode.config.maxItems === 3, JSON.stringify(loopNode && loopNode.config));

  await addKind("subgraph");
  ok("P7.1: subgraph inspector shows the project select", $("ins-id").textContent === "sub" && !$("ins-sub-row").classList.contains("hidden") && $("ins-loop-row").classList.contains("hidden"));
  const subOpts = [...$("ins-sub-project").options].map((o) => o.value);
  ok("P7.1: subgraph select lists other projects only (no self)", JSON.stringify(subOpts) === JSON.stringify(["", "proj-1"]), JSON.stringify(subOpts));
  $("ins-sub-project").value = "proj-1";
  $("ins-sub-project").dispatchEvent(new Event("change"));
  ok("P7.1: subgraph select syncs config.projectId", JSON.parse($("ins-config").value).projectId === "proj-1", $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const subNode = lastGraph().nodes.find((n) => n.id === "sub");
  ok("P7.1: subgraph save persists config.projectId", !!subNode && subNode.config.projectId === "proj-1", JSON.stringify(subNode && subNode.config));

  await addKind("trigger_schedule");
  ok("P7.1: trigger_schedule inspector shows cron only", $("ins-id").textContent === "cron" && !$("ins-cron-row").classList.contains("hidden") && $("ins-sub-row").classList.contains("hidden"));
  $("ins-cron").value = "*/5 * * * *";
  $("ins-cron").dispatchEvent(new Event("input"));
  ok("P7.1: cron field syncs config JSON", JSON.parse($("ins-config").value).cron === "*/5 * * * *", $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const cronNode = lastGraph().nodes.find((n) => n.id === "cron");
  ok("P7.1: trigger_schedule save persists config.cron", !!cronNode && cronNode.config.cron === "*/5 * * * *", JSON.stringify(cronNode && cronNode.config));

  // ---- P8: cancel (cooperative stop)
  $("btn-add-project").click();
  await sleep(30);
  $("p-name").value = "取消测试闸门";
  $("p-brief").value = "跑起来再取消";
  $("p-bot").value = "bot-1";
  $("project-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(250);
  ok("P8: cancel disabled while the project is idle", $("wb-cancel").disabled);
  // a blocking step (project_start on a bot_pool: one webview turn per worker) leaves
  // project.status at its pre-step value while wb.busy is true - 取消 must still be clickable
  wb.busy = true;
  renderProject();
  ok("P8: cancel enabled while a step is in flight on an idle project", !$("wb-cancel").disabled);
  ok("P8: start disabled while the step is in flight", $("wb-start").disabled);
  wb.busy = false;
  renderProject();
  $("wb-start").click();
  await sleep(200);
  ok("P8: cancel enabled while the project is running", !$("wb-cancel").disabled);
  ok("P8: one card waiting_human before cancel", document.querySelectorAll(".node-card.state-waiting_human").length === 1);
  $("wb-cancel").click();
  await sleep(250);
  const cancelCall = window.__calls.filter((c) => c.cmd === "project_cancel").pop();
  ok("P8: project_cancel invoked with the running project", !!cancelCall && cancelCall.args.projectId === "proj-3", JSON.stringify(cancelCall && cancelCall.args));
  ok("P8: unsettled cards render state-cancelled (3)", document.querySelectorAll(".node-card.state-cancelled").length === 3, document.querySelectorAll(".node-card.state-cancelled").length);
  ok("P8: settled card stays done", document.querySelectorAll(".node-card.state-done").length === 1, document.querySelectorAll(".node-card.state-done").length);
  ok("P8: cancelled card badge has the cancelled style", getComputedStyle(document.querySelector(".node-card.state-cancelled .node-state")).backgroundColor === "rgb(230, 226, 234)", getComputedStyle(document.querySelector(".node-card.state-cancelled .node-state")).backgroundColor);
  ok("P8: start/cancel/pause/resume disabled after cancel", $("wb-start").disabled && $("wb-cancel").disabled && $("wb-pause").disabled && $("wb-resume").disabled);
  ok("P8: status line shows cancelled", $("wb-sub").textContent.indexOf("cancelled") >= 0, $("wb-sub").textContent);

  // ================= P8.35: group_chat (round table) =================
  // the project on screen is proj-3 (cancelled gate project); adding a node edits its graph
  $("wb-add-node").click();
  await sleep(30);
  const gitem = document.querySelector('#wb-palette .palette-item[data-kind="group_chat"]');
  ok("P8.35: palette lists group_chat (Bot 群聊（圆桌）)", !!gitem && gitem.querySelector(".palette-name").textContent === "Bot 群聊（圆桌）", gitem && gitem.textContent);
  gitem.click();
  await sleep(150);
  const ggraph = lastGraph();
  const ggroup = ggraph && ggraph.nodes.find((n) => n.id === "group");
  ok("P8.35: add node → update_project with group_chat", !!ggroup && ggroup.type === "group_chat" && ggroup.title === "Bot 群聊（圆桌）", JSON.stringify(ggroup));
  ok("P8.35: new group defaults to both enabled bots as members", !!ggroup && JSON.stringify(ggroup.config.botIds) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify(ggroup && ggroup.config));
  ok("P8.35: new group leaves reviewer + reworkFrom empty (role fallback: Lead hosts, Reviewer reviews)", !!ggroup && ggroup.config.reviewerBotId === "" && ggroup.config.reworkFrom === "", JSON.stringify(ggroup && ggroup.config));
  ok("P8.35: new group keeps catalog defaults (mode / maxReworks / maxTurns / delegateBotIds)", !!ggroup && ggroup.config.mode === "round_robin" && ggroup.config.maxReworks === 3 && ggroup.config.maxTurns === 12 && JSON.stringify(ggroup.config.delegateBotIds) === "[]", JSON.stringify(ggroup && ggroup.config));
  ok("P8.35: group card rendered + auto-selected", document.querySelector('.node-card[data-node-id="group"]') && $("ins-id").textContent === "group", $("ins-id").textContent);
  ok("P8.35: group inspector row shown, other kind rows hidden", !$("ins-group-row").classList.contains("hidden") && $("ins-bots-row").classList.contains("hidden") && $("ins-bot-row").classList.contains("hidden") && $("ins-judge-row").classList.contains("hidden") && $("ins-cron-row").classList.contains("hidden"));
  ok("P8.35: member + delegate checkboxes filled (2 + 2)", document.querySelectorAll("#ins-group-bots input[type=checkbox]").length === 2 && document.querySelectorAll("#ins-group-delegates input[type=checkbox]").length === 2, document.querySelectorAll("#ins-group-bots input[type=checkbox]").length + "/" + document.querySelectorAll("#ins-group-delegates input[type=checkbox]").length);
  ok("P8.35: member checkboxes reflect config.botIds", JSON.stringify([...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value)) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify([...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value)));
  ok("P8.35: delegate checkboxes start empty", document.querySelectorAll("#ins-group-delegates input:checked").length === 0);
  ok("P8.35: mode select defaults to round_robin", $("ins-group-mode").value === "round_robin" && $("ins-group-mode").options.length === 3, $("ins-group-mode").value);
  ok("P8.35: bot selects = none + 2 bots, defaults to none", $("ins-group-lead").options.length === 3 && $("ins-group-decider").options.length === 3 && $("ins-group-reviewer").options.length === 3 && $("ins-group-lead").value === "" && $("ins-group-decider").value === "" && $("ins-group-reviewer").value === "", $("ins-group-lead").options.length + "/" + $("ins-group-lead").value);
  ok("P8.35: reworkFrom select defaults to none (empty = the Lead member)", $("ins-group-rework-from").options.length === 3 && $("ins-group-rework-from").value === "", $("ins-group-rework-from").value);
  ok("P8.35: maxReworks / maxTurns inputs show the config values", $("ins-group-max-reworks").value === "3" && $("ins-group-max-turns").value === "12", $("ins-group-max-reworks").value + "/" + $("ins-group-max-turns").value);
  ok("P8.35: memberBotIds picks up the group members", JSON.stringify(updCalls().pop().args.patch.memberBotIds) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify(updCalls().pop().args.patch.memberBotIds));
  ok("P8.35: group card meta shows member count", document.querySelector('.node-card[data-node-id="group"] .node-meta').textContent.indexOf("2 人群聊") >= 0, document.querySelector('.node-card[data-node-id="group"] .node-meta').textContent);

  // typed fields → config JSON
  $("ins-group-mode").value = "lead";
  $("ins-group-mode").dispatchEvent(new Event("change"));
  ok("P8.35: mode select syncs config.mode", JSON.parse($("ins-config").value).mode === "lead", $("ins-config").value);
  $("ins-group-lead").value = "bot-2";
  $("ins-group-lead").dispatchEvent(new Event("change"));
  ok("P8.35: lead select syncs config.leadBotId", JSON.parse($("ins-config").value).leadBotId === "bot-2", $("ins-config").value);
  $("ins-group-decider").value = "bot-1";
  $("ins-group-decider").dispatchEvent(new Event("change"));
  ok("P8.35: decider select syncs config.deciderBotId", JSON.parse($("ins-config").value).deciderBotId === "bot-1", $("ins-config").value);
  $("ins-group-reviewer").value = "bot-2";
  $("ins-group-reviewer").dispatchEvent(new Event("change"));
  ok("P8.35: reviewer select syncs config.reviewerBotId", JSON.parse($("ins-config").value).reviewerBotId === "bot-2", $("ins-config").value);
  $("ins-group-rework-from").value = "bot-2";
  $("ins-group-rework-from").dispatchEvent(new Event("change"));
  ok("P8.35: reworkFrom select syncs config.reworkFrom", JSON.parse($("ins-config").value).reworkFrom === "bot-2", $("ins-config").value);
  $("ins-group-max-reworks").value = "9";
  $("ins-group-max-reworks").dispatchEvent(new Event("input"));
  ok("P8.35: maxReworks clamps to 4", JSON.parse($("ins-config").value).maxReworks === 4, $("ins-config").value);
  $("ins-group-max-reworks").value = "2";
  $("ins-group-max-reworks").dispatchEvent(new Event("input"));
  ok("P8.35: maxReworks syncs config", JSON.parse($("ins-config").value).maxReworks === 2, $("ins-config").value);
  $("ins-group-max-turns").value = "99";
  $("ins-group-max-turns").dispatchEvent(new Event("input"));
  ok("P8.35: maxTurns clamps to 24", JSON.parse($("ins-config").value).maxTurns === 24, $("ins-config").value);
  $("ins-group-max-turns").value = "8";
  $("ins-group-max-turns").dispatchEvent(new Event("input"));
  ok("P8.35: maxTurns syncs config", JSON.parse($("ins-config").value).maxTurns === 8, $("ins-config").value);
  const gmcb = document.querySelectorAll("#ins-group-bots input[type=checkbox]");
  gmcb[1].checked = false;
  gmcb[1].dispatchEvent(new Event("change"));
  ok("P8.35: unchecking a member rewrites config.botIds", JSON.stringify(JSON.parse($("ins-config").value).botIds) === JSON.stringify(["bot-1"]), $("ins-config").value);
  gmcb[1].checked = true;
  gmcb[1].dispatchEvent(new Event("change"));
  ok("P8.35: re-checking restores both members", JSON.stringify(JSON.parse($("ins-config").value).botIds) === JSON.stringify(["bot-1", "bot-2"]), $("ins-config").value);
  const gdcb = document.querySelectorAll("#ins-group-delegates input[type=checkbox]");
  gdcb[1].checked = true;
  gdcb[1].dispatchEvent(new Event("change"));
  ok("P8.35: delegate checkbox syncs config.delegateBotIds", JSON.stringify(JSON.parse($("ins-config").value).delegateBotIds) === JSON.stringify(["bot-2"]), $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const gsaved = lastGraph().nodes.find((n) => n.id === "group");
  ok("P8.35: save persists every typed group field", !!gsaved && gsaved.config.mode === "lead" && gsaved.config.leadBotId === "bot-2" && gsaved.config.deciderBotId === "bot-1" && gsaved.config.reviewerBotId === "bot-2" && gsaved.config.reworkFrom === "bot-2" && gsaved.config.maxReworks === 2 && gsaved.config.maxTurns === 8 && JSON.stringify(gsaved.config.delegateBotIds) === JSON.stringify(["bot-2"]), JSON.stringify(gsaved && gsaved.config));
  ok("P8.35: saved group keeps both members", !!gsaved && JSON.stringify(gsaved.config.botIds) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify(gsaved && gsaved.config));
  ok("P8.35: memberBotIds after save still bot-1 + bot-2", JSON.stringify(updCalls().pop().args.patch.memberBotIds) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify(updCalls().pop().args.patch.memberBotIds));
  ok("P8.35: card meta shows lead + reviewer name", (() => { const t = document.querySelector('.node-card[data-node-id="group"] .node-meta').textContent; return t.indexOf("lead") >= 0 && t.indexOf("审核 评审") >= 0; })(), document.querySelector('.node-card[data-node-id="group"] .node-meta').textContent);
  ok("P8.35: a non-group node hides the group row", (() => { wb.selectedNodeId = "in"; wb.insFor = null; renderInspector(); return $("ins-group-row").classList.contains("hidden"); })());
  // blank maxReworks removes the key (the executor default 3 applies)
  wb.selectedNodeId = "group";
  wb.insFor = null;
  renderInspector();
  $("ins-group-max-reworks").value = "";
  $("ins-group-max-reworks").dispatchEvent(new Event("input"));
  ok("P8.35: blank maxReworks removes the key", !("maxReworks" in JSON.parse($("ins-config").value)), $("ins-config").value);

  // ================= rev67w11: simple group (allBots + role defaults) =================
  ok("rev67w11: group inspector has the 全部 Bot 都进群 toggle, ticked from config.allBots", !!$("ins-group-all") && $("ins-group-all").checked === true, String($("ins-group-all") && $("ins-group-all").checked));
  ok(
    "rev67w11: the old selects live in a collapsed 高级设置 (members stay outside)",
    (() => {
      const d = document.querySelector("#ins-group-row details.ins-adv");
      return !!d && !d.open && !!d.querySelector("#ins-group-mode") && !!d.querySelector("#ins-group-reviewer") && !d.querySelector("#ins-group-bots") && !d.querySelector("#ins-group-all");
    })(),
    String(document.querySelector("#ins-group-row details.ins-adv") && document.querySelector("#ins-group-row details.ins-adv").open)
  );
  ok(
    "rev67w11: role summary lists every member with its role and who reviews",
    (() => {
      const t = $("ins-group-roles").textContent;
      // the saved node still carries leadBotId=bot-2 / deciderBotId=bot-1 / reviewerBotId=bot-2 from P8.35
      return t.indexOf("主程（lead）") >= 0 && t.indexOf("评审（reviewer）") >= 0 && t.indexOf("审核：评审") >= 0 && t.indexOf("主持：评审") >= 0 && t.indexOf("点名：主程") >= 0;
    })(),
    $("ins-group-roles").textContent
  );
  // clearing the three explicit picks falls back to the members' Bot roles (lead hosts, reviewer reviews)
  $("ins-group-lead").value = "";
  $("ins-group-lead").dispatchEvent(new Event("change"));
  $("ins-group-decider").value = "";
  $("ins-group-decider").dispatchEvent(new Event("change"));
  $("ins-group-reviewer").value = "";
  $("ins-group-reviewer").dispatchEvent(new Event("change"));
  ok(
    "rev67w11: blank 主持 / 审核 / 点名 fall back to the Bot roles in the summary",
    (() => {
      const c = JSON.parse($("ins-config").value);
      const t = $("ins-group-roles").textContent;
      return !("leadBotId" in c) && !("deciderBotId" in c) && !("reviewerBotId" in c) && t.indexOf("主持：主程") >= 0 && t.indexOf("审核：评审") >= 0 && t.indexOf("点名：主程") >= 0;
    })(),
    $("ins-config").value + " || " + $("ins-group-roles").textContent
  );
  $("ins-group-all").checked = false;
  $("ins-group-all").dispatchEvent(new Event("change"));
  ok(
    "rev67w11: unticking 全部 Bot 都进群 turns allBots off and keeps botIds",
    (() => {
      const c = JSON.parse($("ins-config").value);
      return c.allBots === false && JSON.stringify(c.botIds) === JSON.stringify(["bot-1", "bot-2"]);
    })(),
    $("ins-config").value
  );
  $("ins-group-all").checked = true;
  $("ins-group-all").dispatchEvent(new Event("change"));
  ok(
    "rev67w11: ticking 全部 Bot 都进群 fills every enabled Bot and turns allBots on",
    (() => {
      const c = JSON.parse($("ins-config").value);
      return c.allBots === true && JSON.stringify(c.botIds) === JSON.stringify(["bot-1", "bot-2"]);
    })(),
    $("ins-config").value
  );
  // rev67w11 (review LOW-4): with allBots on, a Bot created after the node is ticked too
  window.__db.bots.push({ id: "bot-3", accountId: "acc-1", name: "新来的", role: "worker", roleCard: "你负责打杂", outputFormat: "Markdown", privateMemory: "", enabled: true, createdAt: 3, updatedAt: 3 });
  await refreshWorkbench();
  wb.selectedNodeId = "group";
  wb.insFor = null;
  renderInspector();
  ok(
    "rev67w11: with allBots on a Bot created later is ticked in the member list and listed in the role summary",
    (() => {
      const cbs = [...document.querySelectorAll("#ins-group-bots input[type=checkbox]")];
      return cbs.some((c) => c.value === "bot-3" && c.checked) && $("ins-group-roles").textContent.indexOf("新来的（worker）") >= 0;
    })(),
    $("ins-group-roles").textContent
  );
  // rev67w11 (review round-2 LOW-14): unticking 全部 Bot 都进群 keeps the Bot that was just shown ticked
  $("ins-group-all").checked = false;
  $("ins-group-all").dispatchEvent(new Event("change"));
  ok(
    "rev67w11: unticking 全部 Bot 都进群 keeps the Bot created later (bot-3) as a member",
    (() => {
      const c = JSON.parse($("ins-config").value);
      const cb = [...document.querySelectorAll("#ins-group-bots input[type=checkbox]")].find((x) => x.value === "bot-3");
      return c.allBots === false && Array.isArray(c.botIds) && c.botIds.indexOf("bot-3") >= 0 && !!cb && cb.checked;
    })(),
    $("ins-config").value
  );
  window.__db.bots = window.__db.bots.filter((b) => b.id !== "bot-3");
  await refreshWorkbench();
  wb.selectedNodeId = "group";
  wb.insFor = null;
  renderInspector();
  // a brand-new round table defaults to "every enabled Bot in the room" and leaves the reviewer
  // empty on purpose — the executor picks the member whose Bot role is reviewer
  $("wb-add-node").click();
  await sleep(30);
  document.querySelector('#wb-palette .palette-item[data-kind="group_chat"]').click();
  await sleep(150);
  const freshGroup = lastGraph().nodes.filter((n) => n.type === "group_chat" && n.id !== "group").pop();
  ok(
    "rev67w11: a new group node starts with allBots on and no hard-coded reviewer",
    !!freshGroup && freshGroup.config.allBots === true && freshGroup.config.reviewerBotId === "" && JSON.stringify(freshGroup.config.botIds) === JSON.stringify(["bot-1", "bot-2"]),
    JSON.stringify(freshGroup && freshGroup.config)
  );
  ok(
    "rev67w11: the new group's role summary already names the lead + reviewer by Bot role",
    (() => {
      const t = $("ins-group-roles").textContent;
      return wb.selectedNodeId === freshGroup.id && t.indexOf("主持：主程") >= 0 && t.indexOf("审核：评审") >= 0;
    })(),
    wb.selectedNodeId + " / " + $("ins-group-roles").textContent
  );
  // clean up the probe node again (window.confirm is () => true here) so the rest of the suite
  // sees the same graph as before
  $("ins-delete").click();
  await sleep(150);
  ok("rev67w11: the probe group node is deleted again", !lastGraph().nodes.some((n) => n.id === freshGroup.id), lastGraph().nodes.map((n) => n.id).join(","));

  // ================= rev67w11: Bot role editor (click a Bot → update_bot) =================
  const editRow = [...document.querySelectorAll("#bot-list .item")].find((li) => li.textContent.indexOf("评审") >= 0);
  ok("rev67w11: bot rows are clickable role editors", !!editRow && editRow.title.indexOf("角色") >= 0, editRow && editRow.title);
  editRow.click();
  await sleep(40);
  ok(
    "rev67w11: clicking a Bot opens the form in edit mode",
    !$("bot-form").classList.contains("hidden") && wb.editingBotId === "bot-2" && $("bot-form-title").textContent.indexOf("编辑 Bot") === 0 && $("b-submit").textContent === "保存",
    wb.editingBotId + " / " + $("bot-form-title").textContent + " / " + $("b-submit").textContent
  );
  ok(
    "rev67w11: the form is prefilled from the Bot (name / role / card / enabled)",
    $("b-name").value === "评审" && $("b-role").value === "reviewer" && $("b-card").value === "" && $("b-enabled").checked === true,
    [$("b-name").value, $("b-role").value, $("b-card").value.slice(0, 20), $("b-enabled").checked].join(" / ")
  );
  $("b-role").value = "worker";
  $("b-card").value = "你是验收官：逐条核对，最后一行写 VERDICT: PASS 或 VERDICT: REWORK | 原因";
  $("b-format").value = "Markdown";
  $("bot-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(150);
  const updBot = window.__calls.filter((c) => c.cmd === "update_bot").pop();
  ok(
    "rev67w11: submit calls update_bot(id, patch) with the edited role + card",
    !!updBot && updBot.args.id === "bot-2" && updBot.args.patch.role === "worker" && updBot.args.patch.roleCard.indexOf("VERDICT") >= 0 && updBot.args.patch.enabled === true && updBot.args.patch.name === "评审" && updBot.args.patch.accountId === "acc-1",
    JSON.stringify(updBot && updBot.args)
  );
  ok("rev67w11: editing sends no extra create_bot", window.__calls.filter((c) => c.cmd === "create_bot").length === 2, window.__calls.filter((c) => c.cmd === "create_bot").length);
  ok(
    "rev67w11: the form closes and resets to 新建 Bot",
    $("bot-form").classList.contains("hidden") && wb.editingBotId === null && $("b-submit").textContent === "创建" && $("bot-form-title").textContent === "新建 Bot",
    wb.editingBotId + " / " + $("b-submit").textContent
  );
  ok(
    "rev67w11: the edited role shows up on the Bot row chip",
    (() => {
      const row = [...document.querySelectorAll("#bot-list .item")].find((li) => li.textContent.indexOf("评审") >= 0);
      return !!row && row.querySelector(".chip.role").textContent === "worker";
    })(),
    (() => {
      const row = [...document.querySelectorAll("#bot-list .item")].find((li) => li.textContent.indexOf("评审") >= 0);
      return row && row.querySelector(".chip.role").textContent;
    })()
  );
  // the ＋ button always opens a blank "new Bot" form, even right after an edit
  $("btn-add-bot").click();
  await sleep(20);
  ok("rev67w11: ＋ opens a blank 新建 Bot form", !$("bot-form").classList.contains("hidden") && wb.editingBotId === null && $("b-name").value === "" && $("b-submit").textContent === "创建", wb.editingBotId + " / " + $("b-name").value);
  $("btn-cancel-bot").click();

  // ================= rev67w11: project delete (sidebar ✕ → delete_project) =================
  $("btn-add-project").click();
  await sleep(30);
  $("p-name").value = "待删项目";
  $("p-brief").value = "马上删掉";
  $("p-bot").value = "bot-1";
  $("project-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(250);
  const delId = wb.projectId;
  ok("rev67w11: throwaway project created + selected", !!delId && $("wb-title").textContent === "待删项目", delId + " / " + $("wb-title").textContent);
  localStorage.setItem("musedesk.layout." + delId, JSON.stringify({ bot: { x: 5, y: 5 } }));
  const projItems = [...document.querySelectorAll("#project-list .item")];
  const delLi = projItems.find((li) => li.textContent.indexOf("待删项目") >= 0);
  ok("rev67w11: every project row has a delete ✕", projItems.length > 0 && projItems.every((li) => !!li.querySelector("button.item-x")), projItems.length);
  window.confirm = () => false;
  delLi.querySelector("button.item-x").click();
  await sleep(60);
  ok("rev67w11: cancelling the project-delete confirm invokes nothing", window.__calls.filter((c) => c.cmd === "delete_project").length === 0, window.__calls.filter((c) => c.cmd === "delete_project").length);
  window.confirm = () => true;
  delLi.querySelector("button.item-x").click();
  await sleep(200);
  const delProjCall = window.__calls.filter((c) => c.cmd === "delete_project").pop();
  ok("rev67w11: confirming invokes delete_project(id) and does not select the project", !!delProjCall && delProjCall.args.id === delId && !window.__calls.some((c) => c.cmd === "get_project" && c.args.id === delId && window.__calls.indexOf(c) > window.__calls.indexOf(delProjCall)), JSON.stringify(delProjCall && delProjCall.args));
  ok("rev67w11: the deleted project disappears from the sidebar", ![...document.querySelectorAll("#project-list .item")].some((li) => li.textContent.indexOf("待删项目") >= 0));
  ok(
    "rev67w11: deleting the on-screen project clears the canvas + selection",
    wb.projectId === null && wb.project === null && $("wb-title").textContent === "工作台" && document.querySelectorAll("#wb-canvas .node-card").length === 0 && $("wb-inspector").classList.contains("hidden"),
    wb.projectId + " / " + $("wb-title").textContent + " / cards=" + document.querySelectorAll("#wb-canvas .node-card").length
  );
  ok("rev67w11: the deleted project's saved layout is dropped", localStorage.getItem("musedesk.layout." + delId) === null, String(localStorage.getItem("musedesk.layout." + delId)));
  ok(
    "rev67w11: the other projects are still listed",
    wb.projects.length === window.__db.projects.length && wb.projects.some((p) => p.id === "proj-1"),
    wb.projects.length + " / " + window.__db.projects.length
  );

  // ================= P8.36: canvas drag-to-connect + video nodes =================
  // a fresh project (graphOf: in -> bot -> out) so the geometry is easy to reason about
  $("btn-add-project").click();
  await sleep(30);
  $("p-name").value = "视频画布";
  $("p-brief").value = "拖拽连线 + 视频节点";
  $("p-bot").value = "bot-1";
  $("project-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await sleep(250);
  const vpId = wb.projectId;
  ok("P8.36: new project selected (视频画布)", !!vpId && $("wb-title").textContent === "视频画布", vpId + " / " + $("wb-title").textContent);
  ok("P8.36: fresh canvas = 3 cards / 2 edge lines", document.querySelectorAll("#wb-canvas .node-card").length === 3 && document.querySelectorAll("#wb-edges path.edge-line").length === 2, document.querySelectorAll("#wb-canvas .node-card").length + "/" + document.querySelectorAll("#wb-edges path.edge-line").length);

  // ---- palette: the two video kinds
  $("wb-add-node").click();
  await sleep(30);
  const vItem = document.querySelector('#wb-palette .palette-item[data-kind="video_generate"]');
  const cItem = document.querySelector('#wb-palette .palette-item[data-kind="video_compose"]');
  ok("P8.36: palette lists video_generate (视频生成（站点任务）)", !!vItem && vItem.querySelector(".palette-name").textContent === "视频生成（站点任务）", vItem && vItem.textContent);
  ok("P8.36: palette lists video_compose (视频合成（ffmpeg）)", !!cItem && cItem.querySelector(".palette-name").textContent === "视频合成（ffmpeg）", cItem && cItem.textContent);
  ok("P8.36: video palette tooltip lists its ports", !!vItem && vItem.title.indexOf("refImages:json") >= 0 && vItem.title.indexOf("video:json") >= 0 && vItem.title.indexOf("prompt:text") >= 0, vItem && vItem.title);
  ok("P8.36: compose palette tooltip lists its ports", !!cItem && cItem.title.indexOf("clips:json") >= 0 && cItem.title.indexOf("audio:text") >= 0, cItem && cItem.title);
  vItem.click();
  await sleep(150);
  const vGraph = lastGraph();
  const vNode = vGraph && vGraph.nodes.find((n) => n.id === "video");
  ok("P8.36: add video_generate → node id video / type / title", !!vNode && vNode.type === "video_generate" && vNode.title === "视频生成（站点任务）", JSON.stringify(vNode));
  ok("P8.36: video_generate defaults to the first enabled bot", !!vNode && vNode.config.botId === "bot-1", JSON.stringify(vNode && vNode.config));
  ok("P8.36: video_generate keeps the catalog defaults", !!vNode && vNode.config.durationSec === 8 && vNode.config.aspect === "9:16" && vNode.config.prompt === "" && vNode.config.timeoutSec === 600 && vNode.config.pollMs === 3000 && vNode.config.busyRetries === 3, JSON.stringify(vNode && vNode.config));
  ok("P8.36: video card rendered + auto-selected", !!document.querySelector('.node-card[data-node-id="video"]') && $("ins-id").textContent === "video", $("ins-id").textContent);
  ok("P8.36: video inspector row shown, other kind rows hidden", !$("ins-video-row").classList.contains("hidden") && $("ins-compose-row").classList.contains("hidden") && $("ins-group-row").classList.contains("hidden") && $("ins-bot-row").classList.contains("hidden") && $("ins-path-row").classList.contains("hidden"));
  ok("P8.36: video bot select = none + 2 bots, preselects bot-1", $("ins-video-bot").options.length === 3 && $("ins-video-bot").value === "bot-1", $("ins-video-bot").options.length + "/" + $("ins-video-bot").value);
  ok("P8.36: video fields filled from config", $("ins-video-duration").value === "8" && $("ins-video-aspect").value === "9:16" && $("ins-video-prompt").value === "" && $("ins-video-timeout").value === "600" && $("ins-video-poll").value === "3000" && $("ins-video-busy").value === "3", [$("ins-video-duration").value, $("ins-video-aspect").value, $("ins-video-timeout").value, $("ins-video-poll").value, $("ins-video-busy").value].join("/"));
  ok("P8.36: video card meta shows bot + duration + aspect", (() => { const t = document.querySelector('.node-card[data-node-id="video"] .node-meta').textContent; return t.indexOf("主程") >= 0 && t.indexOf("8s") >= 0 && t.indexOf("9:16") >= 0; })(), document.querySelector('.node-card[data-node-id="video"] .node-meta').textContent);

  // ---- video_generate typed fields → config JSON
  $("ins-video-bot").value = "bot-2";
  $("ins-video-bot").dispatchEvent(new Event("change"));
  ok("P8.36: video bot select syncs config.botId", JSON.parse($("ins-config").value).botId === "bot-2", $("ins-config").value);
  $("ins-video-duration").value = "10";
  $("ins-video-duration").dispatchEvent(new Event("change"));
  ok("P8.36: duration select syncs config.durationSec", JSON.parse($("ins-config").value).durationSec === 10, $("ins-config").value);
  $("ins-video-aspect").value = "16:9";
  $("ins-video-aspect").dispatchEvent(new Event("change"));
  ok("P8.36: aspect select syncs config.aspect", JSON.parse($("ins-config").value).aspect === "16:9", $("ins-config").value);
  $("ins-video-prompt").value = "一只猫在窗台上看雨";
  $("ins-video-prompt").dispatchEvent(new Event("input"));
  ok("P8.36: prompt textarea syncs config.prompt", JSON.parse($("ins-config").value).prompt === "一只猫在窗台上看雨", $("ins-config").value);
  $("ins-video-timeout").value = "99999";
  $("ins-video-timeout").dispatchEvent(new Event("input"));
  ok("P8.36: timeoutSec clamps down to 1800", JSON.parse($("ins-config").value).timeoutSec === 1800, $("ins-config").value);
  $("ins-video-timeout").value = "0";
  $("ins-video-timeout").dispatchEvent(new Event("input"));
  ok("P8.36: timeoutSec clamps up to 1", JSON.parse($("ins-config").value).timeoutSec === 1, $("ins-config").value);
  $("ins-video-timeout").value = "";
  $("ins-video-timeout").dispatchEvent(new Event("input"));
  ok("P8.36: blank timeoutSec removes the key (executor default 600)", !("timeoutSec" in JSON.parse($("ins-config").value)), $("ins-config").value);
  $("ins-video-poll").value = "999999";
  $("ins-video-poll").dispatchEvent(new Event("input"));
  ok("P8.36: pollMs clamps down to 60000", JSON.parse($("ins-config").value).pollMs === 60000, $("ins-config").value);
  $("ins-video-poll").value = "2500";
  $("ins-video-poll").dispatchEvent(new Event("input"));
  ok("P8.36: pollMs syncs config", JSON.parse($("ins-config").value).pollMs === 2500, $("ins-config").value);
  $("ins-video-busy").value = "9";
  $("ins-video-busy").dispatchEvent(new Event("input"));
  ok("P8.36: busyRetries clamps down to 5", JSON.parse($("ins-config").value).busyRetries === 5, $("ins-config").value);
  $("ins-video-busy").value = "0";
  $("ins-video-busy").dispatchEvent(new Event("input"));
  ok("P8.36: busyRetries 0 is kept (not treated as blank)", JSON.parse($("ins-config").value).busyRetries === 0, $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const vsaved = lastGraph().nodes.find((n) => n.id === "video");
  ok("P8.36: save persists every typed video field", !!vsaved && vsaved.config.botId === "bot-2" && vsaved.config.durationSec === 10 && vsaved.config.aspect === "16:9" && vsaved.config.prompt === "一只猫在窗台上看雨" && vsaved.config.pollMs === 2500 && vsaved.config.busyRetries === 0 && !("timeoutSec" in vsaved.config), JSON.stringify(vsaved && vsaved.config));

  // ---- video_compose node
  $("wb-add-node").click();
  await sleep(30);
  document.querySelector('#wb-palette .palette-item[data-kind="video_compose"]').click();
  await sleep(150);
  const cGraph = lastGraph();
  const cNode = cGraph && cGraph.nodes.find((n) => n.id === "compose");
  ok("P8.36: add video_compose → node id compose / type / title", !!cNode && cNode.type === "video_compose" && cNode.title === "视频合成（ffmpeg）", JSON.stringify(cNode));
  ok("P8.36: video_compose keeps the catalog defaults", !!cNode && cNode.config.aspect === "9:16" && cNode.config.height === 1920 && cNode.config.fps === 30 && cNode.config.fit === "contain" && cNode.config.ffmpegPath === "" && cNode.config.timeoutSec === 120, JSON.stringify(cNode && cNode.config));
  ok("P8.36: compose inspector row shown, video row hidden", !$("ins-compose-row").classList.contains("hidden") && $("ins-video-row").classList.contains("hidden"), $("ins-compose-row").className + " / " + $("ins-video-row").className);
  ok("P8.36: compose fields filled from config", $("ins-compose-aspect").value === "9:16" && $("ins-compose-height").value === "1920" && $("ins-compose-fps").value === "30" && $("ins-compose-fit").value === "contain" && $("ins-compose-ffmpeg").value === "" && $("ins-compose-timeout").value === "120", [$("ins-compose-aspect").value, $("ins-compose-height").value, $("ins-compose-fps").value, $("ins-compose-fit").value, $("ins-compose-timeout").value].join("/"));
  ok("P8.36: compose card meta shows fit + height + fps", (() => { const t = document.querySelector('.node-card[data-node-id="compose"] .node-meta').textContent; return t.indexOf("contain") >= 0 && t.indexOf("1920p") >= 0 && t.indexOf("30fps") >= 0; })(), document.querySelector('.node-card[data-node-id="compose"] .node-meta').textContent);
  $("ins-compose-aspect").value = "16:9";
  $("ins-compose-aspect").dispatchEvent(new Event("change"));
  ok("P8.36: compose aspect syncs config.aspect", JSON.parse($("ins-config").value).aspect === "16:9", $("ins-config").value);
  $("ins-compose-height").value = "1";
  $("ins-compose-height").dispatchEvent(new Event("input"));
  ok("P8.36: compose height clamps up to 16", JSON.parse($("ins-config").value).height === 16, $("ins-config").value);
  $("ins-compose-height").value = "99999";
  $("ins-compose-height").dispatchEvent(new Event("input"));
  ok("P8.36: compose height clamps down to 4320", JSON.parse($("ins-config").value).height === 4320, $("ins-config").value);
  $("ins-compose-height").value = "1080";
  $("ins-compose-height").dispatchEvent(new Event("input"));
  $("ins-compose-fps").value = "0";
  $("ins-compose-fps").dispatchEvent(new Event("input"));
  ok("P8.36: compose fps clamps up to 1", JSON.parse($("ins-config").value).fps === 1, $("ins-config").value);
  $("ins-compose-fps").value = "24";
  $("ins-compose-fps").dispatchEvent(new Event("input"));
  ok("P8.36: compose height + fps sync config", JSON.parse($("ins-config").value).height === 1080 && JSON.parse($("ins-config").value).fps === 24, $("ins-config").value);
  $("ins-compose-fit").value = "cover";
  $("ins-compose-fit").dispatchEvent(new Event("change"));
  ok("P8.36: fit select syncs config.fit", JSON.parse($("ins-config").value).fit === "cover", $("ins-config").value);
  $("ins-compose-ffmpeg").value = "  /opt/ffmpeg  ";
  $("ins-compose-ffmpeg").dispatchEvent(new Event("input"));
  ok("P8.36: ffmpegPath is trimmed into config", JSON.parse($("ins-config").value).ffmpegPath === "/opt/ffmpeg", $("ins-config").value);
  $("ins-compose-timeout").value = "0";
  $("ins-compose-timeout").dispatchEvent(new Event("input"));
  ok("P8.44: compose timeoutSec clamps up to 1", JSON.parse($("ins-config").value).timeoutSec === 1, $("ins-config").value);
  $("ins-compose-timeout").value = "99999";
  $("ins-compose-timeout").dispatchEvent(new Event("input"));
  ok("P8.44: compose timeoutSec clamps down to 3600", JSON.parse($("ins-config").value).timeoutSec === 3600, $("ins-config").value);
  $("ins-compose-timeout").value = "90";
  $("ins-compose-timeout").dispatchEvent(new Event("input"));
  ok("P8.44: compose timeoutSec syncs config", JSON.parse($("ins-config").value).timeoutSec === 90, $("ins-config").value);
  $("ins-save").click();
  await sleep(150);
  const csaved = lastGraph().nodes.find((n) => n.id === "compose");
  ok("P8.36: save persists every typed compose field", !!csaved && csaved.config.aspect === "16:9" && csaved.config.height === 1080 && csaved.config.fps === 24 && csaved.config.fit === "cover" && csaved.config.ffmpegPath === "/opt/ffmpeg" && csaved.config.timeoutSec === 90, JSON.stringify(csaved && csaved.config));

  // ---- lay the cards out inside the visible canvas so elementFromPoint can hit the ports
  const placeCards = (map) => {
    localStorage.setItem("musedesk.layout." + vpId, JSON.stringify(map));
    renderProject();
  };
  placeCards({ in: { x: 12, y: 8 }, bot: { x: 12, y: 200 }, video: { x: 250, y: 8 }, out: { x: 480, y: 8 }, compose: { x: 250, y: 420 } });
  await sleep(30);
  const cardH = (id) => { const c = document.querySelector('.node-card[data-node-id="' + id + '"]'); return c ? c.offsetHeight : 140; };
  const lay = {
    in: { x: 12, y: 8 },
    bot: { x: 12, y: 8 + cardH("in") + 18 },
    video: { x: 250, y: 8 },
    out: { x: 480, y: 8 },
    compose: { x: 250, y: 8 + cardH("video") + 18 },
  };
  placeCards(lay);
  $("wb-canvas").scrollLeft = 0;
  $("wb-canvas").scrollTop = 0;
  await sleep(30);
  const portInView = (el) => {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const cr = $("wb-canvas").getBoundingClientRect();
    return r.left >= cr.left && r.right <= cr.right + 1 && r.top >= cr.top && r.bottom <= cr.bottom + 1;
  };
  ok(
    "P8.36: (setup) the six drag endpoints sit inside the canvas viewport",
    portInView(portBtn("bot", "out", "out")) && portInView(portBtn("video", "prompt", "in")) && portInView(portBtn("video", "refImages", "in")) && portInView(portBtn("in", "out", "out")) && portInView(portBtn("video", "video", "out")) && portInView(portBtn("compose", "clips", "in")),
    [["bot", "out", "out"], ["video", "prompt", "in"], ["video", "refImages", "in"], ["in", "out", "out"], ["video", "video", "out"], ["compose", "clips", "in"]].map((p) => p[0] + "." + p[1] + "=" + portInView(portBtn(p[0], p[1], p[2]))).join(" ")
  );

  // ---- drag a port onto another port
  const dragPort = async (fromEl, toEl) => {
    const a = fromEl.getBoundingClientRect();
    const b = toEl.getBoundingClientRect();
    const sx = a.left + a.width / 2;
    const sy = a.top + a.height / 2;
    const tx = b.left + b.width / 2;
    const ty = b.top + b.height / 2;
    fromEl.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: sx, clientY: sy, pointerId: 7 }));
    await sleep(10);
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: sx + 24, clientY: sy + 12, pointerId: 7 }));
    await sleep(10);
    const ghostShown = !$("wb-ghost").classList.contains("hidden");
    window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: tx, clientY: ty, pointerId: 7 }));
    await sleep(20);
    const gline = document.querySelector("#wb-ghost .ghost-line");
    const mid = {
      ghostShown: ghostShown,
      ghostHidden: $("wb-ghost").classList.contains("hidden"),
      d: gline.getAttribute("d") || "",
      badLine: gline.classList.contains("bad"),
      hint: $("wb-link-hint").textContent,
      ok: toEl.classList.contains("drop-ok"),
      bad: toEl.classList.contains("drop-bad"),
      draggingBody: document.body.classList.contains("port-dragging"),
    };
    window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: tx, clientY: ty, pointerId: 7 }));
    await sleep(140);
    return mid;
  };

  // 1) in -> out drag normalises to out -> in
  let nUpd = updCalls().length;
  const rev = await dragPort(portBtn("video", "prompt", "in"), portBtn("bot", "out", "out"));
  ok("P8.36: drag shows the dashed ghost + snaps the target ok", rev.ghostShown && !rev.ghostHidden && rev.d.indexOf("M ") === 0 && rev.ok && !rev.bad && rev.hint.indexOf("松手连线") >= 0 && rev.draggingBody, JSON.stringify(rev));
  const gRev = lastGraph();
  ok("P8.36: in→out drag connects out→in and persists it", updCalls().length === nUpd + 1 && !!gRev && gRev.edges.some((e) => e.from.node === "bot" && e.from.port === "out" && e.to.node === "video" && e.to.port === "prompt"), JSON.stringify(gRev && gRev.edges));
  ok("P8.36: ghost hidden + drag cleared + hint cleared after the drop", $("wb-ghost").classList.contains("hidden") && wb.drag === null && $("wb-link-hint").classList.contains("hidden") && !document.body.classList.contains("port-dragging"));
  ok("P8.36: canvas now draws 3 edge lines", document.querySelectorAll("#wb-edges path.edge-line").length === 3, document.querySelectorAll("#wb-edges path.edge-line").length);

  // 2) type mismatch (text -> json)
  nUpd = updCalls().length;
  const mm = await dragPort(portBtn("in", "out", "out"), portBtn("video", "refImages", "in"));
  ok("P8.36: a mismatched drop marks the target bad and the ghost red", mm.bad && !mm.ok && mm.badLine && mm.hint.indexOf("端口类型不匹配") >= 0, JSON.stringify(mm));
  ok("P8.36: mismatch writes nothing and surfaces in the error bar", updCalls().length === nUpd && $("wb-edit-error").textContent.indexOf("端口类型不匹配") >= 0 && $("wb-edit-error").textContent.indexOf("json") >= 0, $("wb-edit-error").textContent);
  ok("P8.36: ghost hidden after a bad drop", $("wb-ghost").classList.contains("hidden") && wb.drag === null);

  // 3) duplicate edge
  nUpd = updCalls().length;
  const dp = await dragPort(portBtn("bot", "out", "out"), portBtn("video", "prompt", "in"));
  ok("P8.36: dropping on an existing edge is rejected as duplicate", dp.bad && updCalls().length === nUpd && $("wb-edit-error").textContent.indexOf("已经存在") >= 0, $("wb-edit-error").textContent);

  // 4) self connection
  nUpd = updCalls().length;
  const sf = await dragPort(portBtn("video", "video", "out"), portBtn("video", "refImages", "in"));
  ok("P8.36: dropping on the same node is rejected (不能连自己)", sf.bad && updCalls().length === nUpd && $("wb-edit-error").textContent.indexOf("不能连自己") >= 0, $("wb-edit-error").textContent);

  // 4b) the click flow rejects a self-loop with the same wording (rev55 NOTE 1)
  nUpd = updCalls().length;
  portBtn("video", "video", "out").click();
  await sleep(20);
  const linkArmed = !!(wb.linkFrom && wb.linkFrom.node === "video" && wb.linkFrom.port === "video");
  portBtn("video", "refImages", "in").click();
  await sleep(60);
  ok("P8.36: clicking a node's own input port is rejected too (不能连自己)", linkArmed && updCalls().length === nUpd && $("wb-edit-error").textContent.indexOf("不能连自己") >= 0, linkArmed + " / " + $("wb-edit-error").textContent);
  wb.editError = "";
  renderProject();
  await sleep(20);

  // 5) valid out -> in (video.video json -> compose.clips json)
  nUpd = updCalls().length;
  const gd = await dragPort(portBtn("video", "video", "out"), portBtn("compose", "clips", "in"));
  ok("P8.36: out→in drag to a compatible port highlights ok", gd.ok && !gd.bad && gd.hint.indexOf("松手连线") >= 0, JSON.stringify(gd));
  const gGood = lastGraph();
  ok("P8.36: video.video → compose.clips persisted", updCalls().length === nUpd + 1 && !!gGood && gGood.edges.some((e) => e.from.node === "video" && e.from.port === "video" && e.to.node === "compose" && e.to.port === "clips"), JSON.stringify(gGood && gGood.edges));
  ok("P8.36: error bar cleared after a good drop", $("wb-edit-error").classList.contains("hidden"));

  // 6) drop on empty canvas → silent cancel
  nUpd = updCalls().length;
  const findEmptyPoint = () => {
    const cr = $("wb-canvas").getBoundingClientRect();
    for (let dx = 14; dx < cr.width; dx += 22) {
      for (let dy = 14; dy < cr.height; dy += 22) {
        const x = cr.left + cr.width - dx;
        const y = cr.top + cr.height - dy;
        const el = document.elementFromPoint(x, y);
        if (el && !(el.closest && el.closest(".port"))) return { x: x, y: y };
      }
    }
    return null;
  };
  const emptyPt = findEmptyPoint();
  ok("P8.36: (setup) an empty canvas point exists", !!emptyPt, JSON.stringify(emptyPt));
  const a0 = portBtn("in", "out", "out").getBoundingClientRect();
  portBtn("in", "out", "out").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: a0.left + a0.width / 2, clientY: a0.top + a0.height / 2, pointerId: 8 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: a0.left + a0.width / 2 + 30, clientY: a0.top + a0.height / 2 + 30, pointerId: 8 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: emptyPt.x, clientY: emptyPt.y, pointerId: 8 }));
  await sleep(20);
  const ghostEmpty = !$("wb-ghost").classList.contains("hidden");
  window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: emptyPt.x, clientY: emptyPt.y, pointerId: 8 }));
  await sleep(100);
  ok("P8.36: dropping on empty canvas cancels silently", ghostEmpty && updCalls().length === nUpd && $("wb-edit-error").classList.contains("hidden") && $("wb-ghost").classList.contains("hidden") && wb.drag === null, updCalls().length - nUpd);

  // 7) a sub-threshold move is a plain click, never a drag
  nUpd = updCalls().length;
  const p0 = portBtn("in", "out", "out").getBoundingClientRect();
  portBtn("in", "out", "out").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: p0.left + p0.width / 2, clientY: p0.top + p0.height / 2, pointerId: 9 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: p0.left + p0.width / 2 + 3, clientY: p0.top + p0.height / 2 + 2, pointerId: 9 }));
  await sleep(10);
  const ghostSmall = !$("wb-ghost").classList.contains("hidden");
  window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: p0.left + p0.width / 2 + 3, clientY: p0.top + p0.height / 2 + 2, pointerId: 9 }));
  await sleep(60);
  ok("P8.36: a sub-threshold move never shows the ghost and links nothing", !ghostSmall && updCalls().length === nUpd && wb.drag === null, ghostSmall + " / " + (updCalls().length - nUpd));

  // 8) Escape cancels an in-flight drag
  const p1 = portBtn("in", "out", "out").getBoundingClientRect();
  portBtn("in", "out", "out").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: p1.left + p1.width / 2, clientY: p1.top + p1.height / 2, pointerId: 10 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: p1.left + p1.width / 2 + 40, clientY: p1.top + p1.height / 2 + 40, pointerId: 10 }));
  await sleep(20);
  const ghostEsc = !$("wb-ghost").classList.contains("hidden");
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  await sleep(40);
  ok("P8.36: Escape cancels an in-flight port drag", ghostEsc && wb.drag === null && $("wb-ghost").classList.contains("hidden") && updCalls().length === nUpd && !document.body.classList.contains("port-dragging"), ghostEsc + " / " + wb.drag);

  // 8b) the click the browser fires right after a drag is swallowed (mutePortClick) — rev55 NOTE 7
  const pm = portBtn("video", "video", "out");
  const pmr = pm.getBoundingClientRect();
  const pcx = pmr.left + pmr.width / 2;
  const pcy = pmr.top + pmr.height / 2;
  pm.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: pcx, clientY: pcy, pointerId: 11 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, clientX: pcx + 30, clientY: pcy + 30, pointerId: 11 }));
  await sleep(10);
  window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, clientX: pcx + 30, clientY: pcy + 30, pointerId: 11 }));
  // same task as pointerup: the synthetic click a real browser emits next must be ignored
  portBtn("video", "video", "out").dispatchEvent(new MouseEvent("click", { bubbles: true }));
  const mutedNow = wb.portClickMuted === true;
  await sleep(30);
  const afterMute = wb.linkFrom;
  portBtn("video", "video", "out").click();
  await sleep(20);
  const armedAfterMute = !!(wb.linkFrom && wb.linkFrom.node === "video" && wb.linkFrom.port === "video");
  wb.linkFrom = null;
  wb.editError = "";
  renderProject();
  await sleep(20);
  ok("P8.36: the click that follows a drag is muted, the next click links", mutedNow && afterMute === null && armedAfterMute, mutedNow + " / " + JSON.stringify(afterMute) + " / " + armedAfterMute);

  // 9) dragging a port never moves the card itself (the canvas geometry stays put)
  ok("P8.36: port drags left every card exactly where it was", (() => {
    const c = document.querySelector('.node-card[data-node-id="video"]');
    return c.style.left === lay.video.x + "px" && c.style.top === lay.video.y + "px";
  })(), (() => { const c = document.querySelector('.node-card[data-node-id="video"]'); return c.style.left + "," + c.style.top + " vs " + lay.video.x + "," + lay.video.y; })());

  // ---- progress bar driven by node.video_task events
  wb.events.push({ id: "ev-vid-1", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d processing 40%" });
  renderProject();
  await sleep(20);
  const bar1 = document.querySelector('.node-card[data-node-id="video"] .node-progress-bar');
  const txt1 = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: progress bar renders from node.video_task (40%)", !!bar1 && bar1.style.width === "40%" && !!txt1 && txt1.textContent === "processing 40%", (bar1 && bar1.style.width) + " / " + (txt1 && txt1.textContent));
  wb.events.push({ id: "ev-vid-2", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d completed: v-vt-1a2b3c4d-1.mp4" });
  renderProject();
  await sleep(20);
  const bar2 = document.querySelector('.node-card[data-node-id="video"] .node-progress-bar');
  const txt2 = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: the newest event wins — completed → 100%", !!bar2 && bar2.style.width === "100%" && !!txt2 && txt2.textContent === "completed 100%", (bar2 && bar2.style.width) + " / " + (txt2 && txt2.textContent));
  wb.events.push({ id: "ev-vid-3", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d interrupted (app restarted mid-task)" });
  renderProject();
  await sleep(20);
  const bar3 = document.querySelector('.node-card[data-node-id="video"] .node-progress-bar');
  const txt3 = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: an interrupted task shows the status without a percentage", !!bar3 && bar3.style.width === "0%" && !!txt3 && txt3.textContent === "interrupted", (bar3 && bar3.style.width) + " / " + (txt3 && txt3.textContent));
  ok("P8.36: (invariant) only video_generate cards render a progress bar, so compose has none", !document.querySelector('.node-card[data-node-id="compose"] .node-progress'));
  // rev55 NOTE 4: keywords beat the percentage regex, and a submit-busy event is its own state
  wb.events.push({ id: "ev-vid-3b", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d submit busy, retrying: site overloaded (503)" });
  renderProject();
  await sleep(20);
  const barBusy = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: a submit-busy event shows busy instead of falling back to an older event", !!barBusy && barBusy.textContent === "busy", barBusy && barBusy.textContent);
  wb.events.push({ id: "ev-vid-3d", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d cancelled 40%" });
  renderProject();
  await sleep(20);
  const barCan = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: a cancelled tick shows the cancelled status without a percentage", !!barCan && barCan.textContent === "cancelled", barCan && barCan.textContent);
  wb.events.push({ id: "ev-vid-3c", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "video", botId: "bot-1", text: "vt-1a2b3c4d failed: config: ffmpeg exited with 30%" });
  renderProject();
  await sleep(20);
  const barFail = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: a failed text ending in a percent is not read as a progress tick", !!barFail && barFail.textContent === "failed", barFail && barFail.textContent);  wb.events.push({ id: "ev-vid-4", projectId: vpId, ts: Date.now(), type: "node.video_task", taskId: "compose", botId: null, text: "composed c-compose-1.mp4 (1080x1920, cover)" });
  renderProject();
  await sleep(20);
  const vidTxtAfterCompose = document.querySelector('.node-card[data-node-id="video"] .node-progress-text');
  ok("P8.36: a compose event renders no bar on the compose card and never bleeds into the video_generate bar", !document.querySelector('.node-card[data-node-id="compose"] .node-progress') && !!vidTxtAfterCompose && vidTxtAfterCompose.textContent === "failed", vidTxtAfterCompose && vidTxtAfterCompose.textContent);

  // ---- video output text on the card (file name instead of a raw JSON blob)
  wb.graphState = { projectId: vpId, runs: {} };
  wb.graphState.runs.video = {
    nodeId: "video", state: "done", attempt: 1, maxAttempts: 2,
    output: { status: "completed", file: "v-vt-1a2b3c4d-1.mp4", video: { status: "completed", progress: 100, file: "v-vt-1a2b3c4d-1.mp4" } },
    error: null,
  };
  renderProject();
  await sleep(20);
  const vOut = document.querySelector('.node-card[data-node-id="video"] .node-out');
  ok("P8.36: a completed video card shows its mp4 file name", !!vOut && vOut.textContent === "v-vt-1a2b3c4d-1.mp4", vOut && vOut.textContent);

  // ---- <video> preview for mp4 artifacts (and the text preview still works)
  wb.artifacts.push({ name: "v-vt-1a2b3c4d-1.mp4", bytes: 14, modifiedMs: 3 });
  wb.artifacts.push({ name: "notes.md", bytes: 5, modifiedMs: 2 });
  renderProject();
  await sleep(20);
  const artLi = (name) => [...document.querySelectorAll("#wb-artifacts li")].find((li) => li.textContent.indexOf(name) >= 0);
  const mp4Li = artLi("v-vt-1a2b3c4d-1.mp4");
  ok("P8.36: the mp4 artifact is listed", !!mp4Li, document.querySelector("#wb-artifacts").textContent);
  const mediaBefore = window.__calls.filter((c) => c.cmd === "project_artifact_media").length;
  mp4Li.click();
  await sleep(180);
  const mediaCall = window.__calls.filter((c) => c.cmd === "project_artifact_media").pop();
  ok("P8.36: clicking an mp4 calls project_artifact_media(projectId, name)", window.__calls.filter((c) => c.cmd === "project_artifact_media").length === mediaBefore + 1 && !!mediaCall && mediaCall.args.projectId === vpId && mediaCall.args.name === "v-vt-1a2b3c4d-1.mp4", JSON.stringify(mediaCall && mediaCall.args));
  const vEl = $("wb-preview-video");
  ok("P8.36: the preview opens the video stage (text pane hidden)", !$("wb-preview").classList.contains("hidden") && !$("wb-preview-stage").classList.contains("hidden") && $("wb-preview-text").classList.contains("hidden"), $("wb-preview-stage").className + " / " + $("wb-preview-text").className);
  ok("P8.36: the video element plays a blob URL and shows the artifact name", String(vEl.src).indexOf("blob:") === 0 && $("wb-preview-name").textContent === "v-vt-1a2b3c4d-1.mp4", vEl.src + " / " + $("wb-preview-name").textContent);
  ok("P8.36: the video element is object-fit: contain (never stretched)", getComputedStyle(vEl).objectFit === "contain", getComputedStyle(vEl).objectFit);
  $("wb-preview-close").click();
  await sleep(40);
  ok("P8.36: closing the preview unloads the video and revokes the blob URL", $("wb-preview").classList.contains("hidden") && $("wb-preview-stage").classList.contains("hidden") && !vEl.getAttribute("src") && wb.previewUrl === null, String(vEl.getAttribute("src")) + " / " + wb.previewUrl);
  const mdLi = artLi("notes.md");
  mdLi.click();
  await sleep(150);
  ok("P8.36: a .md artifact still previews as text (stage hidden)", !$("wb-preview").classList.contains("hidden") && $("wb-preview-stage").classList.contains("hidden") && !$("wb-preview-text").classList.contains("hidden") && $("wb-preview-name").textContent === "notes.md", $("wb-preview-stage").className + " / " + $("wb-preview-name").textContent);
  $("wb-preview-close").click();
  await sleep(30);

  // ---- P8.39: artifacts above MAX_MEDIA_BYTES come back as assetPath and load through convertFileSrc
  window.__db.bigMedia["v-big-1.mp4"] = 13400000;
  wb.artifacts.push({ name: "v-big-1.mp4", bytes: 13400000, modifiedMs: 4 });
  renderProject();
  await sleep(20);
  const bigLi = artLi("v-big-1.mp4");
  ok("P8.39: an oversized mp4 artifact is listed", !!bigLi, document.querySelector("#wb-artifacts").textContent);
  bigLi.click();
  await sleep(180);
  const bigCall = window.__calls.filter((c) => c.cmd === "project_artifact_media").pop();
  const bigOut = window.__lastMedia || {};
  ok("P8.39: the oversized mp4 is fetched by name and the backend answers with an assetPath (no base64)", !!bigCall && bigCall.args.projectId === vpId && bigCall.args.name === "v-big-1.mp4" && typeof bigOut.assetPath === "string" && !bigOut.base64 && bigOut.bytes === 13400000, JSON.stringify(bigOut));
  ok("P8.39: the <video> loads through the asset protocol URL and creates no blob URL", String(vEl.src).indexOf("http://asset.localhost/") === 0 && decodeURIComponent(vEl.src).indexOf("v-big-1.mp4") > 0 && wb.previewUrl === null, vEl.src + " / " + wb.previewUrl);
  ok("P8.39: the oversized preview keeps the name and object-fit: contain", $("wb-preview-name").textContent === "v-big-1.mp4" && getComputedStyle(vEl).objectFit === "contain", $("wb-preview-name").textContent + " / " + getComputedStyle(vEl).objectFit);
  $("wb-preview-close").click();
  await sleep(40);
  ok("P8.39: closing the oversized preview unloads the video and leaves previewUrl null", $("wb-preview").classList.contains("hidden") && $("wb-preview-stage").classList.contains("hidden") && !vEl.getAttribute("src") && wb.previewUrl === null, String(vEl.getAttribute("src")) + " / " + wb.previewUrl);

  // ---- back to accounts tab
  document.querySelector('.tab[data-tab="accounts"]').click();
  await sleep(80);
  ok("accounts tab restored", !$("pane-accounts").classList.contains("hidden") && $("workbench").classList.contains("hidden"));
  ok("accounts_set_visible(true) called", window.__calls.some((c) => c.cmd === "accounts_set_visible" && c.args.visible === true));
  // ---- accounts: 原仓库账号卡片功能设置（颜色头像 / 置顶·静音·分组徽标 / 备注·host 副标题 / 右键·⚙ 编辑设置）
  const acctCards = () => Array.from(document.querySelectorAll("#account-list .account-item"));
  const firstCard = acctCards()[0];
  ok("accounts: card avatar uses color swatch", !!firstCard.querySelector(".acct-avatar") && firstCard.querySelector(".acct-avatar").dataset.color === "sage", firstCard.querySelector(".acct-avatar") && firstCard.querySelector(".acct-avatar").dataset.color);
  ok("accounts: card avatar shows initial", firstCard.querySelector(".acct-avatar").textContent === "阿", firstCard.querySelector(".acct-avatar").textContent);
  ok("accounts: subtitle falls back to host when note empty", firstCard.querySelector(".url").textContent === "muse.ai", firstCard.querySelector(".url").textContent);
  ok("accounts: card carries context-menu hint title", firstCard.title.indexOf("右键打开账号菜单") >= 0, firstCard.title);

  // 右键弹出账号菜单（原仓库 electron/menu.ts），选「编辑账号设置…」后字段回填原值
  firstCard.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 110, clientY: 70 }));
  const firstMenu = $("account-menu");
  ok("accounts: contextmenu opens the account menu", !firstMenu.classList.contains("hidden") && firstMenu.querySelectorAll(".ctx-item").length === 8 && firstMenu.querySelectorAll(".ctx-sep").length === 3, firstMenu.className + " / " + firstMenu.querySelectorAll(".ctx-item").length);
  const firstMenuLabels = Array.from(firstMenu.querySelectorAll(".ctx-item")).map((b) => b.textContent).join("|");
  ok("accounts: menu lists the eight ported items in order", firstMenuLabels === "刷新当前账号|静音此账号|置顶防休眠|休眠释放内存|复制备注|编辑账号设置…|清除此账号登录缓存…|删除账号…", firstMenuLabels);
  ok("accounts: menu copy-note disabled while the note is empty", firstMenu.querySelector('[data-action="copy-note"]').disabled === true, firstMenu.querySelector('[data-action="copy-note"]').className);
  firstMenu.querySelector('[data-action="edit"]').click();
  ok("accounts: menu edit opens the edit form", !$("account-form").classList.contains("hidden"), $("account-form").className);
  ok("accounts: account menu hidden after choosing edit", firstMenu.classList.contains("hidden"), firstMenu.className);
  ok("accounts: edit form title", $("account-form-title").textContent === "编辑「阿墨」", $("account-form-title").textContent);
  ok("accounts: edit form submit label", $("btn-account-submit").textContent === "保存", $("btn-account-submit").textContent);
  ok("accounts: edit form prefills", $("f-url").value === "https://muse.ai" && $("f-color").value === "sage" && $("f-zoom").value === "1" && $("f-ua").value === "auto" && !$("f-pinned").checked, $("f-url").value + "|" + $("f-color").value + "|" + $("f-zoom").value + "|" + $("f-ua").value);
  ok("accounts: custom UA hidden unless custom", $("f-custom-ua").classList.contains("hidden"));

  // 改设置并保存 → update_account 带全部原仓库字段
  $("f-name").value = "阿墨改";
  $("f-note").value = "主号";
  $("f-group").value = "工作";
  $("f-color").value = "rose";
  $("f-zoom").value = "1.25";
  $("f-pinned").checked = true;
  $("f-muted").checked = true;
  $("f-ua").value = "custom";
  $("f-ua").dispatchEvent(new Event("change"));
  ok("accounts: custom UA field shown for custom", !$("f-custom-ua").classList.contains("hidden"));
  $("f-custom-ua").value = "MyUA/1.0";
  $("account-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  await sleep(40);
  const updAcct = window.__calls.filter((c) => c.cmd === "update_account").pop();
  const upd = updAcct && updAcct.args;
  ok("accounts: update_account called with id", !!upd && upd.id === "acc-1", JSON.stringify(upd && upd.id));
  ok("accounts: update_account patch carries original settings", !!upd && upd.patch.name === "阿墨改" && upd.patch.note === "主号" && upd.patch.group === "工作" && upd.patch.color === "rose" && upd.patch.zoomFactor === 1.25 && upd.patch.pinned === true && upd.patch.muted === true && upd.patch.userAgentMode === "custom" && upd.patch.customUserAgent === "MyUA/1.0", JSON.stringify(upd && upd.patch));
  ok("accounts: form hidden after save", $("account-form").classList.contains("hidden"));
  const card2 = acctCards()[0];
  ok("accounts: card subtitle shows note", card2.querySelector(".url").textContent === "主号", card2.querySelector(".url").textContent);
  const badges = Array.from(card2.querySelectorAll(".acct-badge")).map((b) => b.textContent).join("|");
  ok("accounts: card shows pin / mute / group badges", badges === "置顶|静音|工作", badges);
  ok("accounts: card avatar recolored", card2.querySelector(".acct-avatar").dataset.color === "rose" && card2.querySelector(".acct-avatar").style.background !== firstCard.querySelector(".acct-avatar").style.background, card2.querySelector(".acct-avatar").dataset.color);

  // ⚙ 按钮打开编辑，取消不发 update_account
  const updBefore = window.__calls.filter((c) => c.cmd === "update_account").length;
  card2.querySelector(".row-actions button").click();
  ok("accounts: gear opens edit form", !$("account-form").classList.contains("hidden") && $("account-form-title").textContent === "编辑「阿墨改」", $("account-form-title").textContent);
  $("btn-cancel-add").click();
  ok("accounts: cancel hides form without update", $("account-form").classList.contains("hidden") && window.__calls.filter((c) => c.cmd === "update_account").length === updBefore);

  // ＋ 新建账号：默认「新建账号/创建」，提交带新字段的 draft
  $("btn-add").click();
  ok("accounts: add opens create form", !$("account-form").classList.contains("hidden") && $("account-form-title").textContent === "新建账号" && $("btn-account-submit").textContent === "创建", $("account-form-title").textContent + "/" + $("btn-account-submit").textContent);
  $("f-name").value = "muse-C";
  $("f-url").value = "muse.ai";
  $("f-color").value = "sky";
  $("f-zoom").value = "1.5";
  $("account-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  await sleep(40);
  const newAcct = window.__calls.filter((c) => c.cmd === "create_account").pop();
  ok("accounts: create_account draft carries color + zoom", !!newAcct && newAcct.args.draft.color === "sky" && newAcct.args.draft.zoomFactor === 1.5 && newAcct.args.draft.userAgentMode === "auto", JSON.stringify(newAcct && newAcct.args.draft));
  ok("accounts: new account card appended", acctCards().length === 2 && acctCards()[1].querySelector(".name").textContent === "muse-C", acctCards().length);

  // ---- accounts: 分组筛选条 + 休眠本组 + 拖拽排序（原仓库 Sidebar.tsx）
  const addAcct = async (name, group) => {
    $("btn-add").click();
    $("f-name").value = name;
    $("f-url").value = "muse.ai";
    $("f-group").value = group || "";
    $("account-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await sleep(40);
  };
  await addAcct("muse-D", "工作");
  await addAcct("muse-E", "个人");
  const chipTexts = () => Array.from(document.querySelectorAll("#group-filter .group-chip")).map((b) => b.textContent).join("|");
  const cardNames = () => acctCards().map((li) => li.querySelector(".name").textContent).join("|");
  ok("accounts: group filter strip shows all / groups / ungrouped", !$("group-filter").classList.contains("hidden") && chipTexts() === "全部|工作|个人|未分组", chipTexts());
  ok("accounts: drag enabled on account cards", acctCards().every((li) => li.draggable === true));

  $("group-filter").querySelector('[data-filter="工作"]').click();
  await sleep(20);
  ok("accounts: group chip filters to that group", cardNames() === "阿墨改|muse-D", cardNames());
  ok("accounts: selected chip marked on and moon button shown", $("group-filter").querySelector('[data-filter="工作"]').classList.contains("on") && !!$("group-filter").querySelector('[data-action="hibernate-group"]'));

  $("group-filter").querySelector('[data-filter="__UNGROUPED__"]').click();
  await sleep(20);
  ok("accounts: ungrouped chip filters ungrouped accounts", cardNames() === "muse-C", cardNames());
  $("group-filter").querySelector('[data-action="hibernate-group"]').click();
  await sleep(40);
  const hbGroup = window.__calls.filter((c) => c.cmd === "hibernate_group").pop();
  ok("accounts: group hibernate of ungrouped passes empty group", !!hbGroup && hbGroup.args.group === "", JSON.stringify(hbGroup && hbGroup.args));

  $("group-filter").querySelector('[data-filter="个人"]').click();
  await sleep(20);
  ok("accounts: personal chip filters to muse-E", cardNames() === "muse-E", cardNames());
  $("group-filter").querySelector('[data-action="hibernate-group"]').click();
  await sleep(40);
  const hbGroup2 = window.__calls.filter((c) => c.cmd === "hibernate_group").pop();
  ok("accounts: group hibernate passes the selected group", !!hbGroup2 && hbGroup2.args.group === "个人", JSON.stringify(hbGroup2 && hbGroup2.args));

  $("group-filter").querySelector('[data-filter="个人"]').click();
  await sleep(20);
  acctCards()[0].querySelector(".row-actions button").click();
  $("f-group").value = "工作";
  $("account-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  await sleep(40);
  ok("accounts: vanished group filter falls back to all", cardNames() === "阿墨改|muse-C|muse-D|muse-E" && chipTexts() === "全部|工作|未分组" && $("group-filter").querySelector('[data-filter="__ALL__"]').classList.contains("on"), cardNames() + " / " + chipTexts());

  const dt = new DataTransfer();
  const srcCard = document.querySelector('#account-list [data-account-id="acc-4"]');
  const dstCard = document.querySelector('#account-list [data-account-id="acc-1"]');
  srcCard.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: dt }));
  ok("accounts: dragstart marks the dragged card", srcCard.classList.contains("dragging"), srcCard.className);
  dstCard.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt }));
  ok("accounts: dragover marks the drop target", dstCard.classList.contains("drag-over"), dstCard.className);
  dstCard.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
  await sleep(60);
  const reorder = window.__calls.filter((c) => c.cmd === "reorder_accounts").pop();
  ok("accounts: drop invokes reorder_accounts with moved id first", !!reorder && JSON.stringify(reorder.args.orderedIds) === JSON.stringify(["acc-4", "acc-1", "acc-2", "acc-3"]), JSON.stringify(reorder && reorder.args.orderedIds));
  ok("accounts: cards re-render in the new order", cardNames() === "muse-E|阿墨改|muse-C|muse-D", cardNames());
  ok("accounts: drag state cleared after drop", acctCards().every((li) => !li.classList.contains("dragging") && !li.classList.contains("drag-over")));

  // ---- accounts: 右键账号菜单其余项（原仓库 electron/menu.ts：刷新 / 复制备注 / 清缓存 / 删除）
  const menuEl = $("account-menu");
  const cardOf = (id) => document.querySelector('#account-list [data-account-id="' + id + '"]');
  const menuItem = (action) => menuEl.querySelector('.ctx-item[data-action="' + action + '"]');
  let clipboardText = null;
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: (t) => { clipboardText = String(t); return Promise.resolve(); } },
  });

  // 无备注的活跃账号：复制备注禁用；「刷新当前账号」调 reload_account
  cardOf("acc-3").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 140, clientY: 92 }));
  ok("accounts: menu opens at the pointer", !menuEl.classList.contains("hidden") && menuEl.style.left === "140px" && menuEl.style.top === "92px", menuEl.style.left + "," + menuEl.style.top);
  ok("accounts: copy-note disabled for an account without a note", menuItem("copy-note").disabled === true);
  ok("accounts: reload enabled for a live account", menuItem("reload").disabled === false);
  const reloadBefore = window.__calls.filter((c) => c.cmd === "reload_account").length;
  menuItem("reload").click();
  await sleep(30);
  const reloadCall = window.__calls.filter((c) => c.cmd === "reload_account").pop();
  ok("accounts: menu reload invokes reload_account for that account", window.__calls.filter((c) => c.cmd === "reload_account").length === reloadBefore + 1 && !!reloadCall && reloadCall.args.id === "acc-3", JSON.stringify(reloadCall && reloadCall.args));
  ok("accounts: menu closes after reload", menuEl.classList.contains("hidden"));

  // 有备注的账号：复制备注写入剪贴板
  cardOf("acc-1").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 80 }));
  ok("accounts: copy-note enabled when the account has a note", menuItem("copy-note").disabled === false);
  menuItem("copy-note").click();
  await sleep(30);
  ok("accounts: copy note writes the account note to the clipboard", clipboardText === "主号", String(clipboardText));

  // 清缓存：取消时不发调用；确认后调 clear_account_data 并渲染为休眠
  const clearBefore = window.__calls.filter((c) => c.cmd === "clear_account_data").length;
  window.confirm = () => false;
  cardOf("acc-3").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 140 }));
  menuItem("clear-data").click();
  await sleep(30);
  ok("accounts: cancelling the clear-cache confirm invokes nothing", window.__calls.filter((c) => c.cmd === "clear_account_data").length === clearBefore && !cardOf("acc-3").classList.contains("hibernated"), cardOf("acc-3").className);
  window.confirm = () => true;
  cardOf("acc-3").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 140 }));
  menuItem("clear-data").click();
  await sleep(40);
  const clearCall = window.__calls.filter((c) => c.cmd === "clear_account_data").pop();
  ok("accounts: confirming clear cache invokes clear_account_data for that account", window.__calls.filter((c) => c.cmd === "clear_account_data").length === clearBefore + 1 && !!clearCall && clearCall.args.id === "acc-3", JSON.stringify(clearCall && clearCall.args));
  ok("accounts: cleared account re-renders as hibernated", cardOf("acc-3").classList.contains("hibernated"), cardOf("acc-3").className);

  // 休眠账号刷新项禁用；指针越界时菜单夹回视口；点外部 / Esc 关闭菜单
  cardOf("acc-3").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5000, clientY: 5000 }));
  ok("accounts: reload disabled for a hibernated account", menuItem("reload").disabled === true);
  const mrect = menuEl.getBoundingClientRect();
  ok("accounts: menu position clamps to the viewport", parseFloat(menuEl.style.left) + mrect.width <= window.innerWidth && parseFloat(menuEl.style.top) + mrect.height <= window.innerHeight && parseFloat(menuEl.style.left) >= 0 && parseFloat(menuEl.style.top) >= 0, menuEl.style.left + "," + menuEl.style.top + " " + mrect.width + "x" + mrect.height);
  document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
  ok("accounts: mousedown outside closes the account menu", menuEl.classList.contains("hidden"));
  cardOf("acc-1").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 80 }));
  ok("accounts: menu reopens for the Escape check", !menuEl.classList.contains("hidden"));
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  ok("accounts: Escape closes the account menu", menuEl.classList.contains("hidden"));

  // 删除账号…：确认后调 delete_account 并移除卡片
  const delBefore = window.__calls.filter((c) => c.cmd === "delete_account").length;
  cardOf("acc-2").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 200 }));
  ok("accounts: delete item carries the danger style", menuItem("delete").classList.contains("danger"), menuItem("delete").className);
  menuItem("delete").click();
  await sleep(40);
  const delCall = window.__calls.filter((c) => c.cmd === "delete_account").pop();
  ok("accounts: menu delete invokes delete_account for that account", window.__calls.filter((c) => c.cmd === "delete_account").length === delBefore + 1 && !!delCall && delCall.args.id === "acc-2", JSON.stringify(delCall && delCall.args));
  ok("accounts: deleted card is removed from the list", !cardOf("acc-2") && acctCards().length === 3, acctCards().length);

  // ---- accounts: 右键菜单开关项（静音 / 置顶 / 休眠·唤醒；原仓库 electron/menu.ts）
  const badgeTexts = (id) => Array.from(cardOf(id).querySelectorAll(".acct-badge")).map((b) => b.textContent).join("|");
  const lastUpdate = () => window.__calls.filter((c) => c.cmd === "update_account").pop();
  const openMenuOn = (id) => cardOf(id).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 130, clientY: 110 }));

  // acc-1 当前 pinned + muted 且在运行中：三项标签反映状态
  openMenuOn("acc-1");
  ok("accounts: menu mute label reflects the muted account", menuItem("mute").textContent === "取消静音", menuItem("mute").textContent);
  ok("accounts: menu pin label reflects the pinned account", menuItem("pin").textContent === "取消防休眠置顶", menuItem("pin").textContent);
  ok("accounts: menu sleep label for a live account", menuItem("sleep").textContent === "休眠释放内存", menuItem("sleep").textContent);
  ok("accounts: menu toggle items are enabled", !menuItem("mute").disabled && !menuItem("pin").disabled && !menuItem("sleep").disabled);

  // 静音开关：update_account 只带 muted:false → 徽标消失；再开回来
  const unmuteBefore = window.__calls.filter((c) => c.cmd === "update_account").length;
  menuItem("mute").click();
  await sleep(30);
  const unmuteCall = lastUpdate();
  ok("accounts: menu mute toggles muted off via update_account", window.__calls.filter((c) => c.cmd === "update_account").length === unmuteBefore + 1 && !!unmuteCall && unmuteCall.args.id === "acc-1" && JSON.stringify(unmuteCall.args.patch) === '{"muted":false}', JSON.stringify(unmuteCall && unmuteCall.args));
  ok("accounts: card drops the mute badge after unmute", badgeTexts("acc-1").indexOf("静音") < 0, badgeTexts("acc-1"));
  openMenuOn("acc-1");
  ok("accounts: menu mute label flips to 静音此账号", menuItem("mute").textContent === "静音此账号", menuItem("mute").textContent);
  menuItem("mute").click();
  await sleep(30);
  const remuteCall = lastUpdate();
  ok("accounts: menu mute turns muted back on", !!remuteCall && JSON.stringify(remuteCall.args.patch) === '{"muted":true}' && badgeTexts("acc-1").indexOf("静音") >= 0, JSON.stringify(remuteCall && remuteCall.args) + " / " + badgeTexts("acc-1"));

  // 置顶开关：取消防休眠置顶 → pinned:false、徽标「置顶」消失；再置顶
  openMenuOn("acc-1");
  menuItem("pin").click();
  await sleep(30);
  const unpinCall = lastUpdate();
  ok("accounts: menu pin toggles pinned off via update_account", !!unpinCall && unpinCall.args.id === "acc-1" && JSON.stringify(unpinCall.args.patch) === '{"pinned":false}' && badgeTexts("acc-1").indexOf("置顶") < 0 && !cardOf("acc-1").classList.contains("pinned"), JSON.stringify(unpinCall && unpinCall.args) + " / " + badgeTexts("acc-1"));
  openMenuOn("acc-1");
  ok("accounts: menu pin label flips to 置顶防休眠", menuItem("pin").textContent === "置顶防休眠", menuItem("pin").textContent);
  menuItem("pin").click();
  await sleep(30);
  const repinCall = lastUpdate();
  ok("accounts: menu pin turns pinned back on", !!repinCall && JSON.stringify(repinCall.args.patch) === '{"pinned":true}' && badgeTexts("acc-1").indexOf("置顶") >= 0 && cardOf("acc-1").classList.contains("pinned"), JSON.stringify(repinCall && repinCall.args) + " / " + badgeTexts("acc-1"));

  // 休眠：hibernate_account 后卡片休眠、菜单关闭；再开菜单出「唤醒账号」、刷新禁用；唤醒调 activate_account
  openMenuOn("acc-1");
  const hibBefore = window.__calls.filter((c) => c.cmd === "hibernate_account").length;
  menuItem("sleep").click();
  await sleep(30);
  const hibCall = window.__calls.filter((c) => c.cmd === "hibernate_account").pop();
  ok("accounts: menu sleep invokes hibernate_account for that account", window.__calls.filter((c) => c.cmd === "hibernate_account").length === hibBefore + 1 && !!hibCall && hibCall.args.id === "acc-1" && menuEl.classList.contains("hidden"), JSON.stringify(hibCall && hibCall.args));
  ok("accounts: hibernated card after menu sleep", cardOf("acc-1").classList.contains("hibernated"), cardOf("acc-1").className);
  openMenuOn("acc-1");
  ok("accounts: hibernated account menu offers 唤醒账号", menuItem("sleep").textContent === "唤醒账号" && menuItem("reload").disabled === true, menuItem("sleep").textContent + " / reloadDisabled=" + menuItem("reload").disabled);
  const actBefore = window.__calls.filter((c) => c.cmd === "activate_account").length;
  menuItem("sleep").click();
  await sleep(30);
  const actCall = window.__calls.filter((c) => c.cmd === "activate_account").pop();
  ok("accounts: menu wake invokes activate_account for that account", window.__calls.filter((c) => c.cmd === "activate_account").length === actBefore + 1 && !!actCall && actCall.args.id === "acc-1", JSON.stringify(actCall && actCall.args));
  ok("accounts: woken card is no longer hibernated", !cardOf("acc-1").classList.contains("hibernated"), cardOf("acc-1").className);
  openMenuOn("acc-1");
  ok("accounts: woken account menu returns to 休眠释放内存", menuItem("sleep").textContent === "休眠释放内存" && menuItem("reload").disabled === false, menuItem("sleep").textContent + " / reloadDisabled=" + menuItem("reload").disabled);

  // ---- P8.47: 「聊天」 tab — native chat window over the bound account's webview
  ok(
    "chat: tab button exists",
    !!document.querySelector('.tab[data-tab="chat"]') && document.querySelector('.tab[data-tab="chat"]').textContent === "聊天",
    document.querySelector('.tab[data-tab="chat"]') && document.querySelector('.tab[data-tab="chat"]').textContent
  );
  ok("chat: section hidden before switching", $("chat").classList.contains("hidden"));
  const visFalseBeforeChat = window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === false).length;
  document.querySelector('.tab[data-tab="chat"]').click();
  for (let i = 0; i < 150 && $("chat-stream").querySelectorAll(".chat-msg").length === 0; i++) await sleep(20);
  ok("chat: section visible on chat tab", !$("chat").classList.contains("hidden"));
  ok("chat: workbench hidden on chat tab", $("workbench").classList.contains("hidden"));
  ok("chat: account list stays in the sidebar", !$("pane-accounts").classList.contains("hidden"));
  const visFalseNew = window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === false).slice(visFalseBeforeChat);
  ok(
    "chat: entering the chat tab hides the account webviews (switchTab + enterChat, both visible:false)",
    visFalseNew.length === 2 && visFalseNew.every((c) => c.args.visible === false),
    visFalseNew.length + " new call(s)"
  );
  ok(
    "chat: binds to the active account",
    $("chat-name").textContent === "阿墨改" && $("chat-account-chip").textContent === "阿墨改",
    $("chat-name").textContent + " / " + $("chat-account-chip").textContent
  );
  ok(
    "chat: profile shows connected",
    $("chat-status").textContent === "已连接" && $("chat-status").classList.contains("on"),
    $("chat-status").textContent + " / " + $("chat-status").className
  );
  const chatExtracts = () => window.__calls.filter((c) => c.cmd === "theater_extract_conversation");
  ok(
    "chat: conversation pulled via theater_extract_conversation",
    chatExtracts().length >= 1 && chatExtracts()[0].args.accountId === "acc-1" && chatExtracts()[0].args.maxMessages === 30 && chatExtracts()[0].args.maxChars === 12000,
    JSON.stringify(chatExtracts()[0] && chatExtracts()[0].args)
  );
  ok(
    "chat: stream shows the extracted messages",
    $("chat-stream").querySelectorAll(".chat-msg").length === 2 && $("chat-stream").textContent.indexOf("在的，今天想做什么") >= 0,
    $("chat-stream").querySelectorAll(".chat-msg").length
  );
  ok(
    "chat: message roles are rendered as bubbles",
    $("chat-stream").querySelectorAll(".chat-msg.user").length === 1 && $("chat-stream").querySelectorAll(".chat-msg.assistant").length === 1,
    $("chat-stream").querySelectorAll(".chat-msg.user").length + "/" + $("chat-stream").querySelectorAll(".chat-msg.assistant").length
  );
  const railBtns = Array.from(document.querySelectorAll("#chat-rail .rail-btn"));
  ok(
    "chat: rail has 10 buttons in order",
    railBtns.length === 10 && railBtns.map((b) => b.dataset.rail).join(",") === "chat,search,notes,tips,tasks,notify,apps,newchat,export,menu",
    railBtns.map((b) => b.dataset.rail).join(",")
  );
  ok("chat: every rail button has a title + aria-label", railBtns.every((b) => !!b.title && !!b.getAttribute("aria-label")));
  ok("chat: chat rail button is the active one", document.querySelector('#chat-rail .rail-btn[data-rail="chat"]').classList.contains("active"));

  // search rail: filters the extracted messages, Escape goes back
  document.querySelector('#chat-rail .rail-btn[data-rail="search"]').click();
  ok(
    "chat: search rail reveals the search bar",
    !$("chat-searchbar").classList.contains("hidden") && $("chat-search-count").textContent === "2 条",
    $("chat-search-count").textContent
  );
  $("chat-search").value = "在的";
  $("chat-search").dispatchEvent(new Event("input", { bubbles: true }));
  ok(
    "chat: search filters the stream",
    $("chat-stream").querySelectorAll(".chat-msg").length === 1 && $("chat-search-count").textContent === "1 / 2",
    $("chat-search-count").textContent + " / " + $("chat-stream").querySelectorAll(".chat-msg").length
  );
  $("chat-search").value = "没有这条";
  $("chat-search").dispatchEvent(new Event("input", { bubbles: true }));
  ok(
    "chat: search with no hit shows the empty hint",
    $("chat-stream").querySelectorAll(".chat-msg").length === 0 && $("chat-stream").textContent.indexOf("没有匹配") >= 0,
    $("chat-stream").textContent
  );
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  ok(
    "chat: Escape leaves the search rail",
    document.querySelector('#chat-rail .rail-btn[data-rail="chat"]').classList.contains("active") &&
      $("chat-searchbar").classList.contains("hidden") &&
      $("chat-stream").querySelectorAll(".chat-msg").length === 2,
    $("chat-stream").querySelectorAll(".chat-msg").length
  );

  // tips rail: sub panel with the three tips, naming the real commands
  document.querySelector('#chat-rail .rail-btn[data-rail="tips"]').click();
  ok(
    "chat: tips rail swaps the stream for the tips panel",
    !$("chat-sub").classList.contains("hidden") &&
      $("chat-stream").classList.contains("hidden") &&
      $("chat-sub").querySelectorAll(".chat-tip").length === 3 &&
      $("chat-sub").textContent.indexOf("小贴士 1") >= 0
  );
  ok(
    "chat: tips name the real theater commands",
    ["theater_extract_conversation", "theater_wait_composer", "theater_inject_message", "theater_new_side_chat", "accounts_set_visible"].every(
      (k) => $("chat-sub").textContent.indexOf(k) >= 0
    )
  );

  // tasks rail: the real project list
  document.querySelector('#chat-rail .rail-btn[data-rail="tasks"]').click();
  ok(
    "chat: tasks rail lists the real projects",
    window.__db.projects.length > 0 &&
      $("chat-sub").querySelectorAll(".chat-list li").length === window.__db.projects.length &&
      window.__db.projects.every((p) => $("chat-sub").textContent.indexOf(p.name) >= 0),
    $("chat-sub").querySelectorAll(".chat-list li").length + " vs " + window.__db.projects.length
  );

  // apps rail: the two view buttons
  document.querySelector('#chat-rail .rail-btn[data-rail="apps"]').click();
  ok(
    "chat: apps rail offers the other two tabs",
    $("chat-sub").querySelectorAll(".chat-link").length === 2 && $("chat-sub").textContent.indexOf("工作台") >= 0 && $("chat-sub").textContent.indexOf("账号") >= 0,
    $("chat-sub").querySelectorAll(".chat-link").length
  );

  // menu rail: collapse / restore the profile side
  document.querySelector('#chat-rail .rail-btn[data-rail="menu"]').click();
  ok(
    "chat: menu rail collapses the profile side",
    $("chat").classList.contains("side-off") && getComputedStyle($("chat-side")).display === "none",
    getComputedStyle($("chat-side")).display
  );
  document.querySelector('#chat-rail .rail-btn[data-rail="menu"]').click();
  ok(
    "chat: menu rail restores the profile side",
    !$("chat").classList.contains("side-off") && getComputedStyle($("chat-side")).display !== "none",
    getComputedStyle($("chat-side")).display
  );
  document.querySelector('#chat-rail .rail-btn[data-rail="chat"]').click();

  // profile side: 4 tabs fed by the real account / bot records
  const sideTab = (name) => document.querySelector('#chat-side-tabs .chat-side-tab[data-side="' + name + '"]');
  ok("chat: side panel has 4 tabs", document.querySelectorAll("#chat-side-tabs .chat-side-tab").length === 4);
  const kvVal = (box, label) => {
    const hit = Array.from(box.querySelectorAll(".chat-kv")).find((r) => r.children[0] && r.children[0].textContent === label);
    return hit && hit.children[1] ? hit.children[1].textContent : null;
  };
  ok(
    "chat: list tab shows the real tasks + history rows",
    $("chat-side-body").textContent.indexOf("预定任务") >= 0 &&
      $("chat-side-body").textContent.indexOf("历史记录") >= 0 &&
      $("chat-side-body").querySelectorAll(".chat-hist").length >= 1 &&
      window.__db.projects.slice(0, 4).every((p) => $("chat-side-body").textContent.indexOf(p.name) >= 0),
    $("chat-side-body").querySelectorAll(".chat-hist").length + " rows / " + window.__db.projects.length + " projects"
  );
  ok(
    "chat: side tabs expose aria-selected + aria-controls",
    Array.from(document.querySelectorAll("#chat-side-tabs .chat-side-tab")).every((t) => t.getAttribute("aria-controls") === "chat-side-body" && (t.getAttribute("aria-selected") === "true" || t.getAttribute("aria-selected") === "false")) &&
      sideTab("list").getAttribute("aria-selected") === "true" &&
      $("chat-side-body").getAttribute("role") === "tabpanel" &&
      $("chat-side-body").getAttribute("aria-labelledby") === "chat-side-tab-list",
    sideTab("list").getAttribute("aria-selected") + " / " + $("chat-side-body").getAttribute("aria-labelledby")
  );
  sideTab("fingerprint").click();
  ok(
    "chat: fingerprint tab shows the real UA / zoom / partition",
    $("chat-side-body").textContent.indexOf("MyUA/1.0") >= 0 &&
      $("chat-side-body").textContent.indexOf("1.25") >= 0 &&
      $("chat-side-body").textContent.indexOf("accounts/acc-1/") >= 0,
    $("chat-side-body").textContent
  );
  sideTab("shield").click();
  const acc1Rec = window.__db.accounts.find((a) => a.id === "acc-1");
  ok(
    "chat: shield tab reflects the real pin / mute / proxy values",
    !!acc1Rec && acc1Rec.pinned === true && acc1Rec.muted === true &&
      kvVal($("chat-side-body"), "置顶") === "是（不自动休眠）" &&
      kvVal($("chat-side-body"), "静音") === "是" &&
      kvVal($("chat-side-body"), "代理") === "直连" &&
      kvVal($("chat-side-body"), "窗口") === "已打开（隐藏）" &&
      sideTab("shield").getAttribute("aria-selected") === "true" &&
      sideTab("list").getAttribute("aria-selected") === "false",
    ["置顶", "静音", "代理", "窗口"].map((k) => k + "=" + kvVal($("chat-side-body"), k)).join(" | ")
  );
  sideTab("mail").click();
  const accBots = window.__db.bots.filter((b) => b.accountId === "acc-1");
  ok(
    "chat: mail tab lists the bots bound to this account",
    accBots.length > 0 && $("chat-side-body").querySelectorAll(".chat-list li").length === accBots.length,
    $("chat-side-body").querySelectorAll(".chat-list li").length + " vs " + accBots.length
  );
  sideTab("list").click();

  // composer: wait_composer -> inject(autoSend=true) -> optimistic bubble -> refresh pulls the reply
  const waitBefore = window.__calls.filter((c) => c.cmd === "theater_wait_composer").length;
  const injBefore = window.__calls.filter((c) => c.cmd === "theater_inject_message").length;
  $("chat-input").value = "帮我写一段 README";
  $("chat-composer").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  for (let i = 0; i < 150 && window.__calls.filter((c) => c.cmd === "theater_inject_message").length === injBefore; i++) await sleep(20);
  await sleep(40);
  const waitCall = window.__calls.filter((c) => c.cmd === "theater_wait_composer").pop();
  const injCall = window.__calls.filter((c) => c.cmd === "theater_inject_message").pop();
  ok(
    "chat: send waits for the composer first",
    window.__calls.filter((c) => c.cmd === "theater_wait_composer").length === waitBefore + 1 && !!waitCall && waitCall.args.accountId === "acc-1" && waitCall.args.timeoutMs === 8000,
    JSON.stringify(waitCall && waitCall.args)
  );
  ok(
    "chat: send injects with autoSend=true",
    window.__calls.filter((c) => c.cmd === "theater_inject_message").length === injBefore + 1 &&
      !!injCall && injCall.args.accountId === "acc-1" && injCall.args.text === "帮我写一段 README" && injCall.args.autoSend === true,
    JSON.stringify(injCall && injCall.args)
  );
  ok("chat: composer clears after a successful send", $("chat-input").value === "", $("chat-input").value);
  ok(
    "chat: optimistic user bubble appended",
    $("chat-stream").textContent.indexOf("帮我写一段 README") >= 0 && $("chat-banner").textContent.indexOf("已发送") >= 0,
    $("chat-banner").textContent
  );
  $("chat-refresh").click();
  for (let i = 0; i < 150 && $("chat-stream").textContent.indexOf("收到：") < 0; i++) await sleep(20);
  ok(
    "chat: refresh pulls the reply back",
    $("chat-stream").textContent.indexOf("收到：帮我写一段 README") >= 0 && $("chat-stream").querySelectorAll(".chat-msg").length === 4,
    $("chat-stream").querySelectorAll(".chat-msg").length
  );

  // failed inject -> error banner, input kept
  $("chat-input").value = "FAIL 这条应该注入失败";
  $("chat-composer").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  for (let i = 0; i < 150 && !$("chat-banner").classList.contains("err"); i++) await sleep(20);
  ok(
    "chat: a failed inject surfaces an error banner",
    $("chat-banner").classList.contains("err") && $("chat-banner").textContent.indexOf("注入失败") >= 0 && $("chat-input").value === "FAIL 这条应该注入失败",
    $("chat-banner").textContent
  );
  $("chat-input").value = "";
  $("chat-refresh").click();
  for (let i = 0; i < 150 && $("chat-banner").className.indexOf("err") >= 0; i++) await sleep(20);
  ok("chat: a successful refresh clears the error banner", $("chat-banner").classList.contains("hidden"), $("chat-banner").className);

  // + button: fill the site composer without sending
  const inj2 = window.__calls.filter((c) => c.cmd === "theater_inject_message").length;
  $("chat-input").value = "只填不发";
  $("chat-plus").click();
  for (let i = 0; i < 150 && window.__calls.filter((c) => c.cmd === "theater_inject_message").length === inj2; i++) await sleep(20);
  await sleep(30);
  const fillCall = window.__calls.filter((c) => c.cmd === "theater_inject_message").pop();
  ok(
    "chat: + fills the composer without sending",
    !!fillCall && fillCall.args.text === "只填不发" && fillCall.args.autoSend === false && $("chat-banner").textContent.indexOf("没发送") >= 0,
    JSON.stringify(fillCall && fillCall.args) + " | " + $("chat-banner").textContent
  );
  $("chat-input").value = "";

  // export rail: copy the conversation to the clipboard
  clipboardText = "";
  document.querySelector('#chat-rail .rail-btn[data-rail="export"]').click();
  for (let i = 0; i < 150 && $("chat-banner").textContent.indexOf("已复制") < 0; i++) await sleep(20);
  ok(
    "chat: export copies the conversation to the clipboard",
    clipboardText.indexOf("我：帮我写一段 README") >= 0 && clipboardText.indexOf("助手：收到：") >= 0 && $("chat-banner").textContent.indexOf("已复制") >= 0,
    clipboardText.slice(0, 40) + " | " + $("chat-banner").textContent
  );

  // header new-chat button: theater_new_side_chat, stream cleared
  const sideBefore = window.__db.theater.newSide.length;
  $("chat-new").click();
  for (let i = 0; i < 150 && window.__db.theater.newSide.length === sideBefore; i++) await sleep(20);
  for (let i = 0; i < 150 && $("chat-stream").querySelectorAll(".chat-msg").length > 0; i++) await sleep(20);
  const sideCall = window.__db.theater.newSide[window.__db.theater.newSide.length - 1];
  ok(
    "chat: header new-chat calls theater_new_side_chat",
    window.__db.theater.newSide.length === sideBefore + 1 && !!sideCall && sideCall.accountId === "acc-1",
    JSON.stringify(sideCall)
  );
  ok(
    "chat: new side chat clears the stream",
    $("chat-stream").querySelectorAll(".chat-msg").length === 0 && $("chat-stream").textContent.indexOf("还没抓到对话") >= 0,
    $("chat-stream").textContent
  );

  // failed new-chat: the red banner must survive. chatNewSideChat used to await chatSync() right
  // after setting chat.actionErr, and a successful sync cleared actionErr (banner gone in ~1 frame).
  window.__db.theater.failNewSide = true;
  const sideFailBefore = window.__db.theater.newSide.length;
  const extFailBefore = window.__db.theater.extracts.length;
  $("chat-new").click();
  for (let i = 0; i < 150 && $("chat-banner").textContent.indexOf("没找到") < 0; i++) await sleep(20);
  await sleep(80);
  ok(
    "chat: a failed new-chat keeps its red banner (no chatSync wipe, no re-extract)",
    window.__db.theater.newSide.length === sideFailBefore + 1 &&
      window.__db.theater.extracts.length === extFailBefore &&
      $("chat-banner").classList.contains("err") &&
      $("chat-banner").textContent.indexOf("没找到「新会话」按钮") >= 0,
    "newSide=" + window.__db.theater.newSide.length + " extracts=" + window.__db.theater.extracts.length +
      " banner=" + $("chat-banner").className + " | " + $("chat-banner").textContent
  );
  window.__db.theater.failNewSide = false;

  // clicking an account card on the chat tab re-binds instead of leaving the tab
  const visFalseBeforeBind = window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === false).length;
  cardOf("acc-3").click();
  for (let i = 0; i < 150 && $("chat-name").textContent !== "muse-D"; i++) await sleep(20);
  ok(
    "chat: clicking an account card re-binds the chat without leaving the tab",
    $("chat-name").textContent === "muse-D" && !$("chat").classList.contains("hidden") && $("chat-account-chip").textContent === "muse-D",
    $("chat-name").textContent + " / " + $("chat-account-chip").textContent
  );
  const wakeCall = window.__calls.filter((c) => c.cmd === "activate_account").pop();
  ok(
    "chat: a hibernated account is woken to host the chat without showing its webview",
    !!wakeCall && wakeCall.args.id === "acc-3" && wakeCall.args.show === false &&
      window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === false).length === visFalseBeforeBind + 1,
    JSON.stringify(wakeCall && wakeCall.args)
  );
  ok(
    "chat: profile status follows the woken account",
    $("chat-status").textContent === "已连接" && $("chat-status").classList.contains("on"),
    $("chat-status").textContent
  );

  // leaving the tab hides the chat window again (rail deliberately left on 「小贴士」)
  document.querySelector('#chat-rail .rail-btn[data-rail="tips"]').click();
  document.querySelector('.tab[data-tab="workbench"]').click();
  await sleep(120);
  ok(
    "chat: leaving the tab hides the chat window",
    $("chat").classList.contains("hidden") && !$("workbench").classList.contains("hidden") && !$("pane-workbench").classList.contains("hidden")
  );
  ok("chat: leaving the tab stops the poll timer", chat.poll === null, String(chat.poll));
  const extAfterLeave = window.__db.theater.extracts.length;
  await sleep(4300);
  ok("chat: no poll fires after leaving the tab", window.__db.theater.extracts.length === extAfterLeave, window.__db.theater.extracts.length + " vs " + extAfterLeave);

  // re-enter with a seeded conversation: the rail resets, the poll restarts
  window.__db.theater.convo = [
    { role: "user", text: "你好" },
    { role: "assistant", text: "在的，今天想做什么？" },
  ];
  document.querySelector('.tab[data-tab="chat"]').click();
  for (let i = 0; i < 200 && (chat.poll === null || $("chat-stream").querySelectorAll(".chat-msg").length < 2); i++) await sleep(20);
  ok(
    "chat: re-entering resets the rail to the conversation + empties the search box",
    chat.rail === "chat" && chat.query === "" && $("chat-search").value === "" &&
      document.querySelector('#chat-rail .rail-btn[data-rail="chat"]').classList.contains("active") &&
      $("chat-sub").classList.contains("hidden") &&
      $("chat-stream").querySelectorAll(".chat-msg").length === 2,
    chat.rail + " / " + JSON.stringify(chat.query) + " / " + $("chat-stream").querySelectorAll(".chat-msg").length
  );

  // the 4 s poll: re-extracts, keeps the stream DOM, the composer draft and the search box
  document.querySelector('#chat-rail .rail-btn[data-rail="search"]').click();
  $("chat-search").value = "在的";
  $("chat-search").dispatchEvent(new Event("input", { bubbles: true }));
  $("chat-input").value = "草稿还在吗";
  const msgNode = $("chat-stream").querySelector(".chat-msg");
  const extBeforePoll = window.__db.theater.extracts.length;
  await sleep(4300);
  ok("chat: the 4 s poll re-extracts the conversation", window.__db.theater.extracts.length > extBeforePoll, window.__db.theater.extracts.length + " vs " + extBeforePoll);
  ok("chat: an unchanged poll keeps the same stream DOM nodes", !!msgNode && $("chat-stream").querySelector(".chat-msg") === msgNode);
  ok(
    "chat: the poll keeps the composer draft + the search box",
    $("chat-input").value === "草稿还在吗" && $("chat-search").value === "在的" && $("chat-search-count").textContent === "1 / 2",
    $("chat-input").value + " / " + $("chat-search-count").textContent
  );
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  ok(
    "chat: Escape also clears the search query + box",
    chat.rail === "chat" && chat.query === "" && $("chat-search").value === "" && $("chat-stream").querySelectorAll(".chat-msg").length === 2,
    chat.rail + " / " + JSON.stringify(chat.query)
  );
  $("chat-input").value = "";

  // notes rail: the bound account record
  const notesAcc = window.__db.accounts.find((a) => a.id === chat.accountId);
  document.querySelector('#chat-rail .rail-btn[data-rail="notes"]').click();
  ok(
    "chat: notes rail shows the bound account record",
    !!notesAcc && $("chat-sub").querySelectorAll(".chat-kv").length === 4 &&
      kvVal($("chat-sub"), "备注") === (notesAcc.note || "（没写备注）") &&
      kvVal($("chat-sub"), "网址") === notesAcc.url &&
      kvVal($("chat-sub"), "上次同步") !== "还没同步",
    ["备注", "分组", "网址", "上次同步"].map((k) => k + "=" + kvVal($("chat-sub"), k)).join(" | ")
  );

  // notify rail: the current project's events (or the hint when no project is selected)
  document.querySelector('#chat-rail .rail-btn[data-rail="notify"]').click();
  ok(
    "chat: notify rail lists the current project's events",
    wb.projectId ? $("chat-sub").textContent.indexOf("最近的事件") >= 0 : $("chat-sub").textContent.indexOf("还没在工作台选中项目") >= 0,
    "projectId=" + wb.projectId + " / " + $("chat-sub").textContent.slice(0, 60)
  );
  document.querySelector('#chat-rail .rail-btn[data-rail="chat"]').click();

  // extract failure -> 「同步失败」 in the profile side + red banner; a successful sync clears both
  window.__db.theater.failExtract = true;
  $("chat-refresh").click();
  for (let i = 0; i < 150 && !$("chat-banner").classList.contains("err"); i++) await sleep(20);
  ok(
    "chat: a failed extract marks the profile side 同步失败",
    $("chat-status").textContent === "同步失败" && $("chat-status").classList.contains("err") &&
      $("chat-banner").textContent.indexOf("账号页面没有响应") >= 0 && $("chat-stream").querySelectorAll(".chat-msg").length === 2,
    $("chat-status").textContent + " / " + $("chat-banner").textContent
  );
  window.__db.theater.failExtract = false;
  $("chat-refresh").click();
  for (let i = 0; i < 150 && $("chat-status").textContent !== "已连接"; i++) await sleep(20);
  ok(
    "chat: a successful sync clears 同步失败 + the banner",
    $("chat-status").textContent === "已连接" && $("chat-status").classList.contains("on") && $("chat-banner").classList.contains("hidden"),
    $("chat-status").textContent + " / " + $("chat-banner").className
  );

  // a failed send is a banner error, not a sync failure
  $("chat-input").value = "FAIL 这条注入失败";
  $("chat-composer").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  for (let i = 0; i < 150 && !$("chat-banner").classList.contains("err"); i++) await sleep(20);
  ok(
    "chat: a failed send is a banner error, not a sync failure",
    $("chat-banner").classList.contains("err") && $("chat-status").textContent === "已连接" && !$("chat-status").classList.contains("err"),
    $("chat-status").textContent + " / " + $("chat-banner").textContent
  );
  $("chat-input").value = "";
  $("chat-refresh").click();
  for (let i = 0; i < 150 && !$("chat-banner").classList.contains("hidden"); i++) await sleep(20);

  // a failed export is a red banner too
  const clipDesc = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: () => Promise.reject(new Error("denied")) },
  });
  document.querySelector('#chat-rail .rail-btn[data-rail="export"]').click();
  for (let i = 0; i < 150 && !$("chat-banner").classList.contains("err"); i++) await sleep(20);
  ok(
    "chat: a failed export is a red banner, not a green toast",
    $("chat-banner").classList.contains("err") && $("chat-banner").textContent.indexOf("复制失败") >= 0,
    $("chat-banner").className + " / " + $("chat-banner").textContent
  );
  Object.defineProperty(navigator, "clipboard", clipDesc);

  // zero accounts -> the unbound empty state (no crash)
  const savedAccounts = window.__db.accounts.slice();
  window.__emit("state-changed", { accounts: [], activeAccountId: null, hibernated: [], maxActiveAccounts: 3 });
  ok(
    "chat: zero accounts shows the unbound empty state",
    chat.accountId === null && $("chat-name").textContent === "未绑定账号" && $("chat-account-chip").textContent === "未绑定账号" &&
      $("chat-stream").textContent.indexOf("还没有绑定账号") >= 0 && $("chat-refresh").disabled === true,
    $("chat-name").textContent + " / " + $("chat-stream").textContent.slice(0, 24)
  );
  window.__emit("state-changed", { accounts: savedAccounts, activeAccountId: "acc-1", hibernated: window.__db.hibernated, maxActiveAccounts: 3 });
  for (let i = 0; i < 150 && chat.messages.length < 2; i++) await sleep(20);
  ok(
    "chat: accounts coming back re-binds the chat",
    chat.accountId === "acc-1" && $("chat-name").textContent === "阿墨改" && $("chat-stream").querySelectorAll(".chat-msg").length === 2,
    chat.accountId + " / " + $("chat-name").textContent
  );

  // the bound account disappears -> the chat re-binds to another account
  const restAccounts = window.__db.accounts.filter((a) => a.id !== "acc-1");
  window.__emit("state-changed", { accounts: restAccounts, activeAccountId: null, hibernated: window.__db.hibernated, maxActiveAccounts: 3 });
  const awakeRec = restAccounts.find((a) => window.__db.hibernated.indexOf(a.id) < 0) || restAccounts[0] || null;
  ok(
    "chat: deleting the bound account re-binds the chat to another account",
    chat.accountId !== "acc-1" && chat.accountId === (awakeRec ? awakeRec.id : null) && $("chat-name").textContent === (awakeRec ? awakeRec.name : "未绑定账号"),
    chat.accountId + " / " + $("chat-name").textContent
  );
  window.__emit("state-changed", { accounts: savedAccounts, activeAccountId: "acc-1", hibernated: window.__db.hibernated, maxActiveAccounts: 3 });
  await sleep(60);

  // a slow extract reply from the previous binding is dropped after re-binding
  window.__db.theater.tagExtract = true;
  window.__db.theater.delayExtractMs = 300;
  $("chat-refresh").click();
  await sleep(30);
  cardOf("acc-1").click();
  for (let i = 0; i < 150 && chat.accountId !== "acc-1"; i++) await sleep(20);
  await sleep(500);
  ok(
    "chat: a stale extract reply is dropped after re-binding",
    chat.accountId === "acc-1" && chat.messages.length === 2 && chat.loading === false &&
      chat.messages.every((m) => String(m.text).indexOf("[acc-1] ") === 0),
    JSON.stringify(chat.messages.slice(0, 1)) + " loading=" + chat.loading
  );
  window.__db.theater.tagExtract = false;
  const rebindCall = window.__calls.filter((c) => c.cmd === "activate_account").pop();
  ok(
    "chat: re-binding on the chat tab passes show:false (no flash, no focus steal)",
    !!rebindCall && rebindCall.args.id === "acc-1" && rebindCall.args.show === false,
    JSON.stringify(rebindCall && rebindCall.args)
  );

  // review round 2 LOW: a card re-bind also empties the search box (query + input value)
  document.querySelector('#chat-rail .rail-btn[data-rail="search"]').click();
  $("chat-search").value = "在的";
  $("chat-search").dispatchEvent(new Event("input", { bubbles: true }));
  const extBeforeA = window.__db.theater.extracts.length;
  cardOf("acc-1").click();
  for (let i = 0; i < 150 && !(window.__db.theater.extracts.length > extBeforeA && chat.loading === false); i++) await sleep(20);
  ok(
    "chat: a card re-bind clears the search query + box",
    chat.accountId === "acc-1" && chat.query === "" && $("chat-search").value === "",
    chat.accountId + " / " + JSON.stringify(chat.query) + " / " + JSON.stringify($("chat-search").value)
  );

  // the header "open account page" button leaves the chat tab through switchTab
  const visTrueBefore = window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === true).length;
  $("chat-page").click();
  for (let i = 0; i < 150 && !$("chat").classList.contains("hidden"); i++) await sleep(20);
  await sleep(60);
  const pageCall = window.__calls.filter((c) => c.cmd === "activate_account").pop();
  ok(
    "chat: the open-page button switches to the accounts tab and activates the account",
    $("chat").classList.contains("hidden") && !$("pane-accounts").classList.contains("hidden") &&
      document.querySelector('.tab[data-tab="accounts"]').classList.contains("active") &&
      chat.poll === null &&
      window.__calls.filter((c) => c.cmd === "accounts_set_visible" && c.args.visible === true).length === visTrueBefore + 1 &&
      !!pageCall && pageCall.args.id === "acc-1" && pageCall.args.show === undefined,
    $("chat").className + " / poll=" + chat.poll + " / " + JSON.stringify(pageCall && pageCall.args)
  );

  // review round 2 LOW: re-entering after the bound account vanished drops its stale bubbles at once
  const keepAccounts = window.__db.accounts.slice();
  const restAfterLeave = keepAccounts.filter((a) => a.id !== "acc-1");
  const nextBound = restAfterLeave.find((a) => window.__db.hibernated.indexOf(a.id) < 0) || restAfterLeave[0] || null;
  const oldBubble = $("chat-stream").querySelector(".chat-msg");
  window.__emit("state-changed", { accounts: restAfterLeave, activeAccountId: null, hibernated: window.__db.hibernated, maxActiveAccounts: 3 });
  await sleep(60);
  window.__db.theater.delayExtractMs = 800;
  document.querySelector('.tab[data-tab="chat"]').click();
  for (let i = 0; i < 200 && !(chat.accountId === (nextBound ? nextBound.id : null) && chat.loading === true); i++) await sleep(10);
  ok(
    "chat: re-entering after the bound account vanished clears the old bubbles before the new extract lands",
    chat.accountId === (nextBound ? nextBound.id : null) && chat.accountId !== "acc-1" &&
      chat.loading === true && chat.messages.length === 0 &&
      $("chat-stream").querySelectorAll(".chat-msg").length === 0,
    chat.accountId + " / loading=" + chat.loading + " / msgs=" + chat.messages.length + " / oldBubble=" + !!oldBubble
  );
  await sleep(1100);
  window.__db.theater.delayExtractMs = 0;
  window.__emit("state-changed", { accounts: keepAccounts, activeAccountId: "acc-1", hibernated: window.__db.hibernated, maxActiveAccounts: 3 });
  await sleep(120);

  // ---- rev67w14: ✕ offers 关闭 / 后台运行; 后台运行 goes to the tray; Alt+F4 opens the same card
  document.querySelector('.tab[data-tab="accounts"]').click();
  await sleep(80);
  ok("rev67w14: precondition — the accounts tab is active", wb.tab === "accounts" && !$("pane-accounts").classList.contains("hidden"), wb.tab);
  const trayBefore = window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length;
  const closeBefore = window.__calls.filter((c) => c.cmd === "window_close").length;
  const visBefore = window.__calls.filter((c) => c.cmd === "accounts_set_visible").length;
  ok("rev67w14: the close dialog starts hidden", $("close-dialog").classList.contains("hidden"));
  $("btn-close").click();
  ok(
    "rev67w14: ✕ opens the close dialog and does not quit yet",
    !$("close-dialog").classList.contains("hidden") &&
      window.__calls.filter((c) => c.cmd === "window_close").length === closeBefore &&
      window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length === trayBefore,
    $("close-dialog").className
  );
  ok(
    "rev67w14: opening the dialog hides the account child webviews",
    window.__calls.filter((c) => c.cmd === "accounts_set_visible").length === visBefore + 1 &&
      window.__calls.filter((c) => c.cmd === "accounts_set_visible").pop().args.visible === false,
    JSON.stringify(window.__calls.filter((c) => c.cmd === "accounts_set_visible").pop())
  );
  $("close-dialog-cancel").click();
  await sleep(30);
  ok(
    "rev67w14: 取消 closes the dialog, restores the stage and quits nothing",
    $("close-dialog").classList.contains("hidden") &&
      window.__calls.filter((c) => c.cmd === "accounts_set_visible").pop().args.visible === true &&
      window.__calls.filter((c) => c.cmd === "window_close").length === closeBefore &&
      window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length === trayBefore,
    $("close-dialog").className
  );
  $("btn-close").click();
  $("close-dialog-tray").click();
  await sleep(30);
  ok(
    "rev67w14: 后台运行 hides the dialog, restores the stage and calls window_hide_to_tray only",
    $("close-dialog").classList.contains("hidden") &&
      window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length === trayBefore + 1 &&
      window.__calls.filter((c) => c.cmd === "window_close").length === closeBefore &&
      window.__calls.filter((c) => c.cmd === "accounts_set_visible").pop().args.visible === true,
    JSON.stringify(window.__calls.filter((c) => c.cmd === "window_hide_to_tray").pop())
  );
  $("btn-close").click();
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  await sleep(20);
  ok("rev67w14: Escape cancels the close dialog", $("close-dialog").classList.contains("hidden"), $("close-dialog").className);
  window.__emit("close-requested", null);
  await sleep(20);
  ok(
    "rev67w14: the Rust close-requested event (Alt+F4) opens the same dialog",
    !$("close-dialog").classList.contains("hidden") &&
      window.__calls.filter((c) => c.cmd === "window_close").length === closeBefore &&
      window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length === trayBefore + 1,
    $("close-dialog").className
  );
  $("close-dialog-quit").click();
  await sleep(30);
  ok(
    "rev67w14: 退出程序 closes the dialog and calls window_close",
    $("close-dialog").classList.contains("hidden") &&
      window.__calls.filter((c) => c.cmd === "window_close").length === closeBefore + 1 &&
      window.__calls.filter((c) => c.cmd === "window_hide_to_tray").length === trayBefore + 1,
    JSON.stringify(window.__calls.filter((c) => c.cmd === "window_close").pop())
  );

  ok("no console-level failure banner", document.body.textContent.indexOf("failed to boot") < 0);

  return results;
})()
`;

const work = mkdtempSync(join(tmpdir(), "musedesk-ui-smoke-"));
for (const f of ["style.css", "app.js"]) copyFileSync(join(uiDir, f), join(work, f));
const html = readFileSync(join(uiDir, "index.html"), "utf8");
if (!html.includes('<script src="app.js"></script>')) {
  console.error("index.html: app.js script tag not found");
  process.exit(2);
}
writeFileSync(
  join(work, "index.html"),
  html.replace('<script src="app.js"></script>', '<script src="fake_tauri.js"></script>\n    <script src="app.js"></script>')
);
writeFileSync(join(work, "fake_tauri.js"), FAKE_TAURI);

const port = 9333 + (process.pid % 200);
const profile = join(work, "profile");
const pageUrl = pathToFileURL(join(work, "index.html")).href;
const child = spawn(
  browser,
  [
    "--headless=new",
    "--disable-gpu",
    "--no-first-run",
    "--no-default-browser-check",
    // Linux CI (ubuntu-24.04 runners) blocks the Chromium sandbox via AppArmor userns
    // restrictions, so always disable it there; macOS/Windows keep the sandbox.
    ...(process.platform === "linux" ? ["--no-sandbox"] : []),
    "--allow-file-access-from-files",
    "--window-size=1280,820",
    "--remote-debugging-port=" + port,
    "--user-data-dir=" + profile,
    pageUrl,
  ],
  { stdio: "ignore" }
);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// rev65: the browser has to be gone (and its helper processes off `profile\`) before `work`
// can be removed. On Windows an immediate rmSync right after kill() fails with EBUSY/EPERM, the
// catch swallowed it and the mkdtemp dir (~20 MB, mostly the Chromium profile) leaked into %TEMP%
// on most runs (a 3-run probe of the old code leaked 2/3; 68 leftover dirs = 1.36 GB by rev64).
// Wait for the exit event first, then retry the removal.
const waitChildExit = (c, ms) =>
  new Promise((resolve) => {
    if (c.exitCode !== null || c.signalCode !== null) return resolve(true);
    const timer = setTimeout(() => resolve(false), ms);
    c.once("exit", () => {
      clearTimeout(timer);
      resolve(true);
    });
  });
const removeWork = async (dir) => {
  for (let i = 0; i < 8; i++) {
    try {
      rmSync(dir, { recursive: true, force: true });
      return true;
    } catch (_) {
      /* browser helpers can still hold files in profile\ for a beat after the main process exits */
    }
    await sleep(250);
  }
  return false;
};
const stopBrowser = async () => {
  child.kill();
  if (!(await waitChildExit(child, 3000)))
    console.error("browser still alive 3 s after kill: pid " + child.pid);
  if (!(await removeWork(work))) console.error("temp dir left behind: " + work);
};
let target = null;
for (let i = 0; i < 60 && !target; i++) {
  await sleep(250);
  try {
    const list = await (await fetch("http://127.0.0.1:" + port + "/json/list")).json();
    target = list.find((t) => t.type === "page" && t.url.startsWith("file:"));
  } catch (_) {
    /* not up yet */
  }
}
if (!target) {
  console.error("devtools target not found");
  await stopBrowser();
  process.exit(2);
}

let res;
try {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  let msgId = 0;
  const pending = new Map();
  ws.addEventListener("message", (ev) => {
    const m = JSON.parse(ev.data);
    if (m.id && pending.has(m.id)) {
      pending.get(m.id)(m);
      pending.delete(m.id);
    }
  });
  const send = (method, params) =>
    new Promise((resolve) => {
      const id = ++msgId;
      pending.set(id, resolve);
      ws.send(JSON.stringify({ id, method, params }));
    });

  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve);
    ws.addEventListener("error", reject);
  });
  await send("Runtime.enable", {});
  await sleep(600);

  res = await send("Runtime.evaluate", {
    expression: TEST_SRC,
    awaitPromise: true,
    returnByValue: true,
  });
} finally {
  await stopBrowser();
}

if (res.result && res.result.exceptionDetails) {
  console.error("page exception:", JSON.stringify(res.result.exceptionDetails, null, 2));
  process.exit(1);
}
const results = res.result && res.result.result && res.result.result.value;
if (!Array.isArray(results)) {
  console.error("unexpected evaluate result:", JSON.stringify(res, null, 2));
  process.exit(1);
}
let failed = 0;
for (const r of results) {
  if (!r.pass) failed++;
  console.log((r.pass ? "PASS " : "FAIL ") + r.name + (r.pass || !r.extra ? "" : "   [" + r.extra + "]"));
}
console.log(`\n${results.length - failed} passed, ${failed} failed, ${results.length} total`);
process.exit(failed ? 1 : 0);
