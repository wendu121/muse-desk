/* MuseDesk Rust shell (P1) — vanilla JS over window.__TAURI__ (withGlobalTauri). */
const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);

let state = {
  accounts: [],
  activeAccountId: null,
  hibernated: [],
  maxActiveAccounts: 3,
};

function isHibernated(id) {
  return state.hibernated.includes(id);
}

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
      } catch (e) {
        console.error(e);
      }
    });
    actions.appendChild(del);
    li.appendChild(actions);

    li.addEventListener("click", () => activate(acc.id));
    list.appendChild(li);
  }

  $("stage-placeholder").style.display = state.activeAccountId ? "none" : "flex";
  $("sidebar-foot").textContent =
    `活跃上限 ${state.maxActiveAccounts} · 已休眠 ${state.hibernated.length} / ${state.accounts.length}`;
}

async function activate(id) {
  try {
    state = await invoke("activate_account", { id });
    render();
  } catch (e) {
    console.error(e);
    alert(String(e));
  }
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
  } catch (e) {
    $("form-error").textContent = String(e);
  }
});

/* ---- boot -------------------------------------------------------------- */

async function boot() {
  state = await invoke("get_state");
  render();

  await listen("state-changed", (ev) => {
    state = ev.payload;
    render();
  });
  await listen("stage-relayout", () => reportStage());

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
