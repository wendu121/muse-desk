// Headless DOM smoke test for the rendered-code-block fence rebuild in
// `extract_last_reply_script` (electron/theater.ts → rust/crates/musedesk-runtime/src/theater_scripts.rs).
//
// muse.ai renders a ```lang fence to a `.hatch-md-code` wrapper (header label + <pre> with
// display:block .chl-line spans); innerText drops the fence and doubles the line breaks, so the
// generated script must rebuild ```` ```lang\n...\n``` ```` from the <pre> textContent.
// Runs the generated template from theater_scripts.rs in headless Chrome/Edge against a fixture
// that mirrors the live DOM (captured 2026-12-19, thread 7460a251, muse-A).
// Usage: node rust/scripts/extract_fences_smoke.mjs
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const rsPath = join(here, "..", "crates", "musedesk-runtime", "src", "theater_scripts.rs");
const rs = readFileSync(rsPath, "utf8");
const m = /pub const EXTRACT_LAST_REPLY_TEMPLATE: &str = r##"([\s\S]*?)"##;/.exec(rs);
if (!m) {
  console.error("EXTRACT_LAST_REPLY_TEMPLATE not found in " + rsPath);
  process.exit(1);
}
const extractSrc = m[1].replace("__MAX_LEN__", "32000");
if (extractSrc.includes("__MAX_LEN__")) {
  console.error("placeholder not substituted");
  process.exit(1);
}

// The P8.15 bubble-identity guard lives in the desktop crate (bot_cmds.rs): the pre-send
// snapshot template + the guard probe. Loaded here so the two templates are executed against
// the same DOM fixtures as the extractor.
const botCmdsPath = join(here, "..", "apps", "desktop", "src", "bot_cmds.rs");
const botCmds = readFileSync(botCmdsPath, "utf8");
const grab = (name) => {
  const re = new RegExp("const " + name + ": &str = r##\"([\\s\\S]*?)\"##;");
  const hit = re.exec(botCmds);
  if (!hit) {
    console.error(name + " not found in " + botCmdsPath);
    process.exit(1);
  }
  return hit[1];
};
const guardSrc = grab("BUBBLE_GUARD_TEMPLATE");
const baseSrc = grab("ASSISTANT_BUBBLES_TEMPLATE");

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

const chlLine = (tokens) =>
  '<span class="chl-line" style="display: block;">' +
  tokens.map(([cls, t]) => `<span class="chl-l1 ${cls}">${t}</span>`).join("") +
  "\n</span>";
const preHtml =
  chlLine([["chl-d1", "---"], ["chl-d1", " a/a.txt"]]) +
  chlLine([["chl-d1", "+++"], ["chl-d1", " b/a.txt"]]) +
  chlLine([["chl-d1", "@@"], ["chl-d1", " -1 +1"], ["chl-d1", " @@"]]) +
  chlLine([["chl-d2", "-"], ["chl-d12", "old"]]) +
  chlLine([["chl-d2", "+"], ["chl-d4", "new"]]);
const pres = `<pre class="chl"><code><div class="chl-group" style="contain: layout style; width: fit-content; min-width: 100%">${preHtml}</div></code></pre>`;
const RENDERED = `<div class="hatch-chat-groupable-bubble rounded-22 bg-[var(--hatch-agent-bubble-bg)] w-full min-h-[44px] px-[15px] py-[11px]"><div class="flex flex-col gap-2"><div class="prose !text-[15px]"><div class="ur-sm mb-6 flex flex-col gap-5"><h2 dir="auto" class="mt-6 mb-2 font-semibold text-2xl">ARTIFACT</h2><ul dir="ltr"><li class="py-1">status: DONE</li><li class="py-1">files: -</li></ul><div class="hatch-md-code" data-hatch-code-block="true"><div class="hatch-md-code-header"><span>diff</span><div data-copy-exclude="true" class="hatch-md-code-actions"><span class="contents"><button aria-label="复制代码"></button></span></div></div>${pres}</div></div></div></div></div>`;

const TEST_SRC = `(async () => {
  const EXTRACT = ${JSON.stringify(extractSrc)};
  const GUARD = ${JSON.stringify(guardSrc)};
  const BASE = ${JSON.stringify(baseSrc)};
  const stage = document.getElementById("stage");
  const run = (html) => {
    stage.innerHTML = html;
    return eval(EXTRACT);
  };
  const out = [];
  const check = (name, pass, extra) => out.push({ name, pass, extra });

  // 0) the script produced by the generator must parse as JavaScript
  let parseErr = "";
  try {
    new Function(EXTRACT);
  } catch (e) {
    parseErr = String(e);
  }
  check("extract_script_parses", parseErr === "", parseErr);

  // 1) live-rendered diff block: fence rebuilt from <pre> textContent, header label dropped
  stage.innerHTML = ${JSON.stringify(RENDERED)};
  const rawText = stage.querySelector('[class*="hatch-agent-bubble-bg"]').innerText;
  const diffNl = rawText.includes("--- a/a.txt\\n\\n+++ b/a.txt");
  const got = run(${JSON.stringify(RENDERED)});
  const wantDiff =
    "ARTIFACT\\nstatus: DONE\\nfiles: -\\n" +
    "\`\`\`diff\\n--- a/a.txt\\n+++ b/a.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n\`\`\`";
  check("rendered_fixture_innerText_has_blank_lines", diffNl, JSON.stringify(rawText.slice(0, 120)));
  check("rendered_diff_fence_restored", got === wantDiff, JSON.stringify(got));

  // 2) mock-style plain bubble (raw text with literal fences) is untouched
  const PLAIN =
    '<div class="hatch-agent-bubble-bg" style="white-space: pre-wrap; width: 300px">' +
    "PONG-P89\\n\\nARTIFACT\\nstatus: DONE\\nfiles: -" +
    "</div>";
  check("plain_bubble_untouched", run(PLAIN) === "PONG-P89\\n\\nARTIFACT\\nstatus: DONE\\nfiles: -", JSON.stringify(run(PLAIN)));

  // 3) no header language -> inferred diff when the block looks like a unified diff
  const noLang = ${JSON.stringify(RENDERED)}.replace("<span>diff</span>", "<span></span>");
  const got3 = run(noLang);
  check(
    "headerless_diff_inferred",
    typeof got3 === "string" && got3.includes("\`\`\`diff\\n--- a/a.txt\\n+++ b/a.txt\\n@@ -1 +1 @@\\n-old\\n+new\\n\`\`\`"),
    JSON.stringify(got3)
  );

  // 4) another language label is kept and its label line dropped
  const pyPre =
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span class="chl-l1">print(1)</span>\\n</span><span class="chl-line" style="display: block;"><span class="chl-l1">print(2)</span>\\n</span></div></code></pre>';
  const PY =
    '<div class="hatch-chat-groupable-bubble bg-[var(--hatch-agent-bubble-bg)]" style="width: 320px">' +
    '<div class="hatch-md-code" data-hatch-code-block="true"><div class="hatch-md-code-header"><span>python</span><button aria-label="复制代码"></button></div>' +
    pyPre +
    "</div></div>";
  const got4 = run(PY);
  check(
    "python_fence_keeps_language",
    got4 === "\`\`\`python\\nprint(1)\\nprint(2)\\n\`\`\`",
    JSON.stringify(got4)
  );

  // 5) code class language-* fallback (no header)
  const CS =
    '<div class="hatch-chat-groupable-bubble bg-[var(--hatch-agent-bubble-bg)]" style="width: 320px">' +
    '<pre><code class="language-diff"><div class="chl-group"><span class="chl-line" style="display: block;"><span>--- a/x</span>\\n</span><span class="chl-line" style="display: block;"><span>+++ b/x</span>\\n</span></div></code></pre>' +
    "</div>";
  const got5 = run(CS);
  check(
    "code_class_language_fallback",
    typeof got5 === "string" && got5.includes("\`\`\`diff\\n--- a/x\\n+++ b/x\\n\`\`\`"),
    JSON.stringify(got5)
  );

  // 6) prose containing the same text as the pre must not be rewritten (block-boundary match)
  const preOne =
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span class="chl-l1">print(1)</span>\\n</span></div></code></pre>';
  const SAME =
    '<div class="hatch-chat-groupable-bubble bg-[var(--hatch-agent-bubble-bg)]" style="width: 320px">' +
    '<div>call print(1) first</div>' +
    '<div class="hatch-md-code" data-hatch-code-block="true"><div class="hatch-md-code-header"><span>python</span></div>' +
    preOne +
    "</div></div>";
  const got6 = run(SAME);
  check(
    "same_text_in_prose_does_not_hijack",
    got6 === "call print(1) first\\n\`\`\`python\\nprint(1)\\n\`\`\`",
    JSON.stringify(got6)
  );

  // 7) two identical single-line <pre> blocks: cursor advances past each inserted fence
  const TWO =
    '<div class="hatch-agent-bubble-bg" style="width: 320px">A' +
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span>print(1)</span>\\n</span></div></code></pre>' +
    "B" +
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span>print(1)</span>\\n</span></div></code></pre>' +
    "C</div>";
  const got7 = run(TWO);
  check(
    "two_identical_pres_are_fenced_once_each",
    typeof got7 === "string" &&
      got7.split("\`\`\`\\nprint(1)\\n\`\`\`").length === 3 &&
      got7.split("\`\`\`").length === 5 &&
      !got7.includes("\`\`\`\`"),
    JSON.stringify(got7)
  );

  // 8) header with an extra visible span keeps the language token clean (diff, not diffcopy)
  const EXTRA =
    '<div class="hatch-agent-bubble-bg" style="width: 320px">' +
    '<div class="hatch-md-code" data-hatch-code-block="true"><div class="hatch-md-code-header"><span>diff</span><span>Copy</span></div>' +
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span>--- a/a.txt</span>\\n</span><span class="chl-line" style="display: block;"><span>+++ b/a.txt</span>\\n</span></div></code></pre>' +
    "</div></div>";
  const got8 = run(EXTRA);
  check(
    "header_extra_span_keeps_language_clean",
    typeof got8 === "string" &&
      got8.includes("\`\`\`diff\\n--- a/a.txt\\n+++ b/a.txt\\n\`\`\`") &&
      !got8.includes("diffcopy"),
    JSON.stringify(got8)
  );

  // 9) indented first code line: no trim() eating leading spaces, header label still dropped
  const INDENT =
    '<div class="hatch-agent-bubble-bg" style="width: 320px">' +
    '<div class="hatch-md-code" data-hatch-code-block="true"><div class="hatch-md-code-header"><span>python</span></div>' +
    '<pre class="chl"><code><div class="chl-group"><span class="chl-line" style="display: block;"><span class="chl-l1">  print(1)</span>\\n</span><span class="chl-line" style="display: block;"><span class="chl-l1">print(2)</span>\\n</span></div></code></pre>' +
    "</div></div>";
  const got9 = run(INDENT);
  check(
    "indented_first_line_keeps_spaces",
    got9 === "\`\`\`python\\n  print(1)\\nprint(2)\\n\`\`\`",
    JSON.stringify(got9)
  );

  // 10) streaming reply: a half-written code block is left unfenced
  const STREAMING = ${JSON.stringify(RENDERED)}.replace(
    '<div class="prose !text-[15px]">',
    '<div class="prose !text-[15px]" data-hatch-markdown-streaming="true">'
  );
  const got10 = run(STREAMING);
  check(
    "streaming_reply_is_left_unfenced",
    typeof got10 === "string" && !got10.includes("\`\`\`") && got10.includes("--- a/a.txt"),
    JSON.stringify(got10)
  );

  // 11) side-chat panel header chip (name + presence word) is not an assistant reply
  //     (live 2026-12-19: rect 296,12,112,98 in the 560-wide panel, text wendy + 空闲中)
  const CHIP =
    '<div class="pointer-events-none absolute" style="position:fixed;left:40px;top:100px;width:140px;height:120px">' +
    '<div style="width:112px;height:98px"><div>wendy</div><div>空闲中</div></div></div>' +
    '<textarea style="position:fixed;left:40px;top:820px;width:300px;height:30px"></textarea>';
  const got11 = run(CHIP);
  check("header_chip_is_not_a_reply", got11 === null, JSON.stringify(got11));

  // 12) a plain-text block in the same column still passes Tier 2
  const PLAIN_COL =
    '<div style="position:fixed;left:40px;top:100px;width:280px;height:80px">PONG-B89<div>second line</div></div>' +
    '<textarea style="position:fixed;left:40px;top:820px;width:300px;height:30px"></textarea>';
  const got12 = run(PLAIN_COL);
  check(
    "plain_column_reply_still_selected",
    typeof got12 === "string" && got12.includes("PONG-B89") && got12.includes("second line"),
    JSON.stringify(got12)
  );

  // 13) a bare presence word outside the pointer-events-none overlay is still a reply
  const STATUS_REPLY =
    '<div style="position:fixed;left:40px;top:100px;width:280px;height:40px">空闲中</div>' +
    '<textarea style="position:fixed;left:40px;top:820px;width:300px;height:30px"></textarea>';
  const got13 = run(STATUS_REPLY);
  check("bare_status_word_outside_overlay_is_kept", got13 === "空闲中", JSON.stringify(got13));

  // 14) a short single-line reply outside the overlay is still a reply
  const SHORT_REPLY =
    '<div style="position:fixed;left:40px;top:100px;width:280px;height:40px">PONG</div>' +
    '<textarea style="position:fixed;left:40px;top:820px;width:300px;height:30px"></textarea>';
  const got14 = run(SHORT_REPLY);
  check("short_reply_outside_overlay_is_kept", got14 === "PONG", JSON.stringify(got14));

  // 17-22) P8.15/P8.16 bubble-identity guard: the extractor tags the element it read with
  // data-muse-pick, the pre-send snapshot stamps every bubble with data-muse-seen=<token> and
  // records its content hash in data-muse-h, and the guard probe reports fresh only when the
  // picked element is unstamped or the stamped owner was rewritten in place.
  const mkGuard = (seq) => GUARD.replace("__MAX_LEN__", "32000").replace("__TOKEN__", '"tok1"').replace("__SEQ__", String(seq));
  const mkBase = () => BASE.replace("__MAX_LEN__", "32000").replace("__TOKEN__", '"tok1"');
  const BUB = (id, txt, extra) =>
    '<div class="hatch-agent-bubble-bg" id="' + id + '" style="margin:10px;padding:8px;width:300px;background:#eee;' + (extra || "") + '">' + txt + '</div>';

  // 17) old bubble stamped before the send, new bubble appended after -> fresh
  stage.innerHTML = BUB("old", "OLD-REPLY");
  eval(mkBase());
  stage.insertAdjacentHTML("beforeend", BUB("new", "NEW-REPLY"));
  const got17 = run(stage.innerHTML);
  const seq17 = window.__musePick;
  const g17 = eval(mkGuard(seq17));
  check("guard_fresh_for_new_bubble", got17 === "NEW-REPLY" && g17.fresh === true && g17.picked === true && !!g17.id, JSON.stringify({ got17, g17 }));

  // 18) only the stamped bubble is readable -> stale
  stage.innerHTML = BUB("old", "OLD-REPLY");
  eval(mkBase());
  const got18 = run(stage.innerHTML);
  const g18 = eval(mkGuard(window.__musePick));
  check("guard_stale_for_stamped_bubble", got18 === "OLD-REPLY" && g18.fresh === false && g18.picked === true, JSON.stringify({ got18, g18 }));

  // 19) the guard looks up the seq it was given, not a later pick
  stage.innerHTML = BUB("old", "OLD-REPLY");
  eval(mkBase());
  stage.insertAdjacentHTML("beforeend", BUB("new", "NEW-REPLY"));
  run(stage.innerHTML);
  const staleSeq = window.__musePick - 1;
  const g19 = eval(mkGuard(staleSeq));
  check("guard_stale_for_a_stale_seq", g19.fresh === false && g19.picked === false, JSON.stringify(g19));

  // 20) a hidden stamped bubble inside a picked wrapper (Tier 2 shape) does not make it stale
  stage.innerHTML = '<div id="wrap" style="margin:10px;padding:8px;width:300px">visible text' +
    '<div class="hatch-agent-bubble-bg" data-muse-seen="tok1" style="display:none">HIDDEN-OLD</div></div>';
  const wrap = document.getElementById("wrap");
  wrap.setAttribute("data-muse-pick", "4242");
  const g20 = eval(mkGuard(4242));
  check("guard_ignores_hidden_stamped_descendant", g20.fresh === true && g20.picked === true, JSON.stringify(g20));

  // 21) the answer is written into the bubble that was stamped before the send: the stamped
  //     owner's content hash no longer matches, so the guard reports fresh (escape hatch for an
  //     in-place update; a text comparison against the extractor output would have failed here
  //     because withFences re-inserts the \`\`\`diff fence that innerText drops)
  stage.innerHTML = BUB("old", "OLD-REPLY");
  eval(mkBase());
  document.getElementById("old").textContent = "NEW-ANSWER";
  const got21 = run(stage.innerHTML);
  const g21 = eval(mkGuard(window.__musePick));
  check(
    "guard_fresh_when_the_stamped_bubble_is_rewritten_in_place",
    got21 === "NEW-ANSWER" && g21.fresh === true && g21.picked === true,
    JSON.stringify({ got21, g21 })
  );

  // 22) a stamp without a content hash (older stamp / attribute lost) stays stale
  stage.innerHTML = BUB("old", "OLD-REPLY");
  document.getElementById("old").setAttribute("data-muse-seen", "tok1");
  const got22 = run(stage.innerHTML);
  const g22 = eval(mkGuard(window.__musePick));
  check(
    "guard_stale_for_a_stamp_without_a_hash",
    got22 === "OLD-REPLY" && g22.fresh === false && g22.picked === true,
    JSON.stringify({ got22, g22 })
  );

  // 23-26) P8.17 the content hash covers body text only (text nodes minus buttons,
  // data-copy-exclude blocks and .hatch-md-code-header labels), so a copy button flipping to
  // 已复制 or a re-rendered code header does not read as a rewritten answer, while a change to
  // the body text itself still does.

  // 23) copy button + code header labels change after the stamp -> body hash unchanged -> stale
  stage.innerHTML = BUB(
    "old",
    'OLD-REPLY<div class="hatch-md-code-header">copy</div>' +
      '<div data-copy-exclude="1"><button>复制</button></div>'
  );
  eval(mkBase());
  document.querySelector("#old .hatch-md-code-header").textContent = "已复制 · 12 行";
  document.querySelector("#old button").textContent = "已复制";
  const got23 = run(stage.innerHTML);
  const g23 = eval(mkGuard(window.__musePick));
  check(
    "guard_stale_when_only_button_and_code_header_change",
    typeof got23 === "string" && got23.startsWith("OLD-REPLY") && g23.fresh === false && g23.picked === true,
    JSON.stringify({ got23, g23 })
  );

  // 24) the body text node itself changes -> body hash differs -> fresh (in-place rewrite)
  stage.innerHTML = BUB(
    "old",
    'OLD-REPLY<div class="hatch-md-code-header">copy</div>' +
      '<div data-copy-exclude="1"><button>复制</button></div>'
  );
  eval(mkBase());
  document.getElementById("old").firstChild.nodeValue = "NEW-ANSWER";
  const got24 = run(stage.innerHTML);
  const g24 = eval(mkGuard(window.__musePick));
  check(
    "guard_fresh_when_only_the_body_text_node_changes",
    typeof got24 === "string" && got24.includes("NEW-ANSWER") && g24.fresh === true && g24.picked === true,
    JSON.stringify({ got24, g24 })
  );

  // 25) only a data-copy-exclude block changes (e.g. a line counter) -> still stale
  stage.innerHTML = BUB("old", 'OLD-REPLY<span data-copy-exclude="1">1/2</span>');
  eval(mkBase());
  document.querySelector("#old [data-copy-exclude]").textContent = "2/2";
  const got25 = run(stage.innerHTML);
  const g25 = eval(mkGuard(window.__musePick));
  check(
    "guard_stale_when_only_a_copy_excluded_block_changes",
    typeof got25 === "string" && got25.startsWith("OLD-REPLY") && g25.fresh === false && g25.picked === true,
    JSON.stringify({ got25, g25 })
  );

  // 26) a bare <button> inside the bubble (no data-copy-exclude wrapper) whose label changes
  //     still leaves the body hash alone -> stale
  stage.innerHTML = BUB("old", "OLD-REPLY<button>复制</button>");
  eval(mkBase());
  document.querySelector("#old button").textContent = "已复制";
  const got26 = run(stage.innerHTML);
  const g26 = eval(mkGuard(window.__musePick));
  check(
    "guard_stale_when_only_a_bare_button_label_changes",
    typeof got26 === "string" && got26.startsWith("OLD-REPLY") && g26.fresh === false && g26.picked === true,
    JSON.stringify({ got26, g26 })
  );

  return out;
})()`;

const work = mkdtempSync(join(tmpdir(), "musedesk-fences-"));
const html = `<!doctype html><html><head><meta charset="utf-8"><style>
  body { margin: 0; font-family: sans-serif; }
  .hatch-chat-groupable-bubble { margin: 20px; padding: 12px; width: 360px; background: #eee; }
  pre.chl { margin: 4px 0; background: #f6f6f6; white-space: pre; }
  .hatch-md-code-header { display: flex; }
</style></head><body><div id="stage"></div></body></html>`;
writeFileSync(join(work, "index.html"), html);

const port = 9433 + (process.pid % 200);
const profile = join(work, "profile");
const pageUrl = pathToFileURL(join(work, "index.html")).href;
const child = spawn(
  browser,
  [
    "--headless=new",
    "--disable-gpu",
    "--no-first-run",
    "--no-default-browser-check",
    ...(process.platform === "linux" ? ["--no-sandbox"] : []),
    "--allow-file-access-from-files",
    "--window-size=1280,900",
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
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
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
await sleep(500);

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
