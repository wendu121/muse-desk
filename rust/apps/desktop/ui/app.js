/* MuseDesk Rust shell (P4) — vanilla JS over window.__TAURI__ (withGlobalTauri). */
const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);

/* small DOM helper (always textContent, never innerHTML with data) */
function el(tag, className, text) {
  const n = document.createElement(tag);
  if (className) n.className = className;
  if (text !== undefined && text !== null) n.textContent = text;
  return n;
}

let state = {
  accounts: [],
  activeAccountId: null,
  hibernated: [],
  maxActiveAccounts: 3,
};

let wb = {
  tab: "accounts",
  bots: [],
  projects: [],
  projectId: null,
  project: null,
  graphState: null,
  events: [],
  artifacts: [],
  busy: false,
};

function isHibernated(id) {
  return state.hibernated.includes(id);
}

function accountName(id) {
  const a = state.accounts.find((x) => x.id === id);
  return a ? a.name : id;
}

/* ---- accounts ---------------------------------------------------------- */

function render() {
  const list = $("account-list");
  list.textContent = "";

  for (const acc of state.accounts) {
    const li = document.createElement("li");
    li.className =
      "account-item" +
      (acc.id === state.activeAccountId ? " active" : "") +
      (isHibernated(acc.id) ? " hibernated" : "");

    const dot = document.createElement("span");
    dot.className = "dot";
    li.appendChild(dot);

    const meta = document.createElement("div");
    meta.className = "meta";
    const name = document.createElement("div");
    name.className = "name";
    name.textContent = acc.name;
    const url = document.createElement("div");
    url.className = "url";
    url.textContent = acc.url;
    meta.appendChild(name);
    meta.appendChild(url);
    li.appendChild(meta);

    const actions = document.createElement("div");
    actions.className = "row-actions";

    const hb = document.createElement("button");
    hb.title = "休眠";
    hb.textContent = "⏾";
    hb.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      try {
        state = await invoke("hibernate_account", { id: acc.id });
        render();
      } catch (e) {
        console.error(e);
      }
    });
    actions.appendChild(hb);

    const del = document.createElement("button");
    del.title = "删除";
    del.textContent = "✕";
    del.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      if (!window.confirm(`删除账号「${acc.name}」？（不会删除其本地数据目录）`)) return;
      try {
        state = await invoke("delete_account", { id: acc.id });
        render();
        renderBots();
      } catch (e) {
        console.error(e);
      }
    });
    actions.appendChild(del);
    li.appendChild(actions);

    li.addEventListener("click", () => activate(acc.id));
    list.appendChild(li);
  }

  updateStageVisibility();
  $("sidebar-foot").textContent =
    `活跃上限 ${state.maxActiveAccounts} · 已休眠 ${state.hibernated.length} / ${state.accounts.length}`;
}

function updateStageVisibility() {
  const accountsTab = wb.tab === "accounts";
  $("pane-accounts").classList.toggle("hidden", !accountsTab);
  $("pane-workbench").classList.toggle("hidden", accountsTab);
  $("workbench").classList.toggle("hidden", accountsTab);
  $("stage-placeholder").style.display =
    accountsTab && !state.activeAccountId ? "flex" : "none";
  for (const t of document.querySelectorAll(".tabs .tab")) {
    t.classList.toggle("active", t.dataset.tab === wb.tab);
  }
}

async function switchTab(tab) {
  if (wb.tab === tab) return;
  wb.tab = tab;
  updateStageVisibility();
  // account webviews are separate OS windows laid over the stage rect -> hide them on the workbench
  invoke("accounts_set_visible", { visible: tab === "accounts" }).catch(console.error);
  if (tab === "workbench") {
    await refreshWorkbench();
  }
}

async function activate(id) {
  try {
    if (wb.tab !== "accounts") {
      wb.tab = "accounts";
      updateStageVisibility();
    }
    state = await invoke("activate_account", { id });
    render();
  } catch (e) {
    console.error(e);
    alert(String(e));
  }
}

/* ---- workbench: bots + projects ---------------------------------------- */

async function refreshWorkbench() {
  try {
    wb.bots = await invoke("list_bots");
    wb.projects = await invoke("list_projects");
  } catch (e) {
    console.error(e);
  }
  renderBots();
  renderProjects();
  if (wb.projectId && !wb.projects.some((p) => p.id === wb.projectId)) {
    wb.projectId = null;
    wb.project = null;
    wb.graphState = null;
    wb.events = [];
    wb.artifacts = [];
  }
  renderProject();
}

function renderBots() {
  const list = $("bot-list");
  list.textContent = "";
  for (const bot of wb.bots) {
    const li = el("li", "item");
    const main = el("div", "item-main");
    main.appendChild(el("div", "item-name", bot.name));
    main.appendChild(el("div", "item-sub", `账号：${accountName(bot.accountId)}${bot.enabled ? "" : " · 已停用"}`));
    li.appendChild(main);
    li.appendChild(el("span", "chip role", bot.role));
    const x = el("button", "item-x", "✕");
    x.title = "删除 Bot";
    x.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      if (!window.confirm(`删除 Bot「${bot.name}」？`)) return;
      try {
        await invoke("delete_bot", { id: bot.id });
        await refreshWorkbench();
      } catch (e) {
        alert(String(e));
      }
    });
    li.appendChild(x);
    list.appendChild(li);
  }
}

function renderProjects() {
  const list = $("project-list");
  list.textContent = "";
  for (const p of wb.projects) {
    const li = el("li", "item" + (p.id === wb.projectId ? " active" : ""));
    const main = el("div", "item-main");
    main.appendChild(el("div", "item-name", p.name));
    main.appendChild(el("div", "item-sub", `${p.dispatches}/${p.maxDispatches} 次派发 · ${p.graph.nodes.length} 节点`));
    li.appendChild(main);
    li.appendChild(el("span", `chip status-${p.status}`, p.status));
    li.addEventListener("click", () => selectProject(p.id));
    list.appendChild(li);
  }
}

async function selectProject(id) {
  wb.projectId = id;
  renderProjects();
  await loadProjectData();
  renderProject();
}

async function loadProjectData() {
  if (!wb.projectId) return;
  try {
    wb.project = await invoke("get_project", { id: wb.projectId });
    wb.graphState = await invoke("project_graph_state", { projectId: wb.projectId });
    wb.events = await invoke("project_events", { projectId: wb.projectId });
    wb.artifacts = await invoke("project_artifacts", { projectId: wb.projectId });
  } catch (e) {
    console.error(e);
  }
}

/* ---- workbench: project view ------------------------------------------- */

const CARD_W = 216;
const CARD_H = 96;

function layoutPositions(project) {
  const nodes = project.graph.nodes || [];
  const edges = project.graph.edges || [];
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem("musedesk.layout." + project.id) || "{}") || {};
  } catch (_) {
    saved = {};
  }

  // longest-path layering (Kahn)
  const layer = {};
  const indeg = {};
  const adj = {};
  nodes.forEach((n) => {
    layer[n.id] = 0;
    indeg[n.id] = 0;
    adj[n.id] = [];
  });
  edges.forEach((e) => {
    if (!(e.from.node in indeg) || !(e.to.node in indeg)) return;
    indeg[e.to.node] += 1;
    adj[e.from.node].push(e.to.node);
  });
  const queue = nodes.filter((n) => indeg[n.id] === 0).map((n) => n.id);
  while (queue.length) {
    const id = queue.shift();
    for (const t of adj[id]) {
      layer[t] = Math.max(layer[t], layer[id] + 1);
      indeg[t] -= 1;
      if (indeg[t] === 0) queue.push(t);
    }
  }

  const cols = {};
  const pos = {};
  for (const n of nodes) {
    const l = layer[n.id] || 0;
    const i = cols[l] || 0;
    cols[l] = i + 1;
    const auto = { x: 28 + l * (CARD_W + 72), y: 28 + i * (CARD_H + 28) };
    pos[n.id] = saved[n.id] || auto;
  }
  return pos;
}

function savePosition(projectId, nodeId, x, y) {
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem("musedesk.layout." + projectId) || "{}") || {};
  } catch (_) {
    saved = {};
  }
  saved[nodeId] = { x, y };
  try {
    localStorage.setItem("musedesk.layout." + projectId, JSON.stringify(saved));
  } catch (_) {
    /* ignore quota errors */
  }
}

function drawEdges(project, pos) {
  const svg = $("wb-edges");
  svg.textContent = "";
  const ns = "http://www.w3.org/2000/svg";
  for (const e of project.graph.edges || []) {
    const a = pos[e.from.node];
    const b = pos[e.to.node];
    if (!a || !b) continue;
    const x1 = a.x + CARD_W;
    const y1 = a.y + CARD_H / 2;
    const x2 = b.x;
    const y2 = b.y + CARD_H / 2;
    const dx = Math.max(36, Math.abs(x2 - x1) / 2);
    const path = document.createElementNS(ns, "path");
    path.setAttribute("d", `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`);
    const title = document.createElementNS(ns, "title");
    title.textContent = `${e.from.node}.${e.from.port} → ${e.to.node}.${e.to.port}`;
    path.appendChild(title);
    svg.appendChild(path);
  }
  // grow the svg so scrolled content stays drawn
  let maxX = 0;
  let maxY = 0;
  for (const id in pos) {
    maxX = Math.max(maxX, pos[id].x + CARD_W + 80);
    maxY = Math.max(maxY, pos[id].y + CARD_H + 80);
  }
  svg.setAttribute("width", String(Math.max(1200, maxX)));
  svg.setAttribute("height", String(Math.max(800, maxY)));
}

function nodeOutputText(run) {
  if (!run || !run.output) return "";
  const out = run.output;
  if (typeof out === "string") return out;
  if (typeof out === "object") {
    if (typeof out.out === "string" && out.out.trim()) return out.out;
    if (typeof out.raw === "string" && out.raw.trim()) return out.raw;
    if (out.status) return `status: ${out.status}`;
    try {
      return JSON.stringify(out);
    } catch (_) {
      return "";
    }
  }
  return String(out);
}

function renderProject() {
  const project = wb.project;
  const canvas = $("wb-canvas");
  // keep the svg, drop the cards
  for (const c of canvas.querySelectorAll(".node-card")) c.remove();

  const start = $("wb-start");
  const pause = $("wb-pause");
  const resume = $("wb-resume");

  if (!project) {
    $("wb-title").textContent = "工作台";
    $("wb-sub").textContent = "在左侧新建或选择一个项目";
    start.disabled = pause.disabled = resume.disabled = true;
    $("wb-edges").textContent = "";
    $("wb-events").textContent = "";
    $("wb-artifacts").textContent = "";
    $("wb-busy").classList.toggle("hidden", !wb.busy);
    return;
  }

  const gs = wb.graphState;
  const st = project.status;
  $("wb-title").textContent = project.name;
  $("wb-sub").textContent =
    `${st} · ${project.dispatches}/${project.maxDispatches} 次派发` +
    (project.goal ? ` · 目标：${project.goal}` : "") +
    (gs && gs.completed ? " · 已完成" : "");

  const notStarted = !gs || !gs.started;
  start.disabled = wb.busy || !notStarted;
  pause.disabled = wb.busy || st !== "running";
  resume.disabled = wb.busy || st !== "paused";
  $("wb-busy").classList.toggle("hidden", !wb.busy);

  // ---- canvas ----
  const pos = layoutPositions(project);
  drawEdges(project, pos);
  for (const node of project.graph.nodes) {
    const run = gs && gs.runs ? gs.runs[node.id] : null;
    const ns = run ? run.state : "idle";
    const card = el("div", `node-card state-${ns}`);
    card.style.left = pos[node.id].x + "px";
    card.style.top = pos[node.id].y + "px";
    card.dataset.nodeId = node.id;

    const top = el("div", "node-top");
    top.appendChild(el("span", "node-kind", node.type));
    top.appendChild(el("span", "node-state", ns));
    card.appendChild(top);

    card.appendChild(el("div", "node-title", node.title || node.id));

    const meta = el("div", "node-meta");
    const bits = [node.id];
    if (run && run.attempt) bits.push(`第 ${run.attempt}/${run.maxAttempts} 次`);
    if (node.type === "bot_chat" && node.config && node.config.botId) {
      const bot = wb.bots.find((b) => b.id === node.config.botId);
      bits.push(bot ? bot.name : node.config.botId);
    }
    meta.textContent = bits.join(" · ");
    card.appendChild(meta);

    const outText = nodeOutputText(run);
    if (ns === "failed" && run && run.error) {
      card.appendChild(el("div", "node-err", run.error));
    } else if (outText) {
      card.appendChild(el("div", "node-out", outText.slice(0, 220)));
    }

    if (ns === "waiting_human") {
      const gate = el("div", "node-gate");
      const ok = el("button", "ok", "批准");
      ok.addEventListener("click", (ev) => {
        ev.stopPropagation();
        runStep("project_human_decision", {
          projectId: project.id,
          nodeId: node.id,
          approve: true,
          note: null,
        });
      });
      const no = el("button", "", "驳回");
      no.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const note = window.prompt("驳回理由（可选）", "") || "";
        runStep("project_human_decision", {
          projectId: project.id,
          nodeId: node.id,
          approve: false,
          note: note || null,
        });
      });
      gate.appendChild(ok);
      gate.appendChild(no);
      card.appendChild(gate);
    }

    makeDraggable(card, project.id, node.id, pos[node.id]);
    canvas.appendChild(card);
  }

  // ---- events (newest first) ----
  const evList = $("wb-events");
  evList.textContent = "";
  for (const ev of [...wb.events].reverse().slice(0, 200)) {
    const li = el("li");
    li.appendChild(el("span", "ev-ts", formatTime(ev.ts)));
    li.appendChild(el("span", "ev-kind", ev.type));
    if (ev.text) li.appendChild(el("span", "ev-text", String(ev.text).slice(0, 160)));
    evList.appendChild(li);
  }

  // ---- artifacts ----
  const artList = $("wb-artifacts");
  artList.textContent = "";
  for (const a of wb.artifacts) {
    const li = el("li");
    li.appendChild(el("span", "art-name", a.name));
    li.appendChild(el("span", "art-size", `${a.bytes} B`));
    li.addEventListener("click", () => openArtifact(a.name));
    artList.appendChild(li);
  }
}

function makeDraggable(card, projectId, nodeId, start) {
  let drag = null;
  card.addEventListener("pointerdown", (ev) => {
    if (ev.target.closest("button")) return;
    const x = parseFloat(card.style.left) || start.x;
    const y = parseFloat(card.style.top) || start.y;
    drag = { dx: ev.clientX - x, dy: ev.clientY - y, x, y };
    card.classList.add("dragging");
    try {
      card.setPointerCapture(ev.pointerId);
    } catch (_) {
      /* synthetic events have no active pointer */
    }
    ev.preventDefault();
  });
  card.addEventListener("pointermove", (ev) => {
    if (!drag) return;
    drag.x = Math.max(4, ev.clientX - drag.dx);
    drag.y = Math.max(4, ev.clientY - drag.dy);
    card.style.left = drag.x + "px";
    card.style.top = drag.y + "px";
    if (wb.project) {
      drawEdges(wb.project, currentPositions());
    }
  });
  const finish = () => {
    if (!drag) return;
    card.classList.remove("dragging");
    savePosition(projectId, nodeId, Math.round(drag.x), Math.round(drag.y));
    drag = null;
  };
  card.addEventListener("pointerup", finish);
  card.addEventListener("pointercancel", finish);
}

function currentPositions() {
  const pos = {};
  for (const c of $("wb-canvas").querySelectorAll(".node-card")) {
    pos[c.dataset.nodeId] = {
      x: parseFloat(c.style.left) || 0,
      y: parseFloat(c.style.top) || 0,
    };
  }
  return pos;
}

function formatTime(ts) {
  if (!ts) return "--:--:--";
  const d = new Date(ts);
  const p = (n) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

async function openArtifact(name) {
  try {
    const text = await invoke("project_artifact_text", {
      projectId: wb.projectId,
      name,
    });
    $("wb-preview-name").textContent = name;
    $("wb-preview-text").textContent = text;
    $("wb-preview").classList.remove("hidden");
  } catch (e) {
    alert(String(e));
  }
}

/* ---- workbench: run one executor step ---------------------------------- */

async function runStep(cmd, args) {
  if (wb.busy) return;
  wb.busy = true;
  renderProject();
  try {
    const report = await invoke(cmd, args);
    wb.project = report.project;
    wb.graphState = report.state;
    wb.projects = wb.projects.map((p) => (p.id === report.project.id ? report.project : p));
    const last = report.notifications && report.notifications[report.notifications.length - 1];
    if (last) {
      $("wb-sub").textContent = `${report.project.status} · ${last.level}: ${last.message}`;
    }
  } catch (e) {
    console.error(e);
    alert(String(e));
  }
  wb.busy = false;
  await loadProjectData();
  renderProjects();
  renderProject();
}

/* ---- stage geometry ---------------------------------------------------- */

function reportStage() {
  const stage = $("stage");
  const r = stage.getBoundingClientRect();
  const rect = {
    x: Math.round(r.left),
    y: Math.round(r.top),
    width: Math.round(r.width),
    height: Math.round(r.height),
  };
  invoke("stage_set_bounds", { rect }).catch(() => {});
}

/* ---- wiring ------------------------------------------------------------ */

$("btn-min").addEventListener("click", () => invoke("window_minimize").catch(console.error));
$("btn-max").addEventListener("click", () => invoke("window_toggle_maximize").catch(console.error));
$("btn-close").addEventListener("click", () => invoke("window_close").catch(console.error));

for (const t of document.querySelectorAll(".tabs .tab")) {
  t.addEventListener("click", () => switchTab(t.dataset.tab));
}

$("btn-add").addEventListener("click", () => {
  $("account-form").classList.toggle("hidden");
  $("form-error").textContent = "";
  if (!$("account-form").classList.contains("hidden")) $("f-name").focus();
});

$("btn-cancel-add").addEventListener("click", () => {
  $("account-form").classList.add("hidden");
});

$("btn-hibernate").addEventListener("click", async () => {
  try {
    state = await invoke("hibernate_inactive");
    render();
  } catch (e) {
    console.error(e);
  }
});

$("account-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const draft = {
    name: $("f-name").value.trim(),
    url: $("f-url").value.trim(),
    proxyUrl: $("f-proxy").value.trim(),
    userAgentMode: $("f-ua").value,
  };
  try {
    state = await invoke("create_account", { draft });
    $("account-form").reset();
    $("account-form").classList.add("hidden");
    $("form-error").textContent = "";
    render();
    renderBots();
  } catch (e) {
    $("form-error").textContent = String(e);
  }
});

/* ---- bot form ---------------------------------------------------------- */

function fillAccountSelect() {
  const sel = $("b-account");
  sel.textContent = "";
  for (const acc of state.accounts) {
    const o = el("option", "", acc.name);
    o.value = acc.id;
    sel.appendChild(o);
  }
  if (!state.accounts.length) {
    const o = el("option", "", "（先去「账号」建一个账号）");
    o.value = "";
    sel.appendChild(o);
  }
}

$("btn-add-bot").addEventListener("click", () => {
  $("bot-form").classList.toggle("hidden");
  $("bot-error").textContent = "";
  if (!$("bot-form").classList.contains("hidden")) {
    fillAccountSelect();
    $("b-name").focus();
  }
});

$("btn-cancel-bot").addEventListener("click", () => {
  $("bot-form").classList.add("hidden");
});

$("bot-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const draft = {
    accountId: $("b-account").value,
    name: $("b-name").value.trim(),
    role: $("b-role").value,
    roleCard: $("b-card").value.trim(),
    outputFormat: $("b-format").value.trim(),
    privateMemory: $("b-memory").value.trim(),
  };
  try {
    const bot = await invoke("create_bot", { draft });
    $("bot-form").reset();
    $("bot-form").classList.add("hidden");
    $("bot-error").textContent = "";
    await refreshWorkbench();
    fillBotSelect();
    console.log("created bot", bot.id);
  } catch (e) {
    $("bot-error").textContent = String(e);
  }
});

/* ---- project form ------------------------------------------------------ */

function fillBotSelect() {
  const sel = $("p-bot");
  sel.textContent = "";
  for (const bot of wb.bots) {
    const o = el("option", "", `${bot.name}（${bot.role}）`);
    o.value = bot.id;
    sel.appendChild(o);
  }
  if (!wb.bots.length) {
    const o = el("option", "", "（先建一个 Bot）");
    o.value = "";
    sel.appendChild(o);
  }
}

$("btn-add-project").addEventListener("click", () => {
  $("project-form").classList.toggle("hidden");
  $("project-error").textContent = "";
  if (!$("project-form").classList.contains("hidden")) {
    fillBotSelect();
    $("p-name").focus();
  }
});

$("btn-cancel-project").addEventListener("click", () => {
  $("project-form").classList.add("hidden");
});

$("project-form").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const botId = $("p-bot").value;
  const maxRaw = parseInt($("p-max").value, 10);
  const draft = {
    name: $("p-name").value.trim(),
    brief: $("p-brief").value.trim(),
    goal: $("p-goal").value.trim(),
    memberBotIds: botId ? [botId] : [],
    graph: null,
    maxDispatches: Number.isFinite(maxRaw) && maxRaw > 0 ? maxRaw : null,
    requireHumanApproval: false,
  };
  try {
    const project = await invoke("create_project", { draft });
    $("project-form").reset();
    $("project-form").classList.add("hidden");
    $("project-error").textContent = "";
    await refreshWorkbench();
    await selectProject(project.id);
  } catch (e) {
    $("project-error").textContent = String(e);
  }
});

/* ---- workbench buttons ------------------------------------------------- */

$("wb-start").addEventListener("click", () => {
  if (wb.projectId) runStep("project_start", { projectId: wb.projectId });
});

$("wb-pause").addEventListener("click", () => {
  if (wb.projectId) runStep("project_pause", { projectId: wb.projectId });
});

$("wb-resume").addEventListener("click", () => {
  if (wb.projectId) runStep("project_resume", { projectId: wb.projectId });
});

$("wb-preview-close").addEventListener("click", () => {
  $("wb-preview").classList.add("hidden");
});

/* ---- boot -------------------------------------------------------------- */

async function boot() {
  state = await invoke("get_state");
  render();
  await refreshWorkbench();

  await listen("state-changed", (ev) => {
    state = ev.payload;
    render();
    if (wb.tab === "workbench") renderBots();
  });
  await listen("stage-relayout", () => reportStage());
  await listen("project-changed", async (ev) => {
    const report = ev.payload;
    if (!report || !report.project || report.project.id !== wb.projectId) return;
    wb.project = report.project;
    wb.graphState = report.state;
    await loadProjectData();
    renderProjects();
    renderProject();
  });

  const ro = new ResizeObserver(() => reportStage());
  ro.observe($("stage"));
  window.addEventListener("resize", reportStage);

  reportStage();
  if (state.activeAccountId) {
    await activate(state.activeAccountId);
  }
}

boot().catch((e) => {
  console.error(e);
  document.body.textContent = "MuseDesk failed to boot: " + String(e);
});
