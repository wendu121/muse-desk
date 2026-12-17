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

const BROWSERS = [
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
];
const browser = BROWSERS.find((p) => existsSync(p));
if (!browser) {
  console.error("no Chrome / Edge found");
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
      failed: false, updatedAt: 0,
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

  const handlers = {
    get_state: () => ({ accounts: db.accounts, activeAccountId: null, hibernated: [], maxActiveAccounts: 3 }),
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
        maxDispatches: d.maxDispatches || 12, dispatches: 0,
        createdAt: 1, updatedAt: 1, completedAt: null,
      };
      db.projects.push(p);
      return p;
    },
    get_project: (a) => db.projects.find((p) => p.id === a.id),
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
    project_human_decision: (a) => decide(a.projectId, a.nodeId, a.approve),
    accounts_set_visible: () => null,
    stage_set_bounds: () => null,
    window_minimize: () => null,
    window_toggle_maximize: () => null,
    window_close: () => null,
    activate_account: () => ({ accounts: db.accounts, activeAccountId: "acc-1", hibernated: [], maxActiveAccounts: 3 }),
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
      projCall.args.draft.maxDispatches === 12,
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

  // ---- back to accounts tab
  document.querySelector('.tab[data-tab="accounts"]').click();
  await sleep(80);
  ok("accounts tab restored", !$("pane-accounts").classList.contains("hidden") && $("workbench").classList.contains("hidden"));
  ok("accounts_set_visible(true) called", window.__calls.some((c) => c.cmd === "accounts_set_visible" && c.args.visible === true));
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
