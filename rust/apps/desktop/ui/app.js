/* MuseDesk Rust shell (P4) — vanilla JS over window.__TAURI__ (withGlobalTauri). */
const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;
/* P8.39: artifacts above `MAX_MEDIA_BYTES` come back as an `assetPath` and load through the
   Tauri asset protocol (`http://asset.localhost/<encoded path>` on Windows) instead of a Blob. */
const convertFileSrc = window.__TAURI__.core.convertFileSrc;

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
  /* P5: canvas editing */
  catalog: [],
  selectedNodeId: null,
  insFor: null,
  linkFrom: null,
  paletteOpen: false,
  editError: "",
  /* P8.36: port drag-to-connect state (`null` when no drag is in flight) + the click that
     follows a drag's pointerup is muted so it does not start the click-to-link flow */
  drag: null,
  portClickMuted: false,
  previewUrl: null,
  /* P8.46: in-panel round-table tutorial overlay (header 「圆桌教程」) */
  guideOpen: false,
};

function isHibernated(id) {
  return state.hibernated.includes(id);
}

function accountName(id) {
  const a = state.accounts.find((x) => x.id === id);
  return a ? a.name : id;
}

/* ---- accounts ---------------------------------------------------------- */

/* Portrait swatches + helpers ported from the Electron app (src/theme/tokens.ts,
   Sidebar.tsx `extractHost`): the account card shows the color avatar, pin / mute badges,
   `note || host` as its subtitle and a right-click "edit account settings" entry. */
const ACCENT_HEX = {
  sage: "#2f5d46", iris: "#3a4fa0", amber: "#c8641e", rose: "#a8424a",
  sky: "#386c82", plum: "#6b4e71", coral: "#b85a42", slate: "#5b656e",
};
function accentHex(color) { return ACCENT_HEX[color] || ACCENT_HEX.sage; }
function hostOf(url) {
  try { return new URL(url).hostname.replace(/^www\./, ""); } catch (_) { return url; }
}

/* Group filter strip + drag reorder (ported from src/components/Sidebar.tsx). The filter is
   view state only (not persisted); a drop always rewrites the full account order. */
let groupFilter = "__ALL__";
let dragAccountId = null;
let dragOverAccountId = null;

function groupNamesOf(accounts) {
  const names = [];
  for (const a of accounts) {
    const g = (a.group || "").trim();
    if (g && !names.includes(g)) names.push(g);
  }
  return names;
}

function effectiveGroupFilter() {
  const names = groupNamesOf(state.accounts);
  if (groupFilter !== "__ALL__" && groupFilter !== "__UNGROUPED__" && !names.includes(groupFilter)) {
    return "__ALL__";
  }
  return groupFilter;
}

function visibleAccounts() {
  const names = groupNamesOf(state.accounts);
  const filter = effectiveGroupFilter();
  return state.accounts.filter((acc) => {
    if (filter === "__ALL__" || names.length === 0) return true;
    const g = (acc.group || "").trim();
    if (filter === "__UNGROUPED__") return !g;
    return g === filter;
  });
}

function renderGroupFilter() {
  const box = $("group-filter");
  box.textContent = "";
  const names = groupNamesOf(state.accounts);
  const filter = effectiveGroupFilter();
  box.classList.toggle("hidden", names.length === 0);
  if (names.length === 0) return;
  const hasUngrouped = state.accounts.some((a) => !(a.group || "").trim());
  const addChip = (value, text, plain) => {
    const b = el("button", "group-chip" + (filter === value ? " on" : "") + (plain ? " plain" : ""), text);
    b.type = "button";
    b.dataset.filter = value;
    b.addEventListener("click", () => {
      groupFilter = value;
      render();
    });
    box.appendChild(b);
  };
  addChip("__ALL__", "全部", true);
  for (const g of names) addChip(g, g, false);
  if (hasUngrouped) addChip("__UNGROUPED__", "未分组", true);
  if (filter !== "__ALL__") {
    const moon = el("button", "group-hibernate", "⏾");
    moon.type = "button";
    moon.title = "休眠本组后台账号";
    moon.dataset.action = "hibernate-group";
    moon.addEventListener("click", async () => {
      try {
        state = await invoke("hibernate_group", { group: filter === "__UNGROUPED__" ? "" : filter });
        render();
      } catch (e) {
        console.error(e);
      }
    });
    box.appendChild(moon);
  }
}

function clearDragState() {
  dragAccountId = null;
  dragOverAccountId = null;
}

async function dropAccountOn(targetId) {
  const fromId = dragAccountId;
  clearDragState();
  if (fromId && fromId !== targetId) {
    const ids = state.accounts.map((a) => a.id);
    const fromIdx = ids.indexOf(fromId);
    const toIdx = ids.indexOf(targetId);
    if (fromIdx !== -1 && toIdx !== -1) {
      ids.splice(fromIdx, 1);
      ids.splice(toIdx, 0, fromId);
      try {
        state = await invoke("reorder_accounts", { orderedIds: ids });
      } catch (e) {
        console.error(e);
      }
    }
  }
  render();
}

/* Account context menu (ported from electron/menu.ts::showAccountContextMenu). This pass
   covers reload / mute / pin / hibernate-wake / copy note / edit settings / clear login cache /
   delete; the remaining Electron entries are listed in VERIFICATION.md as known gaps. */
let ctxMenuDismiss = null;

function closeAccountMenu() {
  const menu = $("account-menu");
  if (!menu) return;
  menu.classList.add("hidden");
  menu.textContent = "";
  if (ctxMenuDismiss) {
    const undo = ctxMenuDismiss;
    ctxMenuDismiss = null;
    undo();
  }
}

async function copyAccountNote(text) {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (_) {
      /* fall back to execCommand below */
    }
  }
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.style.position = "fixed";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  let copied = false;
  try {
    copied = document.execCommand("copy");
  } catch (_) {
    copied = false;
  }
  ta.remove();
  return copied;
}

function openAccountMenu(acc, x, y) {
  closeAccountMenu();
  const menu = $("account-menu");
  const addItem = (label, opts) => {
    const b = el("button", "ctx-item" + (opts.danger ? " danger" : ""), label);
    b.type = "button";
    b.setAttribute("role", "menuitem");
    b.dataset.action = opts.action;
    if (opts.disabled) {
      b.disabled = true;
      b.classList.add("disabled");
    }
    b.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      if (opts.disabled) return;
      closeAccountMenu();
      try {
        await opts.run();
      } catch (e) {
        console.error(e);
        alert(String(e));
      }
    });
    menu.appendChild(b);
  };
  const note = (acc.note || "").trim();
  const toggleFlag = async (patch) => {
    state = await invoke("update_account", { id: acc.id, patch });
    render();
  };
  addItem("刷新当前账号", {
    action: "reload",
    disabled: isHibernated(acc.id),
    run: async () => {
      await invoke("reload_account", { id: acc.id });
    },
  });
  addItem(acc.muted ? "取消静音" : "静音此账号", {
    action: "mute",
    run: () => toggleFlag({ muted: !acc.muted }),
  });
  addItem(acc.pinned ? "取消防休眠置顶" : "置顶防休眠", {
    action: "pin",
    run: () => toggleFlag({ pinned: !acc.pinned }),
  });
  addItem(isHibernated(acc.id) ? "唤醒账号" : "休眠释放内存", {
    action: "sleep",
    run: async () => {
      state = isHibernated(acc.id)
        ? await invoke("activate_account", { id: acc.id })
        : await invoke("hibernate_account", { id: acc.id });
      render();
    },
  });
  menu.appendChild(el("div", "ctx-sep"));
  addItem("复制备注", {
    action: "copy-note",
    disabled: !note,
    run: async () => {
      if (!(await copyAccountNote(note))) throw new Error("复制到剪贴板失败");
    },
  });
  menu.appendChild(el("div", "ctx-sep"));
  addItem("编辑账号设置…", { action: "edit", run: () => openAccountForm(acc) });
  menu.appendChild(el("div", "ctx-sep"));
  addItem("清除此账号登录缓存…", { action: "clear-data", run: () => clearAccountDataFlow(acc) });
  addItem("删除账号…", { action: "delete", danger: true, run: () => deleteAccountFlow(acc) });

  menu.classList.remove("hidden");
  menu.style.left = "0px";
  menu.style.top = "0px";
  const rect = menu.getBoundingClientRect();
  const left = Math.max(4, Math.min(x, window.innerWidth - rect.width - 4));
  const top = Math.max(4, Math.min(y, window.innerHeight - rect.height - 4));
  menu.style.left = left + "px";
  menu.style.top = top + "px";

  const onDown = (ev) => {
    if (menu.contains(ev.target)) return;
    closeAccountMenu();
  };
  const onKey = (ev) => {
    if (ev.key === "Escape") closeAccountMenu();
  };
  const onScroll = () => closeAccountMenu();
  document.addEventListener("mousedown", onDown, true);
  document.addEventListener("keydown", onKey, true);
  window.addEventListener("scroll", onScroll, true);
  window.addEventListener("blur", onScroll);
  ctxMenuDismiss = () => {
    document.removeEventListener("mousedown", onDown, true);
    document.removeEventListener("keydown", onKey, true);
    window.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("blur", onScroll);
  };
}

async function deleteAccountFlow(acc) {
  if (!window.confirm(`删除账号「${acc.name}」？（不会删除其本地数据目录）`)) return;
  state = await invoke("delete_account", { id: acc.id });
  render();
  renderBots();
}

async function clearAccountDataFlow(acc) {
  if (
    !window.confirm(
      `清除账号「${acc.name}」的本地登录缓存？\n将关闭该账号窗口，并删除其页面数据（Cookie / 本地存储 / 缓存），之后需要重新登录。`
    )
  )
    return;
  state = await invoke("clear_account_data", { id: acc.id });
  render();
}

function render() {
  closeAccountMenu();
  renderGroupFilter();
  const list = $("account-list");
  list.textContent = "";

  for (const acc of visibleAccounts()) {
    const li = document.createElement("li");
    li.className =
      "account-item" +
      (acc.id === state.activeAccountId ? " active" : "") +
      (isHibernated(acc.id) ? " hibernated" : "") +
      (acc.pinned ? " pinned" : "");
    li.dataset.accountId = acc.id;
    li.title = `${acc.name} · 右键打开账号菜单`;
    li.draggable = true;

    const avatar = el("span", "acct-avatar", (acc.name || "?").trim().slice(0, 1).toUpperCase());
    avatar.style.background = accentHex(acc.color);
    avatar.dataset.color = acc.color || "sage";
    li.appendChild(avatar);

    const meta = document.createElement("div");
    meta.className = "meta";
    const nameLine = document.createElement("div");
    nameLine.className = "name-line";
    const name = document.createElement("div");
    name.className = "name";
    name.textContent = acc.name;
    nameLine.appendChild(name);
    if (acc.pinned) nameLine.appendChild(el("span", "acct-badge", "置顶"));
    if (acc.muted) nameLine.appendChild(el("span", "acct-badge mute", "静音"));
    if (acc.group) nameLine.appendChild(el("span", "acct-badge group", acc.group));
    meta.appendChild(nameLine);
    const sub = document.createElement("div");
    sub.className = "url";
    sub.textContent = acc.note || hostOf(acc.url);
    sub.title = acc.url;
    meta.appendChild(sub);
    li.appendChild(meta);

    const actions = document.createElement("div");
    actions.className = "row-actions";

    const gear = document.createElement("button");
    gear.title = "编辑账号设置";
    gear.textContent = "⚙";
    gear.addEventListener("click", (ev) => {
      ev.stopPropagation();
      openAccountForm(acc);
    });
    actions.appendChild(gear);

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
      try {
        await deleteAccountFlow(acc);
      } catch (e) {
        console.error(e);
      }
    });
    actions.appendChild(del);
    li.appendChild(actions);

    li.addEventListener("click", () => activate(acc.id));
    li.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      openAccountMenu(acc, ev.clientX, ev.clientY);
    });
    li.addEventListener("dragstart", (ev) => {
      dragAccountId = acc.id;
      if (ev.dataTransfer) {
        ev.dataTransfer.effectAllowed = "move";
        ev.dataTransfer.setData("text/plain", acc.id);
      }
      li.classList.add("dragging");
    });
    li.addEventListener("dragover", (ev) => {
      if (!dragAccountId || dragAccountId === acc.id) return;
      ev.preventDefault();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
      if (dragOverAccountId !== acc.id) {
        if (dragOverAccountId) {
          const prev = list.querySelector('[data-account-id="' + dragOverAccountId + '"]');
          if (prev) prev.classList.remove("drag-over");
        }
        dragOverAccountId = acc.id;
        li.classList.add("drag-over");
      }
    });
    li.addEventListener("dragleave", () => {
      if (dragOverAccountId === acc.id) dragOverAccountId = null;
      li.classList.remove("drag-over");
    });
    li.addEventListener("drop", (ev) => {
      ev.preventDefault();
      dropAccountOn(acc.id);
    });
    li.addEventListener("dragend", () => {
      clearDragState();
      li.classList.remove("dragging");
      for (const n of list.querySelectorAll(".drag-over")) n.classList.remove("drag-over");
    });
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
    if (!wb.catalog.length) wb.catalog = await invoke("graph_catalog");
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
    wb.selectedNodeId = null;
    wb.linkFrom = null;
  }
  renderPalette();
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
  wb.selectedNodeId = null;
  wb.insFor = null;
  wb.linkFrom = null;
  wb.editError = "";
  wb.paletteOpen = false;
  renderProjects();
  renderPalette();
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

/* ---- P5: graph editing helpers ----------------------------------------- */

function cssEsc(s) {
  return window.CSS && CSS.escape ? CSS.escape(String(s)) : String(s).replace(/["\\]/g, "\\$&");
}

function kindInfo(kind) {
  return wb.catalog.find((k) => k.kind === kind) || null;
}

function portsOf(kind) {
  const info = kindInfo(kind);
  return info ? { inputs: info.inputs || [], outputs: info.outputs || [] } : { inputs: [], outputs: [] };
}

function portType(kind, port, dir) {
  const ps = portsOf(kind);
  const list = dir === "out" ? ps.outputs : ps.inputs;
  const hit = list.find((p) => p.name === port);
  return hit ? hit.ty : null;
}

function typesCompatible(a, b) {
  return a === "any" || b === "any" || a === b;
}

function cloneGraph(graph) {
  return JSON.parse(JSON.stringify(graph || { nodes: [], edges: [] }));
}

function memberBotIdsOf(graph) {
  const ids = [];
  for (const n of graph.nodes || []) {
    const cfg = n.config || {};
    if (n.type === "bot_chat" && cfg.botId && !ids.includes(cfg.botId)) ids.push(cfg.botId);
    if (n.type === "bot_pool" && Array.isArray(cfg.botIds)) {
      for (const b of cfg.botIds) if (b && !ids.includes(b)) ids.push(b);
    }
    // P7.1: a merge_judge with a judge bot also names a member bot
    if (n.type === "merge_judge" && cfg.judgeBotId && !ids.includes(cfg.judgeBotId)) ids.push(cfg.judgeBotId);
    // P8.35: a group_chat names its members plus the lead / decider / reviewer bots
    if (n.type === "group_chat") {
      if (Array.isArray(cfg.botIds)) {
        for (const b of cfg.botIds) if (b && !ids.includes(b)) ids.push(b);
      }
      for (const key of ["leadBotId", "deciderBotId", "reviewerBotId"]) {
        if (cfg[key] && !ids.includes(cfg[key])) ids.push(cfg[key]);
      }
    }
    // P8.36: a video_generate runs on the account webview of its bot
    if (n.type === "video_generate" && cfg.botId && !ids.includes(cfg.botId)) ids.push(cfg.botId);
  }
  return ids;
}

const NODE_ID_BASE = {
  input_text: "in",
  input_file: "file",
  bot_chat: "bot",
  bot_pool: "pool",
  group_chat: "group",
  video_generate: "video",
  video_compose: "compose",
  merge_concat: "concat",
  merge_vote: "vote",
  merge_judge: "judge",
  branch_if: "branch",
  loop_map: "loop",
  human_gate: "gate",
  transform: "xform",
  output_file: "out",
  trigger_schedule: "cron",
  subgraph: "sub",
};

function nextNodeId(graph, kind) {
  const base = NODE_ID_BASE[kind] || "node";
  const used = new Set((graph.nodes || []).map((n) => n.id));
  if (!used.has(base)) return base;
  let i = 2;
  while (used.has(base + i)) i++;
  return base + i;
}

/* Writes the edited graph back through `update_project`; on failure reloads the persisted
   project so the canvas never shows an unpersisted graph. */
async function saveGraph(graph) {
  if (!wb.projectId) return false;
  try {
    const project = await invoke("update_project", {
      id: wb.projectId,
      patch: { graph, memberBotIds: memberBotIdsOf(graph) },
    });
    wb.project = project;
    wb.projects = wb.projects.map((p) => (p.id === project.id ? project : p));
    wb.editError = "";
    await loadProjectData();
    renderProjects();
    renderProject();
    return true;
  } catch (e) {
    wb.editError = String(e);
    await loadProjectData();
    renderProjects();
    renderProject();
    return false;
  }
}

async function editGraph(mutator) {
  if (!wb.project || wb.busy) return false;
  const graph = cloneGraph(wb.project.graph);
  if (mutator(graph) === false) return false;
  return saveGraph(graph);
}

async function addNode(kind) {
  const info = kindInfo(kind);
  if (!info || !wb.project || wb.busy) return;
  wb.editError = "";
  wb.paletteOpen = false;
  await editGraph((g) => {
    const id = nextNodeId(g, kind);
    const config = JSON.parse(JSON.stringify(info.defaultConfig || {}));
    const first = wb.bots.find((b) => b.enabled) || wb.bots[0];
    if (kind === "bot_chat" || kind === "video_generate") config.botId = first ? first.id : "";
    if (kind === "bot_pool") config.botIds = first ? [first.id] : [];
    if (kind === "group_chat") {
      // P8.35: default round table = the first two enabled bots as members, the third (if any)
      // as the outside reviewer; `reworkFrom` starts at the first member
      const usable = wb.bots.filter((b) => b.enabled);
      const pool = usable.length ? usable : wb.bots;
      config.botIds = pool.slice(0, 2).map((b) => b.id);
      config.reviewerBotId = pool.length > 2 ? pool[2].id : "";
      config.reworkFrom = config.botIds[0] || "";
    }
    g.nodes.push({ id, type: kind, title: info.label, config });
    // park the new card below everything that already has a position
    const pos = layoutPositions(wb.project);
    let maxY = 20;
    for (const nid in pos) maxY = Math.max(maxY, pos[nid].y + CARD_H + 24);
    savePosition(wb.projectId, id, 28, maxY);
    wb.selectedNodeId = id;
    wb.insFor = null;
    return true;
  });
  renderPalette();
}

async function deleteNode(nodeId) {
  if (!wb.project || wb.busy) return;
  wb.editError = "";
  await editGraph((g) => {
    g.nodes = g.nodes.filter((n) => n.id !== nodeId);
    g.edges = g.edges.filter((e) => e.from.node !== nodeId && e.to.node !== nodeId);
  });
  if (wb.selectedNodeId === nodeId) {
    wb.selectedNodeId = null;
    wb.insFor = null;
  }
  if (wb.linkFrom && wb.linkFrom.node === nodeId) wb.linkFrom = null;
  renderProject();
}

async function deleteEdge(index) {
  if (!wb.project || wb.busy) return;
  wb.editError = "";
  await editGraph((g) => {
    if (index < 0 || index >= g.edges.length) return false;
    g.edges.splice(index, 1);
    return true;
  });
}

function selectNode(id) {
  if (wb.busy) return;
  if (wb.selectedNodeId === id) return;
  wb.selectedNodeId = id;
  wb.insFor = null;
  renderProject();
}

function onPortClick(nodeId, port, dir, ty) {
  if (wb.busy) return;
  if (wb.portClickMuted) return;
  if (dir === "out") {
    const same = wb.linkFrom && wb.linkFrom.node === nodeId && wb.linkFrom.port === port;
    wb.linkFrom = same ? null : { node: nodeId, port, ty };
    wb.editError = "";
    renderProject();
    return;
  }
  if (!wb.linkFrom) {
    wb.editError = "先点一个输出端口（卡片右侧），再点目标节点的输入端口";
    renderProject();
    return;
  }
  const from = wb.linkFrom;
  wb.linkFrom = null;
  connectPorts(from, { node: nodeId, port });
}

/* P8.36: single source of truth for "may these two ports be connected" — used by the click flow
   (`connectPorts`) and by the drag ghost verdict, so both paths reject the same edges with the
   same wording. `from` must be an out port, `to` an in port. */
function edgeVerdict(from, to) {
  const g = (wb.project && wb.project.graph) || { nodes: [], edges: [] };
  const fromNode = (g.nodes || []).find((n) => n.id === from.node);
  const toNode = (g.nodes || []).find((n) => n.id === to.node);
  if (!fromNode || !toNode) return { verdict: "bad", reason: "节点不存在" };
  if (from.node === to.node) return { verdict: "bad", reason: "不能连自己" };
  const ft = portType(fromNode.type, from.port, "out");
  const tt = portType(toNode.type, to.port, "in");
  if (!ft || !tt) {
    return { verdict: "bad", reason: `未知端口：${from.node}.${from.port} → ${to.node}.${to.port}` };
  }
  if (!typesCompatible(ft, tt)) {
    return {
      verdict: "bad",
      reason: `端口类型不匹配：${from.node}.${from.port}(${ft}) → ${to.node}.${to.port}(${tt})`,
    };
  }
  const dup = (g.edges || []).some(
    (e) => e.from.node === from.node && e.from.port === from.port && e.to.node === to.node && e.to.port === to.port
  );
  if (dup) return { verdict: "bad", reason: "这条连线已经存在" };
  return { verdict: "ok", reason: "" };
}

async function connectPorts(from, to) {
  if (!wb.project || wb.busy) return;
  wb.editError = "";
  const v = edgeVerdict(from, to);
  if (v.verdict !== "ok") {
    wb.editError = v.reason;
    renderProject();
    return;
  }
  const g = cloneGraph(wb.project.graph);
  g.edges.push({ from: { node: from.node, port: from.port }, to: { node: to.node, port: to.port } });
  await saveGraph(g);
}

function anchorOf(canvas, cr, ref, dir) {
  const portEl = canvas.querySelector(
    `.port.${dir}[data-node-id="${cssEsc(ref.node)}"][data-port="${cssEsc(ref.port)}"]`
  );
  if (portEl) {
    const r = portEl.getBoundingClientRect();
    return {
      x: r.left - cr.left + canvas.scrollLeft + (dir === "out" ? r.width : 0),
      y: r.top - cr.top + canvas.scrollTop + r.height / 2,
    };
  }
  const card = canvas.querySelector(`.node-card[data-node-id="${cssEsc(ref.node)}"]`);
  if (!card) return null;
  const r = card.getBoundingClientRect();
  return {
    x: r.left - cr.left + canvas.scrollLeft + (dir === "out" ? r.width : 0),
    y: r.top - cr.top + canvas.scrollTop + r.height / 2,
  };
}

/* ---- P8.36: drag a port to connect (canvas geometry stays put) ---------- */

const DRAG_THRESHOLD = 6;

function portAnchor(canvas, cr, el, dir) {
  const r = el.getBoundingClientRect();
  return {
    x: r.left - cr.left + canvas.scrollLeft + (dir === "out" ? r.width : 0),
    y: r.top - cr.top + canvas.scrollTop + r.height / 2,
  };
}

function portElOf(canvas, ref) {
  if (!ref) return null;
  return canvas.querySelector(
    `.port.${ref.dir}[data-node-id="${cssEsc(ref.node)}"][data-port="${cssEsc(ref.port)}"]`
  );
}

function dragVerdict(d, hit) {
  if (!hit) return { verdict: "none", reason: "" };
  const to = { node: hit.dataset.nodeId, port: hit.dataset.port, dir: hit.dataset.dir };
  if (!to.node || !to.port) return { verdict: "none", reason: "" };
  if (to.dir === d.dir) {
    return { verdict: "bad", reason: "只能把输出端口连到输入端口（一边一个）" };
  }
  // normalize to out -> in, whichever end the drag started from
  const from = d.dir === "out" ? { node: d.node, port: d.port } : { node: to.node, port: to.port };
  const target = d.dir === "out" ? { node: to.node, port: to.port } : { node: d.node, port: d.port };
  // self-loops are rejected by edgeVerdict too, so the click flow and the drag share one wording
  return edgeVerdict(from, target);
}

function onPortPointerDown(ev, portEl) {
  if (wb.busy || !wb.project) return;
  if (ev.button !== undefined && ev.button !== 0) return;
  const node = portEl.dataset.nodeId;
  const port = portEl.dataset.port;
  const dir = portEl.dataset.dir;
  const ty = portEl.dataset.ty;
  if (!node || !port || !dir) return;
  ev.stopPropagation();
  wb.drag = {
    node,
    port,
    dir,
    ty,
    startX: ev.clientX,
    startY: ev.clientY,
    x: ev.clientX,
    y: ev.clientY,
    moved: false,
    hover: null,
    hoverEl: null,
    verdict: "none",
    reason: "",
  };
  window.addEventListener("pointermove", onDragMove);
  window.addEventListener("pointerup", onDragEnd);
  window.addEventListener("pointercancel", onDragCancel);
}

function removeDragListeners() {
  window.removeEventListener("pointermove", onDragMove);
  window.removeEventListener("pointerup", onDragEnd);
  window.removeEventListener("pointercancel", onDragCancel);
}

function onDragMove(ev) {
  const d = wb.drag;
  if (!d) return;
  d.x = ev.clientX;
  d.y = ev.clientY;
  if (!d.moved) {
    if (Math.hypot(d.x - d.startX, d.y - d.startY) < DRAG_THRESHOLD) return;
    d.moved = true;
    // a drag replaces any half-finished click-to-link selection
    if (wb.linkFrom) {
      wb.linkFrom = null;
      for (const p of document.querySelectorAll("#wb-canvas .port.target")) p.classList.remove("target");
    }
    document.body.classList.add("port-dragging");
    showGhost(true);
  }
  ev.preventDefault();
  updateDragHover();
  drawGhost();
}

function showGhost(on) {
  const ghost = $("wb-ghost");
  if (!ghost) return;
  ghost.classList.toggle("hidden", !on);
}

function updateDragHover() {
  const d = wb.drag;
  const canvas = $("wb-canvas");
  const el = document.elementFromPoint(d.x, d.y);
  const hit = el && el.closest ? el.closest(".port") : null;
  const res = hit ? dragVerdict(d, hit) : { verdict: "none", reason: "" };
  if (d.hoverEl && d.hoverEl !== hit) d.hoverEl.classList.remove("drop-ok", "drop-bad");
  if (hit) {
    hit.classList.toggle("drop-ok", res.verdict === "ok");
    hit.classList.toggle("drop-bad", res.verdict === "bad");
  }
  d.hoverEl = hit;
  d.hover = hit
    ? { node: hit.dataset.nodeId, port: hit.dataset.port, dir: hit.dataset.dir }
    : null;
  d.verdict = res.verdict;
  d.reason = res.reason;
  const hint = $("wb-link-hint");
  if (hint) {
    const from = d.dir === "out" ? `${d.node}.${d.port}` : d.hover ? `${d.hover.node}.${d.hover.port}` : "";
    const to = d.dir === "out" ? (d.hover ? `${d.hover.node}.${d.hover.port}` : "") : `${d.node}.${d.port}`;
    let text = "拖到目标端口上松手（Esc 取消）";
    if (res.verdict === "ok") text = `松手连线 ${from} → ${to}`;
    if (res.verdict === "bad") text = res.reason;
    hint.textContent = text;
    hint.classList.remove("hidden");
  }
}

function drawGhost() {
  const d = wb.drag;
  const ghost = $("wb-ghost");
  const canvas = $("wb-canvas");
  if (!ghost || !canvas) return;
  if (!d || !d.moved) {
    showGhost(false);
    return;
  }
  const cr = canvas.getBoundingClientRect();
  const edgesSvg = $("wb-edges");
  if (edgesSvg) {
    ghost.setAttribute("width", edgesSvg.getAttribute("width") || "2400");
    ghost.setAttribute("height", edgesSvg.getAttribute("height") || "1600");
  }
  const path = ghost.querySelector(".ghost-line");
  if (!path) return;
  const fromEl = portElOf(canvas, d);
  if (!fromEl) {
    showGhost(false);
    return;
  }
  const a = portAnchor(canvas, cr, fromEl, d.dir);
  const hoverEl = d.hover ? portElOf(canvas, d.hover) : null;
  const b = hoverEl
    ? portAnchor(canvas, cr, hoverEl, d.hover.dir)
    : { x: d.x - cr.left + canvas.scrollLeft, y: d.y - cr.top + canvas.scrollTop };
  // the curve always runs out -> in, so an in->out drag draws the same shape reversed
  const out = d.dir === "out" ? a : b;
  const inn = d.dir === "out" ? b : a;
  const dx = Math.max(36, Math.abs(inn.x - out.x) / 2);
  path.setAttribute("d", `M ${out.x} ${out.y} C ${out.x + dx} ${out.y}, ${inn.x - dx} ${inn.y}, ${inn.x} ${inn.y}`);
  path.classList.toggle("bad", d.verdict === "bad");
  showGhost(true);
}

function endDragCommon() {
  const d = wb.drag;
  if (!d) return null;
  removeDragListeners();
  if (d.hoverEl) d.hoverEl.classList.remove("drop-ok", "drop-bad");
  document.body.classList.remove("port-dragging");
  showGhost(false);
  const hint = $("wb-link-hint");
  if (hint) {
    hint.textContent = "";
    hint.classList.add("hidden");
  }
  wb.drag = null;
  return d;
}

function mutePortClick() {
  wb.portClickMuted = true;
  setTimeout(() => {
    wb.portClickMuted = false;
  }, 0);
}

function onDragEnd(ev) {
  const d = endDragCommon();
  if (!d) return;
  if (!d.moved) return; // a plain click: the click handler runs the click-to-link flow
  mutePortClick();
  if (!d.hover || d.verdict === "none") return; // dropped on empty canvas: silent cancel
  if (d.verdict === "bad") {
    wb.editError = d.reason;
    renderProject();
    return;
  }
  const from = d.dir === "out" ? { node: d.node, port: d.port } : { node: d.hover.node, port: d.hover.port };
  const to = d.dir === "out" ? { node: d.hover.node, port: d.hover.port } : { node: d.node, port: d.port };
  wb.linkFrom = null;
  connectPorts(from, to);
}

function onDragCancel() {
  const d = endDragCommon();
  if (d && d.moved) mutePortClick();
}

function drawEdges(project) {
  const svg = $("wb-edges");
  const canvas = $("wb-canvas");
  svg.textContent = "";
  if (!project) return;
  const cr = canvas.getBoundingClientRect();
  const ns = "http://www.w3.org/2000/svg";
  const edges = project.graph.edges || [];
  edges.forEach((e, index) => {
    const a = anchorOf(canvas, cr, e.from, "out");
    const b = anchorOf(canvas, cr, e.to, "in");
    if (!a || !b) return;
    const dx = Math.max(36, Math.abs(b.x - a.x) / 2);
    const d = `M ${a.x} ${a.y} C ${a.x + dx} ${a.y}, ${b.x - dx} ${b.y}, ${b.x} ${b.y}`;
    // P8.36: a 14 px transparent hit path (easy to click for delete) under the visible line
    const hit = document.createElementNS(ns, "path");
    hit.setAttribute("d", d);
    hit.setAttribute("class", "edge-hit");
    hit.setAttribute("data-edge-index", String(index));
    const title = document.createElementNS(ns, "title");
    title.textContent = `${e.from.node}.${e.from.port} → ${e.to.node}.${e.to.port}（点击删除）`;
    hit.appendChild(title);
    hit.addEventListener("click", () => {
      if (wb.busy) return;
      if (!window.confirm(`删除连线 ${e.from.node}.${e.from.port} → ${e.to.node}.${e.to.port}？`)) return;
      deleteEdge(index);
    });
    svg.appendChild(hit);
    const path = document.createElementNS(ns, "path");
    path.setAttribute("d", d);
    path.setAttribute("class", "edge-line");
    path.setAttribute("data-edge-index", String(index));
    svg.appendChild(path);
  });
  // grow the svg so scrolled content stays drawn
  let maxX = 0;
  let maxY = 0;
  for (const c of canvas.querySelectorAll(".node-card")) {
    maxX = Math.max(maxX, (parseFloat(c.style.left) || 0) + c.offsetWidth + 80);
    maxY = Math.max(maxY, (parseFloat(c.style.top) || 0) + c.offsetHeight + 80);
  }
  svg.setAttribute("width", String(Math.max(1200, maxX)));
  svg.setAttribute("height", String(Math.max(800, maxY)));
}

function nodeOutputText(run) {
  if (!run || !run.output) return "";
  const out = run.output;
  if (typeof out === "string") return out;
  if (typeof out === "object") {
    if (out.video && typeof out.file === "string" && out.file.trim()) return out.file;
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

/* P8.36: the newest `node.video_task` event for a node, parsed into a progress bar state.
   Event texts look like `vt-xxxx processing 40%`, `vt-xxxx completed: file`, `vt-xxxx failed: …`.
   Keyword branches run before the percentage regex so `failed: config: … 30%` is not read as a
   progress tick; the regex only accepts the exact `TASKID STATUS N%` shape the runtime emits. */
function videoProgressOf(nodeId) {
  for (let i = wb.events.length - 1; i >= 0; i--) {
    const ev = wb.events[i];
    if (!ev || ev.type !== "node.video_task" || ev.taskId !== nodeId) continue;
    const text = typeof ev.text === "string" ? ev.text : "";
    if (!text) continue;
    if (text.indexOf("completed:") >= 0) return { status: "completed", percent: 100 };
    if (text.indexOf("interrupted") >= 0) return { status: "interrupted", percent: null };
    if (text.indexOf("submit busy") >= 0) return { status: "busy", percent: null };
    if (text.indexOf("timeout") >= 0 || text.indexOf("failed") >= 0) return { status: "failed", percent: null };
    if (text.indexOf("cancelled") >= 0) return { status: "cancelled", percent: null };
    if (text.indexOf("submitted") >= 0) return { status: "submitted", percent: 0 };
    const pct = /^\S+ ([a-z_]+) (\d+)%$/.exec(text);
    if (pct) return { status: pct[1], percent: Number(pct[2]) };
  }
  return null;
}

function renderEditBars() {
  const err = $("wb-edit-error");
  if (wb.editError) {
    err.textContent = wb.editError;
    err.classList.remove("hidden");
  } else {
    err.textContent = "";
    err.classList.add("hidden");
  }
  const hint = $("wb-link-hint");
  if (wb.linkFrom) {
    hint.textContent = `从 ${wb.linkFrom.node}.${wb.linkFrom.port}（${wb.linkFrom.ty}）连线中… 点目标节点的输入端口，Esc 取消`;
    hint.classList.remove("hidden");
  } else {
    hint.textContent = "";
    hint.classList.add("hidden");
  }
}

function renderPalette() {
  const box = $("wb-palette");
  box.textContent = "";
  if (!wb.paletteOpen || !wb.project) {
    box.classList.add("hidden");
    return;
  }
  box.classList.remove("hidden");
  box.appendChild(el("div", "palette-title", "添加节点"));
  for (const info of wb.catalog) {
    const b = el("button", "palette-item" + (info.executable ? "" : " reducer-only"));
    b.dataset.kind = info.kind;
    b.appendChild(el("span", "palette-name", info.label));
    b.appendChild(el("span", "palette-kind", info.kind + (info.executable ? "" : " · 执行器未支持")));
    const ins = (info.inputs || []).map((p) => `${p.name}:${p.ty}`).join(", ") || "无";
    const outs = (info.outputs || []).map((p) => `${p.name}:${p.ty}`).join(", ") || "无";
    b.title = `输入：${ins} ／ 输出：${outs}`;
    b.addEventListener("click", () => addNode(info.kind));
    box.appendChild(b);
  }
}

function readConfigArea() {
  try {
    const v = JSON.parse($("ins-config").value.trim() || "{}");
    return v && typeof v === "object" && !Array.isArray(v) ? v : {};
  } catch (_) {
    return {};
  }
}

function writeConfigArea(cfg) {
  $("ins-config").value = JSON.stringify(cfg, null, 2);
}

/* P7.1: write one typed field into the config JSON; an empty value removes the key so the
   executor's default applies (`path` / `cron` / `template` / `judgeBotId` / `projectId` /
   `maxItems`). */
function setCfgField(key, value) {
  const cfg = readConfigArea();
  if (value === "" || value === null || value === undefined) delete cfg[key];
  else cfg[key] = value;
  writeConfigArea(cfg);
}

/* P8.36: read a numeric inspector input, clamp it into `[min, max]` and write it back into the
   config JSON; a blank input removes the key so the executor default applies. */
function clampCfgNum(inputId, key, min, max) {
  const raw = ($(inputId).value || "").trim();
  if (raw === "") return setCfgField(key, "");
  const n = parseInt(raw, 10);
  setCfgField(key, Number.isFinite(n) ? Math.max(min, Math.min(max, n)) : "");
}

function syncPoolBots() {
  const cfg = readConfigArea();
  cfg.botIds = [...document.querySelectorAll("#ins-bots input:checked")].map((c) => c.value);
  writeConfigArea(cfg);
}

/* P8.35: bot <select> with an optional "none" entry ("" = use the executor default).
   (Named fillGroupBotSelect: the project form already owns `fillBotSelect`.) */
function fillGroupBotSelect(sel, noneLabel, cur) {
  sel.textContent = "";
  if (noneLabel !== null) {
    const none = el("option", "", noneLabel);
    none.value = "";
    sel.appendChild(none);
  }
  for (const b of wb.bots) {
    const o = el("option", "", `${b.name}（${b.role}）${b.enabled ? "" : " · 已停用"}`);
    o.value = b.id;
    sel.appendChild(o);
  }
  if (cur && !wb.bots.some((b) => b.id === cur)) {
    const o = el("option", "", `（未知 Bot：${cur}）`);
    o.value = cur;
    sel.appendChild(o);
  }
  sel.value = cur || "";
}

/* P8.35: multi-select bot checkboxes; `onChange` rewrites the matching config key */
function fillGroupBotChecks(wrap, cur, onChange) {
  wrap.textContent = "";
  if (!wb.bots.length) wrap.appendChild(el("div", "ins-label", "（没有 Bot，先去左侧建一个）"));
  for (const b of wb.bots) {
    const lab = el("label", "ins-bot-check");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.value = b.id;
    cb.checked = cur.includes(b.id);
    cb.addEventListener("change", onChange);
    lab.appendChild(cb);
    lab.appendChild(el("span", "", `${b.name}（${b.role}）`));
    wrap.appendChild(lab);
  }
}

function syncGroupBots() {
  const cfg = readConfigArea();
  cfg.botIds = [...document.querySelectorAll("#ins-group-bots input:checked")].map((c) => c.value);
  writeConfigArea(cfg);
}

function syncGroupDelegates() {
  const cfg = readConfigArea();
  cfg.delegateBotIds = [...document.querySelectorAll("#ins-group-delegates input:checked")].map((c) => c.value);
  writeConfigArea(cfg);
}

function renderInspector() {
  const box = $("wb-inspector");
  const node =
    wb.project && wb.selectedNodeId
      ? wb.project.graph.nodes.find((n) => n.id === wb.selectedNodeId)
      : null;
  if (!node) {
    box.classList.add("hidden");
    wb.insFor = null;
    return;
  }
  box.classList.remove("hidden");
  // keep in-progress edits unless the selection changed or a save forced a refill
  if (wb.insFor === node.id) return;
  wb.insFor = node.id;
  $("ins-id").textContent = node.id;
  $("ins-title").value = node.title || "";
  $("ins-config").value = JSON.stringify(node.config || {}, null, 2);
  $("ins-error").textContent = "";

  $("ins-bot-row").classList.toggle("hidden", node.type !== "bot_chat");
  $("ins-bots-row").classList.toggle("hidden", node.type !== "bot_pool");
  $("ins-path-row").classList.toggle("hidden", node.type !== "input_file");
  $("ins-judge-row").classList.toggle("hidden", node.type !== "merge_judge");
  $("ins-loop-row").classList.toggle("hidden", node.type !== "loop_map");
  $("ins-sub-row").classList.toggle("hidden", node.type !== "subgraph");
  $("ins-cron-row").classList.toggle("hidden", node.type !== "trigger_schedule");
  $("ins-group-row").classList.toggle("hidden", node.type !== "group_chat");
  $("ins-video-row").classList.toggle("hidden", node.type !== "video_generate");
  $("ins-compose-row").classList.toggle("hidden", node.type !== "video_compose");

  if (node.type === "bot_chat") {
    const sel = $("ins-bot");
    sel.textContent = "";
    for (const b of wb.bots) {
      const o = el("option", "", `${b.name}（${b.role}）${b.enabled ? "" : " · 已停用"}`);
      o.value = b.id;
      sel.appendChild(o);
    }
    const cur = (node.config && node.config.botId) || "";
    if (!wb.bots.length) {
      const o = el("option", "", "（没有 Bot，先去左侧建一个）");
      o.value = "";
      sel.appendChild(o);
    } else if (cur && !wb.bots.some((b) => b.id === cur)) {
      const o = el("option", "", `（未知 Bot：${cur}）`);
      o.value = cur;
      sel.appendChild(o);
    }
    sel.value = cur;
  }

  if (node.type === "bot_pool") {
    const wrap = $("ins-bots");
    wrap.textContent = "";
    const cur = node.config && Array.isArray(node.config.botIds) ? node.config.botIds : [];
    if (!wb.bots.length) wrap.appendChild(el("div", "ins-label", "（没有 Bot，先去左侧建一个）"));
    for (const b of wb.bots) {
      const lab = el("label", "ins-bot-check");
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.value = b.id;
      cb.checked = cur.includes(b.id);
      cb.addEventListener("change", syncPoolBots);
      lab.appendChild(cb);
      lab.appendChild(el("span", "", `${b.name}（${b.role}）`));
      wrap.appendChild(lab);
    }
  }

  /* ---- P7.1: per-kind typed fields (input_file / merge_judge / loop_map / subgraph /
     trigger_schedule); everything else stays in the raw config textarea ---- */

  if (node.type === "input_file") {
    $("ins-path").value = (node.config && node.config.path) || "";
  }

  if (node.type === "merge_judge") {
    const sel = $("ins-judge");
    sel.textContent = "";
    const none = el("option", "", "（不选：关键词评分）");
    none.value = "";
    sel.appendChild(none);
    for (const b of wb.bots) {
      const o = el("option", "", `${b.name}（${b.role}）${b.enabled ? "" : " · 已停用"}`);
      o.value = b.id;
      sel.appendChild(o);
    }
    const cur = (node.config && node.config.judgeBotId) || "";
    if (cur && !wb.bots.some((b) => b.id === cur)) {
      const o = el("option", "", `（未知 Bot：${cur}）`);
      o.value = cur;
      sel.appendChild(o);
    }
    sel.value = cur;
  }

  if (node.type === "loop_map") {
    const cfg = node.config || {};
    $("ins-template").value = typeof cfg.template === "string" ? cfg.template : "";
    $("ins-max-items").value =
      cfg.maxItems === undefined || cfg.maxItems === null ? "" : String(cfg.maxItems);
  }

  if (node.type === "subgraph") {
    const sel = $("ins-sub-project");
    sel.textContent = "";
    const none = el("option", "", "（选择项目）");
    none.value = "";
    sel.appendChild(none);
    for (const p of wb.projects || []) {
      if (p.id === wb.projectId) continue; // a subgraph cannot reference its own project
      const o = el("option", "", p.name || p.id);
      o.value = p.id;
      sel.appendChild(o);
    }
    const cur = (node.config && node.config.projectId) || "";
    if (cur && !(wb.projects || []).some((p) => p.id === cur)) {
      const o = el("option", "", `（未知项目：${cur}）`);
      o.value = cur;
      sel.appendChild(o);
    }
    sel.value = cur;
  }

  if (node.type === "trigger_schedule") {
    $("ins-cron").value = (node.config && node.config.cron) || "";
  }

  if (node.type === "group_chat") {
    const cfg = node.config || {};
    $("ins-group-mode").value =
      typeof cfg.mode === "string" && cfg.mode ? cfg.mode : "round_robin";
    fillGroupBotSelect($("ins-group-lead"), "（默认：第一位成员）", cfg.leadBotId || "");
    fillGroupBotSelect($("ins-group-decider"), "（不选：按顺序轮转）", cfg.deciderBotId || "");
    fillGroupBotSelect($("ins-group-reviewer"), "（不选：无审核）", cfg.reviewerBotId || "");
    fillGroupBotSelect($("ins-group-rework-from"), "（默认：第一位成员）", cfg.reworkFrom || "");
    $("ins-group-max-reworks").value =
      cfg.maxReworks === undefined || cfg.maxReworks === null ? "" : String(cfg.maxReworks);
    $("ins-group-max-turns").value =
      cfg.maxTurns === undefined || cfg.maxTurns === null ? "" : String(cfg.maxTurns);
    fillGroupBotChecks(
      $("ins-group-bots"),
      Array.isArray(cfg.botIds) ? cfg.botIds : [],
      syncGroupBots
    );
    fillGroupBotChecks(
      $("ins-group-delegates"),
      Array.isArray(cfg.delegateBotIds) ? cfg.delegateBotIds : [],
      syncGroupDelegates
    );
  }

  /* ---- P8.36: video_generate / video_compose typed fields ---- */

  if (node.type === "video_generate") {
    const cfg = node.config || {};
    fillGroupBotSelect($("ins-video-bot"), "（选择跑任务的 Bot）", cfg.botId || "");
    $("ins-video-duration").value = String(cfg.durationSec || 8);
    $("ins-video-aspect").value = cfg.aspect === "16:9" ? "16:9" : "9:16";
    $("ins-video-prompt").value = typeof cfg.prompt === "string" ? cfg.prompt : "";
    $("ins-video-timeout").value = cfg.timeoutSec === undefined || cfg.timeoutSec === null ? "" : String(cfg.timeoutSec);
    $("ins-video-poll").value = cfg.pollMs === undefined || cfg.pollMs === null ? "" : String(cfg.pollMs);
    $("ins-video-busy").value = cfg.busyRetries === undefined || cfg.busyRetries === null ? "" : String(cfg.busyRetries);
  }

  if (node.type === "video_compose") {
    const cfg = node.config || {};
    $("ins-compose-aspect").value = cfg.aspect === "16:9" ? "16:9" : "9:16";
    $("ins-compose-height").value = cfg.height === undefined || cfg.height === null ? "" : String(cfg.height);
    $("ins-compose-fps").value = cfg.fps === undefined || cfg.fps === null ? "" : String(cfg.fps);
    $("ins-compose-fit").value = cfg.fit === "cover" ? "cover" : "contain";
    $("ins-compose-ffmpeg").value = typeof cfg.ffmpegPath === "string" ? cfg.ffmpegPath : "";
    $("ins-compose-timeout").value = cfg.timeoutSec === undefined || cfg.timeoutSec === null ? "" : String(cfg.timeoutSec);
  }
}

function renderProject() {
  const project = wb.project;
  const canvas = $("wb-canvas");
  // keep the svg, drop the cards
  for (const c of canvas.querySelectorAll(".node-card")) c.remove();

  const start = $("wb-start");
  const pause = $("wb-pause");
  const resume = $("wb-resume");
  const cancelBtn = $("wb-cancel");

  if (!project) {
    $("wb-title").textContent = "工作台";
    $("wb-sub").textContent = "在左侧新建或选择一个项目";
    start.disabled = pause.disabled = resume.disabled = cancelBtn.disabled = true;
    $("wb-edges").textContent = "";
    $("wb-events").textContent = "";
    $("wb-artifacts").textContent = "";
    $("wb-busy").classList.toggle("hidden", !wb.busy);
    renderEditBars();
    renderPalette();
    renderInspector();
    return;
  }

  // drop selections that point at nodes which no longer exist
  if (wb.selectedNodeId && !project.graph.nodes.some((n) => n.id === wb.selectedNodeId)) {
    wb.selectedNodeId = null;
    wb.insFor = null;
  }
  if (wb.linkFrom && !project.graph.nodes.some((n) => n.id === wb.linkFrom.node)) {
    wb.linkFrom = null;
  }

  const gs = wb.graphState;
  const st = project.status;
  $("wb-title").textContent = project.name;
  $("wb-sub").textContent =
    `${st} · ${project.dispatches}/${project.maxDispatches} 次派发` +
    (project.goal ? ` · 目标：${project.goal}` : "") +
    (gs && gs.completed ? " · 已完成" : "");

  const notStarted = !gs || !gs.started;
  // a cancelled run is terminal: `start` on it would be a no-op, so do not offer it
  start.disabled = wb.busy || !notStarted || st === "cancelled";
  pause.disabled = wb.busy || st !== "running";
  resume.disabled = wb.busy || st !== "paused";
  // 取消 stays clickable while a step is in flight (`wb.busy`): that is exactly when it is needed.
  // A blocking step (`project_start` on a `bot_pool` / webview turn) reports nothing until it
  // ends, so `st` is still the pre-step status ("idle" for a fresh run) for its whole duration.
  cancelBtn.disabled = !(wb.busy || st === "running" || st === "paused");
  $("wb-busy").classList.toggle("hidden", !wb.busy);

  // ---- cards first: edges anchor to the live port elements ----
  const pos = layoutPositions(project);
  for (const node of project.graph.nodes) {
    const run = gs && gs.runs ? gs.runs[node.id] : null;
    const ns = run ? run.state : "idle";
    const card = el(
      "div",
      `node-card state-${ns}` + (node.id === wb.selectedNodeId ? " selected" : "")
    );
    card.style.left = pos[node.id].x + "px";
    card.style.top = pos[node.id].y + "px";
    card.dataset.nodeId = node.id;

    const top = el("div", "node-top");
    top.appendChild(el("span", "node-kind", node.type));
    const topRight = el("div", "node-top-right");
    topRight.appendChild(el("span", "node-state", ns));
    const del = el("button", "node-x", "✕");
    del.title = "删除节点";
    del.addEventListener("click", (ev) => {
      ev.stopPropagation();
      if (wb.busy) return;
      if (window.confirm(`删除节点「${node.title || node.id}」？`)) deleteNode(node.id);
    });
    topRight.appendChild(del);
    top.appendChild(topRight);
    card.appendChild(top);

    card.appendChild(el("div", "node-title", node.title || node.id));

    const meta = el("div", "node-meta");
    const bits = [node.id];
    if (run && run.attempt) bits.push(`第 ${run.attempt}/${run.maxAttempts} 次`);
    if (node.type === "bot_chat" && node.config && node.config.botId) {
      const bot = wb.bots.find((b) => b.id === node.config.botId);
      bits.push(bot ? bot.name : node.config.botId);
    }
    if (node.type === "bot_pool" && node.config && Array.isArray(node.config.botIds)) {
      bits.push(`${node.config.botIds.length} 个 Bot`);
    }
    if (node.type === "group_chat" && node.config) {
      const ids = Array.isArray(node.config.botIds) ? node.config.botIds : [];
      bits.push(`${ids.length} 人群聊`);
      if (node.config.mode && node.config.mode !== "round_robin") bits.push(node.config.mode);
      if (node.config.reviewerBotId) {
        const rv = wb.bots.find((b) => b.id === node.config.reviewerBotId);
        bits.push(`审核 ${rv ? rv.name : node.config.reviewerBotId}`);
      }
    }
    if (node.type === "video_generate" && node.config) {
      const vb = wb.bots.find((b) => b.id === node.config.botId);
      if (vb) bits.push(vb.name);
      if (node.config.durationSec) bits.push(`${node.config.durationSec}s`);
      if (node.config.aspect) bits.push(node.config.aspect);
    }
    if (node.type === "video_compose" && node.config) {
      if (node.config.fit) bits.push(node.config.fit);
      if (node.config.height) bits.push(`${node.config.height}p`);
      if (node.config.fps) bits.push(`${node.config.fps}fps`);
    }
    meta.textContent = bits.join(" · ");
    card.appendChild(meta);

    const outText = nodeOutputText(run);
    if (ns === "failed" && run && run.error) {
      card.appendChild(el("div", "node-err", run.error));
    } else if (outText) {
      card.appendChild(el("div", "node-out", outText.slice(0, 220)));
    }

    // P8.36: video task progress bar, driven by the newest `node.video_task` event
    if (node.type === "video_generate") {
      const vp = videoProgressOf(node.id);
      if (vp) {
        const wrap = el("div", "node-progress");
        const bar = el("div", "node-progress-bar");
        bar.style.width = (vp.percent === null ? 0 : Math.max(0, Math.min(100, vp.percent))) + "%";
        wrap.appendChild(bar);
        wrap.appendChild(
          el("span", "node-progress-text", vp.percent === null ? vp.status : `${vp.status} ${vp.percent}%`)
        );
        card.appendChild(wrap);
      }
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

    // ---- ports (click an out port, then an in port, to connect) ----
    const ps = portsOf(node.type);
    if (ps.inputs.length || ps.outputs.length) {
      const ports = el("div", "node-ports");
      const inWrap = el("div", "ports-in");
      for (const p of ps.inputs) {
        const b = el("button", "port in" + (wb.linkFrom ? " target" : ""), p.name);
        b.dataset.nodeId = node.id;
        b.dataset.port = p.name;
        b.dataset.dir = "in";
        b.dataset.ty = p.ty;
        b.title = `输入 ${p.name} (${p.ty})`;
        b.addEventListener("click", (ev) => {
          ev.stopPropagation();
          onPortClick(node.id, p.name, "in", p.ty);
        });
        inWrap.appendChild(b);
      }
      const outWrap = el("div", "ports-out");
      for (const p of ps.outputs) {
        const active = wb.linkFrom && wb.linkFrom.node === node.id && wb.linkFrom.port === p.name;
        const b = el("button", "port out" + (active ? " active" : ""), p.name);
        b.dataset.nodeId = node.id;
        b.dataset.port = p.name;
        b.dataset.dir = "out";
        b.dataset.ty = p.ty;
        b.title = `输出 ${p.name} (${p.ty})`;
        b.addEventListener("click", (ev) => {
          ev.stopPropagation();
          onPortClick(node.id, p.name, "out", p.ty);
        });
        outWrap.appendChild(b);
      }
      ports.appendChild(inWrap);
      ports.appendChild(outWrap);
      card.appendChild(ports);
    }

    makeDraggable(card, project.id, node.id, pos[node.id]);
    card.addEventListener("click", (ev) => {
      if (ev.target.closest("button")) return;
      selectNode(node.id);
    });
    canvas.appendChild(card);
  }
  drawEdges(project);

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

  renderEditBars();
  renderPalette();
  renderInspector();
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
    if (wb.project) drawEdges(wb.project);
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

function formatTime(ts) {
  if (!ts) return "--:--:--";
  const d = new Date(ts);
  const p = (n) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

/* P8.36: which artifacts preview as video (`<video controls>`), keyed by extension */
const MEDIA_MIME = {
  mp4: "video/mp4",
  m4v: "video/mp4",
  webm: "video/webm",
  mov: "video/quicktime",
};

function artifactMediaMime(name) {
  const m = /\.([a-z0-9]+)$/i.exec(name || "");
  return m ? MEDIA_MIME[m[1].toLowerCase()] || "" : "";
}

async function openArtifact(name) {
  const mime = artifactMediaMime(name);
  if (mime) {
    openVideoArtifact(name, mime);
    return;
  }
  try {
    const text = await invoke("project_artifact_text", {
      projectId: wb.projectId,
      name,
    });
    $("wb-preview-name").textContent = name;
    $("wb-preview-stage").classList.add("hidden");
    $("wb-preview-text").classList.remove("hidden");
    $("wb-preview-text").textContent = text;
    $("wb-preview").classList.remove("hidden");
  } catch (e) {
    alert(String(e));
  }
}

/* P8.36: video preview. Up to 8 MB the mp4 bytes come from `project_artifact_media` (base64) and
   are shown through a Blob URL; above that the command returns an `assetPath` and the page loads
   it through the Tauri asset protocol (`convertFileSrc`, P8.39). Either way the stage takes the
   clip's own aspect ratio and the element is `object-fit: contain`, so the frame is never
   stretched. */
async function openVideoArtifact(name, fallbackMime) {
  try {
    const media = await invoke("project_artifact_media", {
      projectId: wb.projectId,
      name,
    });
    let src;
    if (media && media.assetPath) {
      // P8.39: > 8 MB — the asset protocol streams the file (range requests included), so the
      // bytes never pass through base64 / IPC. No Blob URL to revoke afterwards.
      if (wb.previewUrl) {
        URL.revokeObjectURL(wb.previewUrl);
        wb.previewUrl = null;
      }
      src = convertFileSrc(media.assetPath);
    } else {
      const b64 = (media && media.base64) || "";
      const bin = atob(b64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      const blob = new Blob([bytes], { type: (media && media.mime) || fallbackMime });
      if (wb.previewUrl) URL.revokeObjectURL(wb.previewUrl);
      wb.previewUrl = URL.createObjectURL(blob);
      src = wb.previewUrl;
    }
    const stage = $("wb-preview-stage");
    const v = $("wb-preview-video");
    stage.style.aspectRatio = "";
    stage.classList.remove("hidden");
    $("wb-preview-text").classList.add("hidden");
    $("wb-preview-text").textContent = "";
    $("wb-preview-name").textContent = name;
    v.src = src;
    v.onloadedmetadata = () => {
      if (v.videoWidth && v.videoHeight) {
        stage.style.aspectRatio = v.videoWidth + " / " + v.videoHeight;
      }
    };
    $("wb-preview").classList.remove("hidden");
  } catch (e) {
    alert(String(e));
  }
}

function closePreview() {
  $("wb-preview").classList.add("hidden");
  const v = $("wb-preview-video");
  if (v) {
    try {
      v.pause();
    } catch (_) {
      /* no media loaded */
    }
    v.removeAttribute("src");
    if (typeof v.load === "function") v.load();
  }
  $("wb-preview-stage").classList.add("hidden");
  $("wb-preview-stage").style.aspectRatio = "";
  $("wb-preview-text").classList.remove("hidden");
  if (wb.previewUrl) {
    URL.revokeObjectURL(wb.previewUrl);
    wb.previewUrl = null;
  }
}

/* P8.46: in-panel round-table (group_chat) tutorial. The overlay lives inside `#workbench`, so
   it covers the whole workbench (header + canvas + right inspector/events/artifacts) while the
   app sidebar stays usable — the step 0/1 buttons open the real Bot / project forms in place
   instead of making the user close the tutorial. */
function setGuide(open) {
  wb.guideOpen = !!open;
  $("wb-guide").classList.toggle("hidden", !wb.guideOpen);
  if (wb.guideOpen) {
    $("wb-guide-body").scrollTop = 0;
    $("wb-guide-close").focus();
  }
}

function guideSteps() {
  return Array.from(document.querySelectorAll("#wb-guide details.guide-step"));
}

function syncGuideToggleAll() {
  const anyClosed = guideSteps().some((d) => !d.open);
  $("wb-guide-toggle").textContent = anyClosed ? "展开全部" : "收起全部";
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

/* ---- workbench sidebar: collapsible sections (bots / 项目) -------------- */

const SEC_KEY = "musedesk.wb.sections.collapsed";

function loadCollapsedSections() {
  try {
    return JSON.parse(localStorage.getItem(SEC_KEY) || "{}") || {};
  } catch (_) {
    return {};
  }
}

let collapsedSections = loadCollapsedSections();

function applySectionCollapse() {
  for (const head of document.querySelectorAll(".sec-head[data-sec]")) {
    const key = head.dataset.sec;
    const body = $(key + "-sec-body");
    if (!body) continue;
    const collapsed = !!collapsedSections[key];
    head.classList.toggle("collapsed", collapsed);
    head.setAttribute("aria-expanded", collapsed ? "false" : "true");
    body.classList.toggle("collapsed", collapsed);
  }
}

function toggleSection(key) {
  collapsedSections[key] = !collapsedSections[key];
  try {
    localStorage.setItem(SEC_KEY, JSON.stringify(collapsedSections));
  } catch (_) {
    /* ignore quota errors */
  }
  applySectionCollapse();
}

for (const head of document.querySelectorAll(".sec-head[data-sec]")) {
  head.addEventListener("click", (ev) => {
    if (ev.target.closest("button")) {
      // "+" keeps its own meaning (open the form); a collapsed section expands first
      if (collapsedSections[head.dataset.sec]) toggleSection(head.dataset.sec);
      return;
    }
    toggleSection(head.dataset.sec);
  });
  head.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter" && ev.key !== " ") return;
    ev.preventDefault();
    toggleSection(head.dataset.sec);
  });
}
applySectionCollapse();

let editingAccountId = null;

function setCustomUaVisibility() {
  $("f-custom-ua").classList.toggle("hidden", $("f-ua").value !== "custom");
}

function fillAccountForm(acc) {
  editingAccountId = acc ? acc.id : null;
  $("account-form-title").textContent = acc ? `编辑「${acc.name}」` : "新建账号";
  $("btn-account-submit").textContent = acc ? "保存" : "创建";
  $("f-name").value = acc ? acc.name : "";
  $("f-url").value = acc ? acc.url : "";
  $("f-color").value = acc && ACCENT_HEX[acc.color] ? acc.color : "sage";
  $("f-zoom").value = String(acc && acc.zoomFactor ? acc.zoomFactor : 1);
  $("f-note").value = acc ? acc.note || "" : "";
  $("f-group").value = acc && acc.group ? acc.group : "";
  $("f-proxy").value = acc ? acc.proxyUrl || "" : "";
  $("f-ua").value = acc && acc.userAgentMode ? acc.userAgentMode : "auto";
  $("f-custom-ua").value = acc ? acc.customUserAgent || "" : "";
  $("f-pinned").checked = !!(acc && acc.pinned);
  $("f-muted").checked = !!(acc && acc.muted);
  setCustomUaVisibility();
  $("form-error").textContent = "";
}

function openAccountForm(acc) {
  fillAccountForm(acc || null);
  $("account-form").classList.remove("hidden");
  $("f-name").focus();
}

$("btn-add").addEventListener("click", () => openAccountForm(null));

$("btn-cancel-add").addEventListener("click", () => {
  $("account-form").classList.add("hidden");
  editingAccountId = null;
});

$("f-ua").addEventListener("change", setCustomUaVisibility);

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
  const fields = {
    name: $("f-name").value.trim(),
    url: $("f-url").value.trim(),
    color: $("f-color").value,
    note: $("f-note").value.trim(),
    group: $("f-group").value.trim(),
    proxyUrl: $("f-proxy").value.trim(),
    userAgentMode: $("f-ua").value,
    customUserAgent: $("f-custom-ua").value.trim(),
    zoomFactor: Number($("f-zoom").value) || 1,
    pinned: $("f-pinned").checked,
    muted: $("f-muted").checked,
  };
  try {
    if (editingAccountId) {
      state = await invoke("update_account", { id: editingAccountId, patch: fields });
    } else {
      state = await invoke("create_account", { draft: fields });
    }
    editingAccountId = null;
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

/* P8.46: `forceOpen` lets the guide's step buttons open the form without toggling it shut;
   opening also expands a collapsed sidebar section, otherwise the form stays display:none. */
function toggleBotForm(forceOpen) {
  const form = $("bot-form");
  const open = forceOpen === undefined ? form.classList.contains("hidden") : !!forceOpen;
  form.classList.toggle("hidden", !open);
  $("bot-error").textContent = "";
  if (open) {
    if (collapsedSections.bots) toggleSection("bots");
    fillAccountSelect();
    $("b-name").focus();
  }
}

$("btn-add-bot").addEventListener("click", () => {
  toggleBotForm();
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
  toggleProjectForm();
});

function toggleProjectForm(forceOpen) {
  const form = $("project-form");
  const open = forceOpen === undefined ? form.classList.contains("hidden") : !!forceOpen;
  form.classList.toggle("hidden", !open);
  $("project-error").textContent = "";
  if (open) {
    if (collapsedSections.projects) toggleSection("projects");
    fillBotSelect();
    $("p-name").focus();
  }
}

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

// 取消 bypasses runStep: runStep returns early while `wb.busy`, and a long `bot_pool` step keeps
// the UI busy for minutes. The command only drops the cancel flag for an in-flight step; the
// pending runStep lands the cancelled report when the executor stops.
$("wb-cancel").addEventListener("click", async () => {
  if (!wb.projectId) return;
  try {
    const report = await invoke("project_cancel", { projectId: wb.projectId });
    if (!wb.busy && report && report.project) {
      wb.project = report.project;
      wb.graphState = report.state;
      wb.projects = wb.projects.map((p) => (p.id === report.project.id ? report.project : p));
      await loadProjectData();
      renderProjects();
      renderProject();
    }
  } catch (e) {
    console.error(e);
    alert(String(e));
  }
});

$("wb-preview-close").addEventListener("click", () => {
  closePreview();
});

/* ---- P8.46: in-panel round-table tutorial ------------------------------- */

$("wb-guide-btn").addEventListener("click", () => {
  setGuide(!wb.guideOpen);
});

$("wb-guide-close").addEventListener("click", () => {
  setGuide(false);
});

$("wb-guide-toggle").addEventListener("click", () => {
  const steps = guideSteps();
  const openAll = steps.some((d) => !d.open);
  for (const d of steps) d.open = openAll;
  syncGuideToggleAll();
});

/* `toggle` on <details> does not bubble; a capture listener on the body still sees it */
$("wb-guide-body").addEventListener("toggle", syncGuideToggleAll, true);

$("guide-fill-bot").addEventListener("click", () => {
  toggleBotForm(true);
  $("b-role").value = "reviewer";
  $("b-name").value = "圆桌主编";
  $("b-card").value = $("guide-reviewer-card").textContent.trim();
});

$("guide-fill-project").addEventListener("click", () => {
  toggleProjectForm(true);
});

/* ---- P5: canvas editing controls --------------------------------------- */

$("wb-add-node").addEventListener("click", () => {
  if (!wb.project) return;
  wb.paletteOpen = !wb.paletteOpen;
  renderPalette();
});

$("wb-relayout").addEventListener("click", () => {
  if (!wb.projectId) return;
  try {
    localStorage.removeItem("musedesk.layout." + wb.projectId);
  } catch (_) {
    /* ignore */
  }
  renderProject();
});

$("ins-bot").addEventListener("change", () => {
  const cfg = readConfigArea();
  cfg.botId = $("ins-bot").value;
  writeConfigArea(cfg);
});

/* ---- P7.1: typed inspector fields → config JSON ---- */

$("ins-path").addEventListener("input", () => setCfgField("path", $("ins-path").value.trim()));
$("ins-judge").addEventListener("change", () => setCfgField("judgeBotId", $("ins-judge").value));
$("ins-template").addEventListener("input", () => setCfgField("template", $("ins-template").value));
$("ins-max-items").addEventListener("input", () => {
  const raw = $("ins-max-items").value.trim();
  if (raw === "") return setCfgField("maxItems", "");
  const n = parseInt(raw, 10);
  setCfgField("maxItems", Number.isFinite(n) ? Math.max(1, n) : "");
});
$("ins-sub-project").addEventListener("change", () => setCfgField("projectId", $("ins-sub-project").value));
$("ins-cron").addEventListener("input", () => setCfgField("cron", $("ins-cron").value.trim()));

/* ---- P8.35: group_chat typed fields → config JSON ---- */

$("ins-group-mode").addEventListener("change", () => setCfgField("mode", $("ins-group-mode").value));
$("ins-group-lead").addEventListener("change", () => setCfgField("leadBotId", $("ins-group-lead").value));
$("ins-group-decider").addEventListener("change", () => setCfgField("deciderBotId", $("ins-group-decider").value));
$("ins-group-reviewer").addEventListener("change", () => setCfgField("reviewerBotId", $("ins-group-reviewer").value));
$("ins-group-rework-from").addEventListener("change", () => setCfgField("reworkFrom", $("ins-group-rework-from").value));
$("ins-group-max-reworks").addEventListener("input", () => {
  const raw = $("ins-group-max-reworks").value.trim();
  if (raw === "") return setCfgField("maxReworks", "");
  const n = parseInt(raw, 10);
  setCfgField("maxReworks", Number.isFinite(n) ? Math.max(0, Math.min(4, n)) : "");
});
$("ins-group-max-turns").addEventListener("input", () => {
  const raw = $("ins-group-max-turns").value.trim();
  if (raw === "") return setCfgField("maxTurns", "");
  const n = parseInt(raw, 10);
  setCfgField("maxTurns", Number.isFinite(n) ? Math.max(1, Math.min(24, n)) : "");
});

/* ---- P8.36: video_generate / video_compose typed fields → config JSON ---- */

$("ins-video-bot").addEventListener("change", () => setCfgField("botId", $("ins-video-bot").value));
$("ins-video-duration").addEventListener("change", () => {
  const n = parseInt($("ins-video-duration").value, 10);
  setCfgField("durationSec", Number.isFinite(n) ? n : "");
});
$("ins-video-aspect").addEventListener("change", () => setCfgField("aspect", $("ins-video-aspect").value));
$("ins-video-prompt").addEventListener("input", () => setCfgField("prompt", $("ins-video-prompt").value));
$("ins-video-timeout").addEventListener("input", () => clampCfgNum("ins-video-timeout", "timeoutSec", 1, 1800));
$("ins-video-poll").addEventListener("input", () => clampCfgNum("ins-video-poll", "pollMs", 1, 60000));
$("ins-video-busy").addEventListener("input", () => clampCfgNum("ins-video-busy", "busyRetries", 0, 5));
$("ins-compose-aspect").addEventListener("change", () => setCfgField("aspect", $("ins-compose-aspect").value));
$("ins-compose-height").addEventListener("input", () => clampCfgNum("ins-compose-height", "height", 16, 4320));
$("ins-compose-fps").addEventListener("input", () => clampCfgNum("ins-compose-fps", "fps", 1, 120));
$("ins-compose-fit").addEventListener("change", () => setCfgField("fit", $("ins-compose-fit").value));
$("ins-compose-ffmpeg").addEventListener("input", () =>
  setCfgField("ffmpegPath", $("ins-compose-ffmpeg").value.trim())
);
$("ins-compose-timeout").addEventListener("input", () => clampCfgNum("ins-compose-timeout", "timeoutSec", 1, 3600));

/* P8.36: port drag-to-connect — delegated from the canvas so it survives re-renders */
$("wb-canvas").addEventListener("pointerdown", (ev) => {
  const portEl = ev.target && ev.target.closest ? ev.target.closest(".port") : null;
  if (!portEl) return;
  onPortPointerDown(ev, portEl);
});

$("ins-save").addEventListener("click", async () => {
  const nodeId = wb.selectedNodeId;
  if (!nodeId || !wb.project || wb.busy) return;
  let cfg;
  try {
    const raw = $("ins-config").value.trim();
    cfg = raw ? JSON.parse(raw) : {};
  } catch (e) {
    $("ins-error").textContent = "config 不是合法 JSON：" + e.message;
    return;
  }
  if (!cfg || typeof cfg !== "object" || Array.isArray(cfg)) {
    $("ins-error").textContent = "config 必须是 JSON 对象";
    return;
  }
  $("ins-error").textContent = "";
  const title = $("ins-title").value.trim();
  const ok = await editGraph((g) => {
    const n = g.nodes.find((x) => x.id === nodeId);
    if (!n) return false;
    n.title = title;
    n.config = cfg;
    return true;
  });
  if (ok) {
    wb.insFor = null;
    renderProject();
  }
});

$("ins-delete").addEventListener("click", () => {
  const nodeId = wb.selectedNodeId;
  if (!nodeId || wb.busy) return;
  const node = wb.project && wb.project.graph.nodes.find((n) => n.id === nodeId);
  if (!window.confirm(`删除节点「${(node && node.title) || nodeId}」？`)) return;
  deleteNode(nodeId);
});

window.addEventListener("keydown", (ev) => {
  if (ev.key === "Escape") {
    if (wb.drag) {
      onDragCancel();
      return;
    }
    if (wb.guideOpen) {
      setGuide(false);
      return;
    }
    if (wb.linkFrom) {
      wb.linkFrom = null;
      renderProject();
    }
  }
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
