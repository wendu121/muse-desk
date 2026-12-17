# VERIFICATION — P1 (Tauri 2 shell + isolated per-account webviews)

Commit: `ec30326` (follows P0 `e8d76f8`)

## 交付物

- `rust/crates/musedesk-runtime/` — 账号模型、`accounts.json` 原子存储、`ViewSpec` 隔离规格、舞台几何换算、LRU 休眠策略（10 tests）
- `rust/apps/desktop/` — Tauri 2 无边框主窗 + 每账号一个 `WebviewWindow`（`data_directory` / `user_agent` / `proxy_url` / `parent`）+ 账号 CRUD / 激活 / 休眠命令 + vanilla JS 壳
- 工具链：Tauri 2.13 要求 rustc ≥ 1.92（实测 `rustc 1.100.1`）

## 实测输出

```
$ cargo test --offline --workspace --exclude musedesk-desktop
running 19 tests  (musedesk-core / graph_flow)        ... ok
running 10 tests  (musedesk-runtime / runtime_flow)   ... ok
test result: ok. 10 passed; 0 failed

$ cargo build -p musedesk-desktop --config 'source.tuna.registry="sparse+https://mirrors.tuna.tsinghua.edu.cn/crates.io-index/"'
Finished `dev` profile [unoptimized + debuginfo] target(s) in 36.74s
EXIT=0

$ ./target/debug/musedesk-desktop.exe   (smoke, 6s)
Id     MainWindowTitle Responding
28732  MuseDesk        True
msedgewebview2 进程数: 12     # WebView2 已加载 ui/index.html
```

## 对照实验

| 断言 | 回退的改动 | 回退后实测输出 | 结论 |
|---|---|---|---|
| A1 `musedesk-desktop` 可编译 | `window_toggle_maximize` 里的 `main.toggle_maximize()`（改回原实现） | `error[E0599]: no method named toggle_maximize found for struct tauri::WebviewWindow<R>` / `error: could not compile musedesk-desktop` / `EXIT=101` | 断言受该改动管住 |
| A2 Tauri 2.13 需要 rustc ≥ 1.92 | 工具链回到 `rustc 1.90.0`（rustup 升级前） | `error: rustc 1.90.0 is not supported by the following packages: tauri@2.13.1 requires rustc 1.92; wry@0.58.2 ...; tao@0.38.0 ...; muda@0.22.2 ...; tauri-build@2.8.1 ...` | README 中 "rustc >= 1.92" 的声明有实测依据 |
| A3 休眠选牺牲者跳过 pinned 与 active | 测试断言改为期望 3 个（原写错） | `hibernation_picks_lru_skipping_pinned_and_active ... FAILED`（expected 3, got 2）→ 证明 `choose_victims` 确实排除 pinned/active，是断言写错 | 策略行为已证实，断言已改为期望 2（a、d） |

## 未验证 / 已知缺口

- 未在真实 Muse 站点上验证账号登录态在「休眠 → 再激活」后是否保留（`data_directory` 会话复用是 WebView2 行为，未实测）。
- 账号窗口跟随主窗拖拽的 `stage-relayout` 链路只验证到「进程存活 + WebView2 加载」，未做逐帧位置比对。
- 未加托盘、全局快捷键、PIN 锁、自动更新（P2）。
- 尚无 `REVIEW.md`（独立 reviewer 子代理未跑）。
