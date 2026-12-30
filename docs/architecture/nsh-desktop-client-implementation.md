# NSH 桌面工作台客户端实现与对比指南（`feat/nsh-desktop` 分支）

> 状态日期：2026-12-30 · 分支：`feat/nsh-desktop`（从 `main` `d30a606` 切出）
>
> 目标：在**不改动 `main` 分支 MyGo 桌面客户端**的前提下，用 **Native Shell（NSH `0.11.1`）+ 纯 Rust** 完整实现 Workbench 桌面工作台，连接同一个常驻 Rust `wb-server`，作为独立应用 `Workbench-NSH.app` 与 MyGo 版 `Workbench.app` **同时运行、并排对比**。

---

## 1. 一句话结论

- 新客户端位于 `apps/desktop-nsh/`，**100% Rust 实现 UI 与客户端逻辑**（`nsh-core` / `nsh-base` / `nsh-platform-macos` 精确锁定 `=0.11.1`，`default-features = false` 按需开启 `editor`/`highlight`/`term`/`svg`）。
- **零 WebView、零 QuickJS / JavaScript 虚拟机**（不靠 Web 页面渲染）：
  - `cargo tree --edges normal` 检查无任何 `quickjs` / `nsh-js` 依赖；
  - `otool -L` 检查最终二进制只链接 `AppKit`、`QuartzCore`、`CoreText`、`CoreGraphics`、`Foundation`、`Security`、`IOSurface`、`Network` 等系统原生框架，**不链接 `WebKit` 与 `JavaScriptCore`**。
- 与 `wb-server` 的关系与 MyGo 版完全一致：**Server 常驻持有任务/账本/审批/DAG/上下文，UI 是无状态客户端**。进程崩溃不影响后台 Agent 任务。
- 分支还顺带修复了 `wb-server` 的一个真实崩溃 bug：中文 Agent 输出触发 `supervisor.rs` 按字节切片 `[..80]` 和 32KB `drain(..keep)` 落在 UTF-8 字符边界内部导致 tokio worker panic（详见第 6 节）。

---

## 2. 工程结构与 Clean 分层

`apps/desktop-nsh` 是独立的 Cargo 包（自带空 `[workspace]`、`Cargo.lock` 已锁定，不污染 `native/Cargo.toml` 工作区，也不改变现有 `scripts/verify.sh` 默认行为）。

```
apps/desktop-nsh/
├── Cargo.toml / Cargo.lock     # nsh-* =0.11.1 精确锁定；default-features=false；零 QuickJS
├── nsh.json                    # 纯 Rust 根声明："rust": ".", "root": "App" + capabilities（windows / process.env / openUrl）
├── src/
│   ├── main.rs                 # 可执行入口：--server-socket、--self-test、--version、--fps、--background，run_app(AppSource::Rust)
│   ├── lib.rs                  # #[component] App 根组件、#[native_module("app/native")]、隐藏标题栏 WindowAttributes
│   ├── types.rs                # 对齐 Server serde camelCase 的完整 DTO；null_to_default 容错反序列化
│   ├── dpop.rs                 # Ed25519 DPoP 密钥（0600 文件，与 MyGo 共用 desktop-dpop.key）、JWK、RFC7638 JKT、DPoP JWT Proof
│   ├── rpc.rs                  # RpcTransport trait + UDS NDJSON 客户端（自动重连）+ WSS 客户端（独立 tokio actor 线程、TLS/自定义 CA/DPoP/TOTP step-up/心跳）
│   ├── timeline.rs             # 纯函数：领域事件 -> TimelineItem（工具卡配对、验收/门禁/移动事件映射）+ 移动端步骤 DSL 解析
│   ├── pty.rs                  # 基于 forkpty 的真 PTY 会话（非阻塞读、写、TIOCSWINSZ、Ctrl-C/SIGHUP 清理防僵尸）
│   ├── state.rs                # App Store：全部 UI Signal + RPC actions（blocking -> 引擎线程写 signal）+ 推送合并刷新
│   ├── theme.rs                # Obsidian 深色色板、shadcn Token JSON（同步染色 TextView/DiffView/Editor/Terminal）、弹簧/贝塞尔动效参数
│   ├── ui_kit.rs               # wb-ui 皮肤层：按钮/胶囊/卡片/输入框/SVG 图标/分段选择/模态容器/开关按钮（动效与主题统一封装）
│   └── views/
│       ├── shell.rs            # 主骨架、全局快捷键（⌘K/⌘B/⌘N）、主路由、底部状态条、Toast、3 个独立多窗口控制器
│       ├── titlebar.rs         # 原生隐藏标题栏（TitleBar 自动避让红绿灯）+ 品牌 SVG 图标 + 面包屑 + 连接徽章
│       ├── task_nav.rs         # 任务第一维度侧栏：搜索、筛选（全部/待审批/进行中）、实时状态胶囊、底部功能导航、独立窗口入口
│       ├── task_workspace.rs   # 任务工作台：任务头、5 个子标签、跨子标签置顶 Gate 横幅、流式时间线、插话纠偏台
│       ├── diff_panel.rs       # 原生 DiffView（Split/Unified、单文件/全量 Patch、DiffViewApi 展开/折叠全部、文件导航）
│       ├── context_panel.rs    # Plan/WorkUnit、假设与决策、工作流 DAG 节点跳转、独立验收记录、跨 Harness 上下文胶囊预览
│       ├── pool_mobile.rs      # 并行目录池槽位导入与租约展示、iOS/Android 模拟器无头启停、移动验证记录与截图证据查看/放大
│       ├── mr_code.rs          # GitLab MR 列表/详情/MR Diff/创建 Draft MR + 代码浏览（repo.tree + 原生 Editor 语法高亮）
│       ├── settings.rs         # UDS/WSS 连接切换、CA 证书/显式跳过校验开关、DPoP JWK 与一键 Token 签发、GitLab 配置、FPS 面板、TOTP 提权弹窗
│       ├── terminal_view.rs    # 内嵌真 PTY 交互式终端（nsh-base Terminal + TerminalApi.write_bytes + 按键回写 + 重启/清屏/Ctrl-C）
│       └── modals.rs           # 新建任务弹窗（完整参数/隔离/模式/ACP/移动验证选项）、⌘K Omni 快速派发、Draft MR 弹窗
├── tests/                      # 纯 Rust cargo test：单元、Headless UI、PTY、UDS 断线重连、TLS WSS+DPoP+TOTP 安全集成
├── App.test.tsx                # NSH 平台测试宿主冒烟用例
├── e2e/workbench_e2e.test.tsx  # 7 个真实 AppKit 离屏 E2E 场景，产出 17 张像素截图
└── scripts/
    ├── demo_fixture.py         # 隔离演示/对比数据环境（真实 wb-server + fake-omp，自修复任务 + 待审批高危门禁 + Swift/Kotlin Diff）
    ├── verify-e2e.sh           # 一键可重复全量验证（零 WebView/QuickJS 断言 → cargo test → 隔离 Server → 离屏 E2E → 截图检查）
    └── build-app.sh            # 打包 dist/nsh-desktop/Workbench-NSH.app（独立 Bundle ID、ad-hoc 签名、二进制级安全检查）
```

### 2.1 线程与状态纪律（规避此前 Go 客户端踩过的坑）

1. **所有 `Signal` 只在引擎线程写**：RPC 调用统一走 `spawn(async move { let res = blocking(move || tr.call(...)).await; store.update(...); })`。`blocking` 是 NSH 官方封装的 tokio 阻塞线程任务，`.await` 回到引擎线程后才写 signal，**编译期与执行模型双重保证无线程竞争**。
2. **后台推送经无锁通道汇入引擎节拍器**：UDS 读线程与 WSS tokio 线程只往 `std::sync::mpsc::Sender` 投递事件；引擎上的 `set_interval`（70ms 收流式增量、150ms 合并 Domain 刷新）在引擎线程消费，`Signal` 自带 `PartialEq` 相同值不重绘。
3. **DTO 空值容错**：`#[serde(default, deserialize_with = "null_to_default")]` 统一把 `null` 或非预期缺失字段映射为类型默认值，避免 Server 字段为 `null` 时整次请求解析失败（例如 `DiffResponse.summary` 实测是 `{additions, deletions, files, cwd, isGitRepo}` 对象，已按真实结构建模）。
4. **定时器与 PTY 生命周期随 owner 回收**：`Stored`/`set_interval`/`cleanup` 绑定在 NSH 组件 owner 上；任务切换或弹窗关闭时 PTY 立即 `stop()` 并回收子进程，不残留孤儿 shell。

---

## 3. 功能对照：NSH 版 vs MyGo 版

| 能力域 | MyGo 版（`apps/desktop`） | NSH 版（`apps/desktop-nsh`，本分支） | 备注 |
|---|---|---|---|
| 任务优先侧栏（搜索/筛选/状态徽标/折叠） | ✅ | ✅（SVG 矢量图标 + 状态色动态胶囊 + 弹簧/曲线过渡） | `⌘B` 切换，收起后内容区自动铺满 |
| 原生隐藏式标题栏 + 红绿灯避让 | ✅ 手写避让坐标 | ✅ `TitleBarStyle::Hidden` + `nsh_base::title_bar()` 自动测量避让 | 全屏切换系统控件收起/展开自动平滑跟随 |
| 会话时间线（用户/Agent/工具/验收/门禁/完成） | ✅ | ✅（流式 `TextView` `streaming: true` 增量 Markdown + CJK 避头尾 + 工具卡折叠/展开） | 支持实时 `text_delta` 流式气泡（脉冲点 + 未闭合语法补全显示） |
| 门禁 Gate 审批 | ✅ | ✅ **跨 5 个子标签置顶横幅** + 风险等级色标 + 推荐选项置顶 + `actionDigest`/`expectedRevision` 校验 + 裁决 toast | E2E 已在 Diff 页保持置顶验证，并在 UI 点击「批准一次」后真实驱动 Server 完成门禁任务 |
| 远程高危 Gate TOTP 二次提权 | ✅ | ✅ `step_up` 走 `auth.stepUp` 换绑定本机 DPoP 公钥的 5 分钟提权 Token，并在原 WSS 连接上重新 `auth.login` 原地更新 scope 后自动重试刚才的门禁 | 已通过真实 TLS WSS 集成测试验证错码拒绝、正码提权 |
| 代码 Diff 查看 | MyGo `DiffView` | NSH `DiffView`：Split/Unified **prop 热切换不 remount**、单文件 / 全量 Patch 模式、`DiffViewApi` 展开/折叠全部、文件列表 `+/-` 分色统计 | MyGo 限制切换布局需 remount；NSH 由响应式 Prop 原地更新 |
| 独立多窗口 | MyGo 有限支持 | ✅ 原生 `window()` 声明式多窗口：**独立 Diff 审阅窗、独立交互终端窗、独立任务看板窗**（与主窗口共享同一 Store 实时同步） | E2E 已验证开启、单独截图与 `pressClose` 关闭 |
| 内嵌交互终端 | ❌ 无内置 PTY 终端组件 | ✅ **`forkpty` + `zsh` 真 PTY + NSH `Terminal` ANSI 渲染**（支持按键输入、中文输入、Ctrl-C、清屏、重启 Shell、独立窗口弹出） | 单元测试覆盖执行命令、Ctrl-C 打断 `sleep` 后继续执行、重复 `stop()` 幂等 |
| 跨 Harness 切换与上下文胶囊 | ✅ | ✅ 胶囊 Markdown 预览（估算 token / 省略条数）+ 一键切回 `omp-rpc` 或交给 ACP 续跑（`thread.switchDriver`） | Server 侧同一契约 |
| 任务看板 / 多仓目录池 / 移动设备与验证 | ✅ | ✅ 看板统计与 Attention Inbox 快捷审批、目录池导入（`FutuClient1` 多目录模式）与互斥租约展示、模拟器无头启停、移动验证记录与截图放大 | 模拟器操作全部显式按钮触发，不自作主张弹用户模拟器 |
| GitLab MR 与代码浏览 | ✅ | ✅ MR 列表/筛选/搜索项目/MR Diff/Draft MR 创建与浏览器打开；代码树浏览 + **NSH `Editor` 50+ 语言原生语法高亮**（行号/折叠/缩进参考线） | 当前代码浏览为只读查看（与 MyGo `code.go` 一致，未接 LSP 会话流） |
| 远程安全连接（UDS / WSS + DPoP + 自定义 CA + Scope） | ✅ | ✅ UDS 断线自动重连与重订阅；WSS 独立 tokio actor 线程，支持自定义根 CA PEM、显式开关跳过 TLS 校验（带警告）、Token 一键签发、Scope 显示 | Rust WSS 安全集成测试全部通过 |
| 键盘快捷键与通知 | ⌘K / ⌘B / Toast | ⌘K Omni、⌘B 侧栏、⌘N 新建任务、Esc 关弹窗（原生 IME 组字优先）+ 弹簧入场 Toast 自动消隐 | 弹窗内 `Input` 原生走 `NSTextInputClient` |

---

## 4. NSH `0.11.x` 落地过程中核实的关键坑（对后续长期路线极有价值）

1. **一旦声明 `"capabilities"` 对象，未列出的能力默认收回，且「主窗口也没有特权」**：
   - `nsh-core/src/access.rs` 原话：`The first window needs the grant too: no window is privileged.`
   - 本分支在 `nsh.json` 只写 `capabilities.process.env` 时，主窗口 `<Window>`、`<Dialog>` 弹窗和额外 `window()` 全部因 `capabilities.windows` 未授权而被拒（日志 `windows of the app's own are not granted by capabilities.windows`），测试宿主随之报 `the window is not on screen`。
   - 解决：`nsh.json` 显式声明 `capabilities.windows`（`kinds` + `overlay: true`）与 `openUrl`；`process.env` 白名单控制测试脚本可用环境变量（如 `WORKBENCH_CORE_SOCKET` 与 `WB_NSH_E2E_REPO`）。另外，业务弹窗（新建任务 / ⌘K / TOTP / 截图放大）统一采用**主窗口内的 `.absolute().inset(0)` 覆盖层**而非原生独立 `Dialog` 窗口：不新建 NSWindow、同步挂载卸载、主窗口截图天然包含弹窗、`Headless` 与真实窗口行为一致，实测更稳定。
2. **`TitleBar` 的 `.pl(insets.left)` 是内部响应式绑定**：在外层 `title_bar()` 上直接 `.px(...)` 会覆盖内部左右避让 padding，导致按钮叠到红绿灯上。正确做法是不动 `title_bar()` 外层 padding，把间距放在其 `.child(内部容器)` 内。
3. **`when(...)` 未激活时不产生子节点，影响父容器 `justify_between`**：把条件提示放在常驻的 `view().flex_1()` 容器里（或直接用 `justify_end`），就能保证右侧按钮组永远贴右，不会因条件区消失而跑到左边。
4. **动态字符串闭包传给 `text(...)` 必须产出 `SharedString`**：`text` 收 `IntoReactive<SharedString>`，`&'static str` 与 `String` 字面值可直接传，但 `Fn() -> String` 闭包不会自动转 `SharedString`，用 `SharedString::from(...)` 显式转换最稳；`Input` 的 `.value/.placeholder` 则直接收 `IntoReactive<String>`。
5. **`Input` 光标/占位符颜色收 `Hsla` 而非 `AdaptiveColor`**：取 `t::hsla(hex)` 即可。
6. **`nsh test --target macos --headless` 的窗口能力**：
   - 完全不显示窗口、无 Dock 图标、不抢键盘，真实 AppKit 以完整帧率离屏绘制，`app.screenshot()` 直接出 PNG（约 150–320KB/张）。
   - `open(entry, { clock: {} })` 才会提供 `app.clock`（默认 `clock` 为 `null`）。
   - 纯 Rust 应用在测试子目录里用 `open("..")`（相对于测试文件目录解析）即可挂载 `nsh.json` 指定的 Rust root。
   - 首次构建 NSH 测试开发宿主（含 dev 特性的独立 runner，不进生产包）在本机约 1 分 40 秒；**之后增量重建 0.1–0.2 秒，整套 E2E 约 35 秒跑完**。

---

## 5. 如何运行对比（给决策者看的操作手册）

### 5.1 零分支切换：两个 `.app` 并排同时运行

本分支已构建出两个互相独立的原生应用包（不同 Bundle ID，可同时存在于 Dock）：

- MyGo 版：`dist/mygo-desktop/Workbench.app`（展示名 **Workbench**，来自现有 `apps/desktop` Go/MyGo 代码）
- NSH 版：`dist/nsh-desktop/Workbench-NSH.app`（展示名 **Workbench NSH**，纯 Rust NSH，独立 `workbench-nsh://` URL scheme，避免抢占 MyGo 的 `workbench://` 深链）

> 运行时**不需要** `nsh` CLI，也不依赖任何 Node/WebView。`nsh` 0.11.1 CLI 只是开发期跑离屏测试用，我们将其隔离安装在 `.workbench-local/tools/nsh-0.11.1/`（已 gitignore），**没有覆盖你全局的 `nsh 0.5.0`**。

### 5.2 方式一：连你自己的真实 `wb-server` 实时任务对比

两个客户端同时连默认 `~/.workbench/wb.sock`（同一份真实任务与状态，门禁在一边批准另一边实时同步变化）：

```bash
./scripts/compare-clients.sh
```

或手动打开：

```bash
open -n dist/mygo-desktop/Workbench.app
open -n dist/nsh-desktop/Workbench-NSH.app
```

### 5.3 方式二：用丰富演示任务对比（不花模型钱、不动你真实任务，强烈推荐先跑这个）

```bash
# 自动启动隔离 wb-server + fake-omp，预置：
#  - 一个已跑完「首轮自报失败 -> 独立验收不通过 -> 自修复 -> 验收通过」的任务
#  - 一个正处于「高危推送命令待审批」的任务（可直接在两边 UI 里点批准）
#  - 两个 iOS / Android 就绪任务 + 多文件 Swift/Kotlin Diff
# 然后同时打开 MyGo 版和 NSH 版并都连上这个演示 Server
./scripts/compare-clients.sh --demo

# 对比结束后清理演示 Server：
./scripts/compare-clients.sh --stop-demo
```

### 5.4 建议重点对比的 10 个体验维度

| # | 对比动作 | MyGo 版看什么 | NSH 版看什么 |
|---|---|---|---|
| 1 | 侧栏点击不同任务切换 | `when` 切换与动画曲线感 | 卡片/状态胶囊过渡、`Motion` 入场曲线 |
| 2 | Gate 横幅点击「批准一次」 | 裁决响应、toast、时间线刷新速度 | 原生按钮按压回弹、Gate 消失后布局补位、服务端推进反馈 |
| 3 | 切到 `代码改动 Diff` 并切换 Split/Unified、单文件/全量 Patch | Diff 渲染质感与切换是否 remount 闪动 | 原生 `DiffView` prop 热切换无 remount、`DiffViewApi` 展开/折叠 |
| 4 | 中文输入法在输入框打字组字，按 Return 上屏、按 Esc | 自绘 IME 组字候选窗与快捷键让路 | 系统原生 `NSTextInputClient`（组字时快捷键自动让路） |
| 5 | `内嵌终端`（NSH 独有）跑 `ls`、`top`、按 Ctrl-C、点重启/独立窗口 | MyGo 需外部终端 | 原生 `Terminal` + 真 PTY 的流畅度与 ANSI 颜色表现 |
| 6 | 点侧栏底部 `独立窗口` 区的 Diff / 终端 | — | 独立原生窗口弹出，关闭后按钮态同步还原 |
| 7 | `⌘K` 弹窗与 `+ 新建任务` 弹窗出入场 | magpie 曲线弹簧感 | 窗口内覆盖层 + `MotionPreset::ZoomIn` 原生弹簧入场 + 半透明遮罩 |
| 8 | `代码浏览` 打开工程、点 Swift/Kotlin 文件 | MyGo 编辑器高亮与 minimap | NSH `Editor` 50+ 语言高亮、缩进参考线、系统选区手感 |
| 9 | 流式输出时滚动时间线/复制长文本 | 重排与滚动流畅度 | 引擎线程增量排版（`TextViewStream`）与系统文本选择 |
| 10 | 内存/包体/后台 CPU | `Activity Monitor` 观察 | 对比两进程 Footprint 与空闲 CPU（NSH 空闲不跑帧时 CPU≈0–2%） |

---

## 6. 分支内附带修复：`wb-server` 中文输出 UTF-8 切片 panic

在搭建演示环境时，我们的 fake-omp 输出中文助手消息触发了 Server 的 tokio worker panic：

```
thread 'tokio-rt-worker' panicked at crates/wb-server/src/supervisor.rs:569:65:
end byte index 80 is not a char boundary; it is inside '独' (bytes 78..81 of string)
```

这会导致 Super-agent 循环卡死在 `running`，并持续占用工作区租约，使后续任务永远停在 `queued_lease`（排队等锁）。这同时影响 MyGo 和 NSH 客户端——真实中文模型回复稍长就会命中。

本分支在 `native/crates/wb-server/src/supervisor.rs` 做了最小且安全的修复（外加单测 `supervisor::utf8_boundary_tests`）：

1. 助手消息去重前缀 `text[..text.len().min(80)]` 改为按字符边界向下取整的安全切片 `char_prefix_bytes(&text, 80)`；
2. `last_text` 超 32KB 时的 `drain(..keep)` 对 `keep` 同样做字符边界向下取整（`floor_char_boundary`）；
3. 门禁摘要里的 `action_digest[..14]` 改用安全的 `.get(..14).unwrap_or(...)`。

---

## 7. 验证命令与证据

### 7.1 NSH 客户端专属一键全量验证（零人工参与）

```bash
bash apps/desktop-nsh/scripts/verify-e2e.sh /tmp/wb-nsh-gallery
```

包含 5 步，任一失败即非零退出：
1. `cargo tree` 断言生产依赖树零 `quickjs`/`nsh-js`；
2. 构建 `wb-server` 并运行 `apps/desktop-nsh` 全部 `cargo test`（单元测试 + `nsh-testing` 纯 Rust `Headless` UI 交互测试 + PTY 终端测试 + UDS 断线重连集成测试 + 真实 TLS WSS+DPoP+TOTP 安全集成测试）；
3. 启动全新隔离演示 `wb-server` 并预置自修复任务与待审批门禁（全程只跑 fake-omp，不调付费模型）；
4. 在真实 AppKit 离屏宿主上跑 `App.test.tsx` 与 `e2e/workbench_e2e.test.tsx`（7 个场景，覆盖跨标签 Gate 置顶、UI 批准 Gate 并完成任务、中文插话、弹窗真实发起任务、内嵌 PTY 终端、胶囊/看板/代码编辑器/设置、独立多窗口开启与关闭）；
5. 校验关键 PNG 截图均已产出。

### 7.2 仓库原有全量离线验证（确认未破坏 MyGo、Server、Tern 插件）

```bash
./scripts/verify.sh
```
（覆盖 `native` 全 workspace Rust 测试、MyGo `uivet` + `go vet` + `go test -race`、MyGo `.app` 打包与 `--self-test`、Tern Luau 插件全部单元与冒烟测试。）

### 7.3 精选真实像素截图（运行实拍，非设计稿）

- 任务工作台 + 跨标签置顶高危 Gate 横幅：

  ![任务工作台与置顶 Gate](../screenshots/nsh/01-task-session-gate.png)

- 原生 `DiffView`（并排模式、Swift 词级高亮、Gate 横幅跨标签置顶）：

  ![DiffView 与置顶 Gate](../screenshots/nsh/02-diff-with-pinned-gate.png)

- 自修复时间线（失败工具卡、红色独立验收未通过、自修复重试、Markdown 回复）：

  ![自修复时间线](../screenshots/nsh/05-selfheal-timeline.png)

- 新建任务弹窗（窗口内覆盖层、原生输入框与分段选项）：

  ![新建任务弹窗](../screenshots/nsh/07-composer-modal-filled.png)

- 内嵌真 PTY 交互式终端：

  ![内嵌终端](../screenshots/nsh/09-embedded-pty-terminal.png)

- 代码浏览（NSH `Editor` Swift 语法高亮、行号与缩进参考线）：

  ![代码浏览器](../screenshots/nsh/12-code-browser-editor.png)

- 独立原生 Diff 窗口与独立终端窗口（共享同一 Store）：

  ![独立 Diff 窗口](../screenshots/nsh/16-detached-diff-window.png)

  ![独立终端窗口](../screenshots/nsh/17-detached-terminal-window.png)

### 7.4 全部 17 张截图与本地画廊页

全部 17 张运行实拍截图已随分支提交在 `docs/screenshots/nsh/` 下，也可直接用浏览器打开 [`docs/screenshots/nsh/gallery.html`](../screenshots/nsh/gallery.html) 网格翻阅（纯本地静态页，不联网）。

### 7.5 实测性能与体积指标（本机 Apple Silicon，macOS 27）

- 生产依赖树：`cargo tree --edges normal` 共 300+ crate，**零 `quickjs` / `nsh-js`**；`otool -L` 仅见系统原生框架（`AppKit`、`QuartzCore`、`CoreText`、`CoreGraphics`、`Foundation`、`Security`、`IOSurface`、`Network`、`Carbon` 等），**无 `WebKit` / `JavaScriptCore`**。
- 编译耗时（debug）：首次编译 NSH 核心依赖并链接可执行文件 **~33s**；改 UI 代码后增量 `cargo check` **~0.4–1.8s**。
- 编译耗时（release，含 `lto = "thin"`）：首次全量 **2m08s**（产物可执行文件约 **27 MB**）。
- 测试执行耗时：
  - 纯 Rust `cargo test` 全套（5 单元测试 + 2 `Headless` UI 交互测试 + 1 真 PTY 测试 + 1 UDS 断线重连测试 + 1 真实 TLS WSS 安全测试）合计 **约 7–10s**（其中 `Headless` UI 测试本身 **0.08s**、TLS WSS 安全测试 **~2.7s**）。
  - `verify-e2e.sh` 端到端流程（含隔离 Server 预置自修复与门禁任务、离屏 AppKit 测试宿主增量构建、8 个 `.test.tsx` 用例及 17 张像素截图产出）全程 **约 60s**（其中 7 个核心 E2E 场景约 **48s**）。

## 8. 实测验收结论汇总（全部 AI 自行跑通，零人工参与）

- `cargo test`（`apps/desktop-nsh`）：**11 项测试全部通过**（5 单元 + 2 纯 Rust `Headless` UI 交互 + 1 真 PTY + 1 UDS 断线重连 + 1 TLS WSS+DPoP+Scope+TOTP 安全集成；另 `wb-server` 内新增 UTF-8 边界单测通过）。
- `bash apps/desktop-nsh/scripts/verify-e2e.sh`：输出 **`ALL_NSH_VERIFICATION_PASSED`**；`App.test.tsx` 1/1 + 离屏 AppKit E2E **7/7 全过**，产出 **17 张像素截图**（全部保存在 `docs/screenshots/nsh/`）。
- 打包与签名：`apps/desktop-nsh/scripts/build-app.sh` 产出 **`dist/nsh-desktop/Workbench-NSH.app`**（独立 Bundle ID `dev.workbench.superagent.nsh`，二进制 **27 MB**，ad-hoc `codesign --verify` 通过，`.app` 二进制 `--self-test` 对临时真实 `wb-server` 返回 `{"ok":true,"engine":"rust-wb-server",...}`）。
- `.app` 真实事件循环浸泡测试：以 `--background`（不抢键盘焦点）连接演示 `wb-server` 连续运行 **10 秒**存活正常，常驻 RSS **约 114 MB**，stderr **零 panic / 零 fatal**，`SIGTERM` 正常退出。
- 仓库原有全量回归 `bash scripts/verify.sh`：输出 **`ALL_OFFLINE_VERIFICATION_PASSED`**（native Rust 全 workspace 测试、MyGo `uivet` 0 问题 + `go test -race` 全绿、MyGo `Workbench.app` 打包签名与自测、CLI、Tern Luau 单测/冒烟/类型检查全部通过）。
- `main` 分支保持原样未动（本分支所有提交都在 `feat/nsh-desktop` 上）。

