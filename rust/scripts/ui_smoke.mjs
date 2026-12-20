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
    bots: [], projects: [], state: {}, events: {}, artifacts: {}, artifactText: {},
  };
  let seq = 0;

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
    { kind: "group_chat", label: "Bot 群聊（圆桌）", inputs: [{ name: "task", ty: "text" }, { name: "context", ty: "text" }], outputs: [{ name: "out", ty: "text" }, { name: "transcript", ty: "json" }], executable: true, defaultConfig: { botIds: [], mode: "round_robin", leadBotId: "", deciderBotId: "", reviewerBotId: "", reworkFrom: "", maxReworks: 3, maxTurns: 12, delegateBotIds: [] } },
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
    accounts_set_visible: () => null,
    stage_set_bounds: () => null,
    window_minimize: () => null,
    window_toggle_maximize: () => null,
    window_close: () => null,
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
  ok("canvas has 2 edges", document.querySelectorAll("#wb-edges path").length === 2, document.querySelectorAll("#wb-edges path").length);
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
  ok("gate project has 3 edges", document.querySelectorAll("#wb-edges path").length === 3, document.querySelectorAll("#wb-edges path").length);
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
  ok("P5: palette opens with 15 kinds", !$("wb-palette").classList.contains("hidden") && document.querySelectorAll("#wb-palette .palette-item").length === 15, document.querySelectorAll("#wb-palette .palette-item").length);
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
  ok("P5: 4 edges drawn", document.querySelectorAll("#wb-edges path").length === 4, document.querySelectorAll("#wb-edges path").length);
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
  ok("P5: rejected graph not applied (still 4 edges)", document.querySelectorAll("#wb-edges path").length === 4, document.querySelectorAll("#wb-edges path").length);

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
  ok("P5: canvas back to 5 cards / 3 edges", document.querySelectorAll("#wb-canvas .node-card").length === 5 && document.querySelectorAll("#wb-edges path").length === 3, document.querySelectorAll("#wb-canvas .node-card").length + "/" + document.querySelectorAll("#wb-edges path").length);

  // ---- delete an edge by clicking the path
  const nUpdBeforeEdge = updCalls().length;
  document.querySelector('#wb-edges path[data-edge-index="0"]').dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await sleep(150);
  const g6 = lastGraph();
  ok("P5: edge click calls update_project", updCalls().length === nUpdBeforeEdge + 1, updCalls().length - nUpdBeforeEdge);
  ok("P5: clicked edge removed, others kept", g6.edges.length === 2 && !g6.edges.some((e) => e.from.node === "in" && e.to.node === "gate") && g6.edges.some((e) => e.from.node === "gate" && e.to.node === "bot"), JSON.stringify(g6.edges));
  ok("P5: edges redrawn (2 paths)", document.querySelectorAll("#wb-edges path").length === 2, document.querySelectorAll("#wb-edges path").length);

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
  ok("P8.35: new group has no reviewer with only 2 bots + reworkFrom = first member", !!ggroup && ggroup.config.reviewerBotId === "" && ggroup.config.reworkFrom === "bot-1", JSON.stringify(ggroup && ggroup.config));
  ok("P8.35: new group keeps catalog defaults (mode / maxReworks / maxTurns / delegateBotIds)", !!ggroup && ggroup.config.mode === "round_robin" && ggroup.config.maxReworks === 3 && ggroup.config.maxTurns === 12 && JSON.stringify(ggroup.config.delegateBotIds) === "[]", JSON.stringify(ggroup && ggroup.config));
  ok("P8.35: group card rendered + auto-selected", document.querySelector('.node-card[data-node-id="group"]') && $("ins-id").textContent === "group", $("ins-id").textContent);
  ok("P8.35: group inspector row shown, other kind rows hidden", !$("ins-group-row").classList.contains("hidden") && $("ins-bots-row").classList.contains("hidden") && $("ins-bot-row").classList.contains("hidden") && $("ins-judge-row").classList.contains("hidden") && $("ins-cron-row").classList.contains("hidden"));
  ok("P8.35: member + delegate checkboxes filled (2 + 2)", document.querySelectorAll("#ins-group-bots input[type=checkbox]").length === 2 && document.querySelectorAll("#ins-group-delegates input[type=checkbox]").length === 2, document.querySelectorAll("#ins-group-bots input[type=checkbox]").length + "/" + document.querySelectorAll("#ins-group-delegates input[type=checkbox]").length);
  ok("P8.35: member checkboxes reflect config.botIds", JSON.stringify([...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value)) === JSON.stringify(["bot-1", "bot-2"]), JSON.stringify([...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value)));
  ok("P8.35: delegate checkboxes start empty", document.querySelectorAll("#ins-group-delegates input:checked").length === 0);
  ok("P8.35: mode select defaults to round_robin", $("ins-group-mode").value === "round_robin" && $("ins-group-mode").options.length === 3, $("ins-group-mode").value);
  ok("P8.35: bot selects = none + 2 bots, defaults to none", $("ins-group-lead").options.length === 3 && $("ins-group-decider").options.length === 3 && $("ins-group-reviewer").options.length === 3 && $("ins-group-lead").value === "" && $("ins-group-decider").value === "" && $("ins-group-reviewer").value === "", $("ins-group-lead").options.length + "/" + $("ins-group-lead").value);
  ok("P8.35: reworkFrom select preselects the first member", $("ins-group-rework-from").options.length === 3 && $("ins-group-rework-from").value === "bot-1", $("ins-group-rework-from").value);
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
  child.kill();
  process.exit(2);
}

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

const res = await send("Runtime.evaluate", {
  expression: TEST_SRC,
  awaitPromise: true,
  returnByValue: true,
});

child.kill();
try {
  rmSync(work, { recursive: true, force: true });
} catch (_) {
  /* chrome may still hold the profile dir */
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
