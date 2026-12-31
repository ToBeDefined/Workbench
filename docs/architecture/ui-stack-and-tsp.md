# Workstation UI 技术栈：基于 Tern Rust UI 框架的原生界面 vs Electron

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **日期与基准**：2026-12-28。结论基于本地 Tern 源码（`/Users/tbd/Git/Other/tern`）与本机 Tern `1.0.6 (d6485d8)` 二进制实测，不是凭框架名推测。
> **回答的问题**：Tern 里有一套 Rust 实现的 UI 框架，能否基于它来做工作台的 UI、替代 Electron？
> **可交互流程图与界面设计稿**：[`../design/index.html`](../design/index.html)（直接用浏览器打开，离线零依赖；含 7 张可播放流程图与 5 张使用 Tern 原生 CSS 实现的高保真交互设计稿）。
> **最新实装状态（2026-12-29）**：Tern 插件（`New Task` 发起台 / `Overview` / `Detail` 会话活动）、生产 ACP Facade UDS runtime（`workstation-omp` 原生 ACP 聊天接入 Core 托管会话）与 `workstation.launch` RPC 已实装，详见 [`./tern-plugin-desktop-integration.md`](./tern-plugin-desktop-integration.md)（含 `mlua` userdata 守卫、无头虚拟时钟与 `gate.resolve` schema 等实测排坑）。

## 0. 一句话结论

**可以，而且我们的工作台桌面主界面本来就不采用 Electron——直接复用 Tern 原生窗口外壳，界面像素全部由 Tern 这套 Rust UI 框架（`stencil-ui` + `stencil-gfx`）绘制。**
具体落地按界面类型分三条原生通道（ACP→`tern-acpchat` 聊天、omp 自带 TSP 会话、插件 `ui.luau`/`tern.ui` 视图与 TSP pane 程序），个别重 Web 生态的复杂面板可用 Tern 内嵌的**系统浏览器引擎**（macOS `WKWebView`，不打包 Chromium）补充，远程无 Tern 环境用轻量 Web 审批页兜底。

**不建议现在做的路线**：脱离 Tern 外壳，直接 `path` 依赖 Tern 的 Rust crate（`stencil-ui` / `stencil-gfx` / `stencil-window`）用 Rust 重写一个独立 `Workstation.app`。它在技术上完全可行（MIT 许可、仓库内就有 `tern-docs`/`tern-demo` 等非终端独立应用先例），但会**同时冲击你的三条硬约束**：上游无痛合并更新（需求 #8）、快速迭代（需求 #9）、以及白嫖 Tern 已做好的 Agent 聊天/diff 批注/远程 pane 体验（需求 #1/#7）。

---

## 1. Tern 这套 Rust UI 框架到底是什么（源码核实）

从 `/Users/tbd/Git/Other/tern/Cargo.toml` 与各 crate manifest 核实：

| 层 | Crate / 目录 | 真实职责（来自 `Cargo.toml` description 与源码） | 渲染后端 / 依赖 |
| --- | --- | --- | --- |
| 保留模式 UI 工具包 | `stencil-ui`（`lib/ui`） | "Retained UI toolkit: document tree, CSS cascade, layout, paint and layers, events, animation, scrolling and text input"，含 `accesskit` 无障碍、GPU 离屏截图（`capture` feature） | `stencil-css`、`stencil-layout`、`stencil-text`、`stencil-gfx`、`tiny-skia` |
| GPU 渲染与合成器 | `stencil-gfx`（`lib/gfx`） | 图元、路径、图片、字形、图层与特效渲染；WGSL shader 经 `naga` 翻译到各后端 | **macOS/iOS：Metal**（`gpu::metal`、`objc2-metal`、`objc2-quartz-core`）；**Linux/Android/Windows：Vulkan**；**Web(wasm32)：WGSL/WebGPU**；CPU `tiny-skia` |
| 原生窗口与平台层 | `stencil-window`（`lib/window`）、`stencil-platform`（`lib/platform`） | 窗口生命周期、菜单、光标、剪贴板、GPU 环境/恢复、事件分发、原生扩展 | macOS 直接用 `objc2-app-kit`（**不是 winit/tao，也不是 Chromium 壳**） |
| 富内容原生视图 | `lib/markdown-view`、`lib/diff`、`lib/highlight`、`lib/diagram-view`、`lib/tex`、`lib/svg-gfx` | Markdown、Diff、代码高亮、图（diagram）、TeX 数学公式、SVG 的原生绘制 | 直接画进 `stencil-ui` 文档树 |
| 内嵌系统网页引擎 | `stencil-webview`（`lib/webview`）、`stencil-platform` webengine | "an element showing a page drawn by the system's browser engine" | macOS 源码实测使用 `WKWebView`（`lib/platform/src/mac/webinput.rs` 引用 `objc2_web_kit::WKWebView`）；Windows `WebView2`（`webview2-com`） |
| TSP 渲染器 | `tern-surface`（`app/tern-surface`） | 把 TSP 文档 diff 成保留模式 `stencil-ui` DOM 并原生绘制，把指针事件回传给程序 | 依赖 `stencil-markdown-view`、`stencil-diff`、`stencil-diagram-view`、`stencil-tex`、`stencil-webview` 等 |
| 原生 ACP 聊天程序 | `tern-acpchat`（`app/tern-acpchat`） | "Tern's native chat for ACP agents: drives a stencil-acp client and draws omp's chat vocabulary over the Tern Surface Protocol" | Rust 二进制，在 pane 里讲 TSP（`tern acp` 拉起） |

许可证与发布状态：
- 仓库 `LICENSE` 为 **MIT**（Stencil Labs, Inc.）。
- 但 workspace `package.license` 继承的同时 **`publish = false`**（`Cargo.toml` 第 12 行 `publish = false`，各 crate `publish.workspace = true`），**不发布到 crates.io**，属于内部 crate，API 无外部 SemVer 兼容承诺。
- workspace 使用 `edition = "2024"`、专属 `rust-toolchain.toml`、`[patch.crates-io]` 本地 `vendor/*` 补丁与 `stencil-cfg` 自定义构建 cfg（`cfg(stencil_shipping)` 等）。

---

## 2. 外部程序“用上这套 Rust UI 框架”的三条官方通道

Tern 已经把这套 Rust UI 渲染器通过三种稳定 Interface 暴露给外部代码，**不需要把 Rust crate 当库链接进自己的进程**：

### 2.1 Luau 插件：`host.luau` `model` + `ui.luau`（或 `view`）+ `window.luau`

渲染链路：Luau 计算状态/模型 → Tern 内部转成语义树/keyed DOM → `stencil-ui` CSS 层叠与布局 → `stencil-gfx` Metal/Vulkan GPU 绘制。**`ui.luau` 不是画在 WebView 里的 HTML，而是 Tern 自己的原生保留模式 UI 树**（源码 `stencil-ui` 负责文档树与布局绘制）。

经本机 Tern 1.0.6 实测与 `sdk/plugins/examples/longrun` 官方示例核对的关键事实：
1. **manifest 硬要求**：`plugin.toml` 必须有整数 `schema = 1`（缺了报 `missing schema`）；`[[blocks]]` 必须有 `title`（缺了报 `missing field title`，退出码 1）；`id` 必须匹配 `^[a-z][a-z0-9-]{0,31}$`；`host` 与 `service` 是别名只能写一个；未知 key 报错。
2. **`model` 而非 `view`**：block 声明了 `ui`（或存在 `[ui.main]`）时，`tern.block.define` 必须提供 **`model = function(state, cx)`**，不能靠 `view`（实测缺 `model` 报 `tern.block.define: mission: model must be a function`）。
3. **`ui.luau` 返回表**：返回 `{ mount = fn(ui, model), update = fn(ui, model)?, event = fn(ui, ev)?, unmount = fn(ui)? }`。`ui` 对象可用方法在 `longrun/ui.luau` 中实测可见：`ui.el(key, parentKey, tag)`、`ui.text(key, text)`、`ui.attr`、`ui.classes`、`ui.bind(key, eventName)`、`ui.canvas`、`ui.embed`、`ui.confirm`、`ui.send`、`ui.after`/`ui.every`；也可用 `tern.kit`（`blocks.md` 提供 `kit.table`/`kit.tabs`/`kit.button` 等声明式 helper，骨架不硬依赖，PLG-02 验证后选用）。
4. **事件回传协议**：`ui.luau` 中 `ui.send(key, name, value)` → host `BlockDef.event(state, ev, cx)` 收到 **`ev.key`、`ev.ev`（等于 name）、`ev.value`**（字符串，见 `longrun` 示例 `ui.send("scrub","threshold",...)` ↔ `ev.ev == "threshold"`, `tonumber(ev.value)`）。
5. **三种 VM 上下文严格隔离**：
   - `host`（`tern.context == "host"`）：可用 `tern.process.spawn`、`tern.fetch`，`require("./相对路径")` 按调用文件相对解析，**不受 `modules` 限制**。
   - `window`（`tern.context == "window"`）：可用 `tern.process`、`tern.ui.mount`、`cx.git:annotate` 等，同样 `require("./相对路径")`。
   - `ui.luau` 受限 UI bundle（跑在窗口 replica 上，`longrun/ui.luau` 首行注释原文："The pane runs on the replica. No paths, clocks, processes or permissions are available here."）：
     - **不能** spawn 进程、发网络请求、访问 window API；
     - `require(name)` **只按文件 stem** 解析，且目标必须在 `[ui.main].modules` 白名单里（实测 `modules = ["src/views/overview.luau"]` 对应 `require("overview")`）；
     - `modules` 里列的文件**必须真实存在**（实测列不存在文件直接报 `is not a plugin: No such file or directory` 退出 1）；
     - 每个 entry 最多 **32 个模块**、entry+modules+messages 总源码 **≤ 1 MiB**（注释空行也算）；
     - 原生能力只有经用户批准的 `ui.cap`（`git`/`files`/`db`/`session`/`settings`/`clipboard`/`board`/`procs`）。**注意 `ui.cap` 的 `db` 只读打开 SQLite 时若存在 `-wal`/`-journal`（WAL 模式）会直接拒绝读取**（`blocks.md` 明确说明），所以**严禁用 `ui.cap.db` 直连 Core 的 WAL SQLite**，一切 Core 数据走 host → `stdio-bridge.ts` → UDS RPC。
6. **窗口槽位与内嵌限制**：`tern.ui.mount(id, { ui = "<name>", slot = ... })` 支持 `sidebar.panel`、`statusbar.widget`、`statusbar.popover`、`overlay.modal`、`overlay.panel`、`context.menu`、`inline.lens`。**Terminal 与 Web leaves 只允许挂在 pane 类型的 mount 上，`window mounts`（sidebar/modal 等）不能嵌入 terminal/web leaves**（`blocks.md` 明确说明）。

### 2.2 TSP（Tern Surface Protocol）：任何进程都能让 Tern 用 Rust 原生画 UI

`docs/src/protocol/index.md` 与 `elements/*.md` 核实：
- 程序在 pane 里通过 pty stdout 发 `ESC _ tsp;... ESC \` 帧，发送**语义组件树**（如 `{"k":"card","p":{"head":"..."},"c":[...]}`），Tern 负责布局、字体测量、换行、动画与主题配色。
- **内带传输、天然支持远程**：TSP 走 pty 带内协议，官方明确写 "**TSP works over ssh and through Tern's session daemon**"。也就是说，远端机器上跑的 TSP 程序，手机或另一台电脑的 Tern 远程连上去看到的依然是 **Tern 本地 Rust UI 框架原生绘制的界面**，不经过网页截图或像素串流！
- 组件词表非常丰富（不是简陋文本块）：
  - 文本与代码（`elements/text.md`）：`text`、`md`（Markdown）、`doc`、`code`（代码高亮）、`shell`、`diff`（diff 高亮）、`ansi`、`rows`、`math`（TeX 公式）；
  - 数据展示（`elements/data.md`）：`kv`、`stats`、`table`、`tree`、`json`、`badge`、`image`、`carousel`、`media`、`web`（内嵌真实系统网页）、`attachment`；
  - 导航与选择（`elements/lists.md`）：`list`、`item`、`menu`、`menubar`、`tabs`、`nav`、`breadcrumb`、`pager`、`picker`；
  - Agent 工作流原语（`elements/work.md`）：`tool`、`agent`、`trace`、`stacktrace`、`checklist`、`message`、`suggestions`、`questions`（原生提问表单！）。
- Surface 模式（`protocol/surfaces.md`）：`inline`（会话内联，omp 用 `role: "omp.session"`）、`screen`（全屏 pane 应用）、`flow`（命令行流程输出留在 scrollback）；`chat: true`（或 `role: "omp.session"`）自动启用 Tern 聊天样式：`main` 为 transcript、`dock` 为输入框，pane 被 Tern 当作 Agent（带 Agent chip、进入 inbox 和 Agents widget、composer `send` 事件）！
- **omp 自己就讲 TSP**：`protocol/index.md` 和 `surfaces.md` 多处明确 omp 使用 `omp.session`、`omp.rewind` 等 TSP surface——这是 omp 在 Tern 里体验远超普通终端的根本原因。

#### 2.2.1 重大更新：官方 TSX SDK `@stencil-hq/tern` 已核实发布在 npm（版本 `1.0.6`）

从 `sdk/typescript/` 与 npm 注册表核实（详见专项深化文档 [`workspace-and-tern-native-ui.md`](./workspace-and-tern-native-ui.md) §一.3）：
- `npm view @stencil-hq/tern` 实测 **`latest = 1.0.6`**，与本机 Tern 二进制版本完全一致；ESM、**零运行时依赖**（自带 `jsx-runtime` 不依赖 React）、Node ≥22 直接跑包内 `dist/`。
- TSX 配置 `"jsx": "react-jsx", "jsxImportSource": "@stencil-hq/tern"`，直接写 `<card>`、`<table>`、`<stats>`、`<tabs>`、`<tool>`、`<questions>`、`<diff>`、`<editor>` 等组件树，`session.open({ mode, font: 'sans' })` 后 `surface.render({ main, dock })`。
- SDK 自动做帧 APC 分块、key 派生 id 的 diff 增量与流式 `append`、credit 流控、键盘/粘贴协议解析与 `ViewError` 重复 key 保护；非 Tern 环境 `connect()` 返回 `null` 可平滑降级纯文本。
- 因此自写 TSP 程序**不需要手写 `ESC _ tsp;` 协议字节**，直接用 TS/TSX 声明式写视图，官方文档推荐的 `design.md` 原生组件配方开箱即用。

### 2.3 `web` / `web.embed`：在 Tern 原生 pane 里局部嵌入系统 `WKWebView`

- TSP 有内建 `web` 节点（`elements/data.md`）：页面画在系统浏览器引擎里，带惰性加载（未滚入视口不加载）、**30 秒无焦点空闲自动休眠成静态截图并关闭浏览器引擎释放内存**、独立不落盘的 cookie/storage、`w`/`h` CSS 尺寸配置；点击才接管键盘，Esc 或点外部归还焦点给聊天。
- Luau `[ui.<name>]` 可声明 `capabilities = ["web.embed", "terminal.embed"]` 配合 `nativeLeaves` + `ui.embed` 嵌入原生终端/网页 leaf（仅限 pane mount）。
- **它用的是系统 `WKWebView`（macOS）/ WebView2（Windows），不是 Electron 捆绑的 Chromium**：内存开销小得多、无需携带约 100MB+ 的 Chromium 二进制，随 Tern 自动更新系统 WebKit 安全补丁。

---

## 3. 四条候选路线对比（能否替代 Electron）

| 路线 | 做法 | 是否 Electron | 迭代速度 | 合并/更新 Tern 成本（需求 #8） | 白嫖原生 Agent 能力 | 结论 |
| --- | --- | --- | --- | --- | --- | --- |
| **R1. 原版 Tern 外壳 + ACP Facade + 插件 `ui.luau` + omp 原生 TSP**（当前主方案） | Tern 负责窗口/分屏/标签/聊天/diff/omp；我们写 TS Core、TS ACP Facade 与薄 Luau 插件 | 否 | **极快**：TS `tsx watch` 秒级、Luau `tern plugin link` 保存即热重载 | **极低**：零改 Tern Rust，直接用官方 release 二进制升级；CI canary 兜底 | **全部保留**（`tern-acpchat`、`omp.session` TSP、原生 Review diff 批注、Agents inbox、远程 pane） | **默认主路线（推荐）** |
| **R2. 用官方 `@stencil-hq/tern` TSX SDK 写 TSP 原生 Pane 程序**（推荐作为重型工作台主面板） | TSX 声明式写 TSP 组件树（`<table>`/`<tool>`/`<card>`/`<stats>`），SDK 走 TSP 线协议，由 `tern-surface` 原生渲染；`workstation pane open` 或 Luau `open-cockpit` 拉起 | 否 | **极快**：TSX/TS 编写、热重载，无 Luau 沙箱 32 模块/1MiB/禁网限制，直接连 Core UDS | **极低**：依赖官方公开 npm 包 `1.0.6` 与公开线协议，不改 Tern Rust | 保留（与 omp 同源组件词汇，支持远程 pane） | **强烈推荐用于完整 Mission Control / 多仓 MR 工作台 / 工作流驾驶舱**（落地任务 `M2-TSP-01..03`） |
| **R3. 脱离 Tern 壳，直接依赖 `stencil-ui`/`stencil-gfx`/`stencil-window` 用 Rust 自写独立 App** | 外部 cargo workspace 或 Tern workspace 内新 crate 链接 `stencil-*` | 否 | **慢**：UI 全用 Rust 写并增量编译链接；改 UI 状态不能热重载 | **高**：`publish=false` 内部 API 随上游任意变；绑定 `vendor/*` 补丁、`edition 2024`、自定义 cfg 与构建链 | **大量丢失**：`stencil-ui` 只是通用 UI 工具包；ACP 聊天业务在 `app/tern`/`tern-acpchat`，diff 批注/Agents 管理/SSH 远程会话编排在 `app/tern` 里，**不会随 `lib/ui` 自动得到**，需自己重造 | **现阶段不推荐**；仅未来做独立品牌 App 时作为可选 UI Adapter 评估 |
| **R4. 局部 `web` / `web.embed`（系统 WKWebView）+ 远程轻量 Web 页** | 个别重 Web 交互面板嵌系统 WebKit；无 Tern 环境用 `clients/web` 浏览器页 | 否（用系统 WebKit，不捆绑 Chromium） | 快（局部 HTML/JS） | 低（系统 WebView API 稳定） | 与外层原生 pane 共存 | **按需局部使用**，不作为主界面框架 |

### 为什么 R3（直接用 Rust crate 写独立壳）吸引力没有看上去那么大

1. **好用的部分不在 `lib/ui` 里**：`stencil-ui` 提供的是 DOM/CSS/布局/绘制/事件能力，相当于一个“原生 GUI 引擎”。而你想替代 Electron 得到的体验——聊天流、工具卡片、subagent 折叠卡、计划列表、原生 diff 内联批注、omp TSP 交互、Agents 面板、inbox、分屏、远程 pane——都实现在 **`app/tern`（主程序）与 `app/tern-acpchat` / `app/tern-surface`** 里。脱离 Tern 壳自己链接 `lib/ui`，意味着这些界面要自己在 Rust 里重写一遍。
2. **上游耦合反而更重**：`publish = false` 的 crate 之间 API 没有兼容承诺；`lib/window` 与 `lib/platform` 和 Tern 的字体、主题（`stencil-theme-geist`）、构建 cfg（`stencil-cfg`）、`vendor/` 补丁绑定。我们的 headless 实测里，连跑 `palette`/`key` 场景都要求 `STENCIL_FIXTURE_ROOT` 指向 `app/tern`（含 `goldens` 与本地化资源）——直接链接这套栈会把这类构建期/运行期环境依赖带进我们自己的发布物。
3. **与目标冲突**：工作台的核心竞争力是“自我设计、自我实现、跨 harness 上下文、移动验证、GitLab 交付”这套 TS 领域逻辑（Core）。把大量人力花在 Rust GUI 重写上，违背了“TS 核心快速迭代、Rust 只做热路径”的既定选型（需求 #9），还会让每次同步上游 Tern 变成 Rust UI 适配工程（冲击需求 #8）。

### 未来如果仍想要独立 `Workstation.app`（演进路径）

Core 从一开始就是独立进程（`workstationd`），所有客户端只通过 **UDS/WSS JSON-RPC + 事件订阅 + ACP** 通信，UI 天然是可替换的 Adapter（Seam）：
- **第一步（M2–M4）**：主界面在 Tern 里用 R1 + R2，Core 不含任何 Tern 私有逻辑（Luau 只做 view model 格式化与 RPC 转发）。
- **第二步（未来可选）**：若业务稳定后仍希望有独立图标 App：
  - 轻量路线：Tauri 或薄原生壳（系统 WKWebView）加载 `clients/web` 增强版（本地 `127.0.0.1` 回环连接 Core UDS/WS）——改动最小；
  - 原生路线：再评估 R3（锁定 Tern git rev 在独立 cargo workspace 写 `workstation-shell` crate，或 fork Tern 但自有 crate 全部放独立新目录、不改上游文件，配 CI 每日 merge 冲突预算门禁）。届时 Core 与既有 Tern 插件都不用推倒。

---

## 4. 定稿的 Workstation UI 分层矩阵（彻底不用 Electron）

| 界面场景 | 通道与载体 | 像素实际绘制者 | 我们编写的语言 | 备注 |
| --- | --- | --- | --- | --- |
| 桌面主窗口、分屏、标签、主题、SSH/远程连接 | 原版 Tern App（或 `tern remote`） | `stencil-window` + `stencil-ui` + Metal/Vulkan | 无（官方二进制） | 直接升级官方 Tern |
| omp 主力会话交互 | 在 Tern pane 直接运行 omp（`role:"omp.session"` TSP） | `tern-surface` → `stencil-ui` | 无（omp 自带 TSP） | omp 原生体验最优解 |
| ACP 多 harness / Core 托管 omp 会话（含 steer、审批、fork、回放） | `workstation acp-facade`（stdio ACP v1）→ `tern acp workstation-omp` → `tern-acpchat` | `tern-acpchat` → TSP → `stencil-ui` | **TS**（Facade） | Facade 把 Core 事件映射成 ACP / omp 聊天词汇 |
| Mission Control（任务总览、Gates 审批、计划详情、验证证据、MR/CI 列表） | 单 `mission` block（`model` + `ui.luau` 原生 DOM 树）+ `tern.ui.mount`（sidebar/statusbar） | `stencil-ui` + `stencil-gfx` | Luau（薄 view）+ TS bridge | 一个 manifest block、多 tab 切换 |
| 重型主工作台面板（完整 Mission Control 含多仓视图、跨仓 MR 审阅台、工作流驾驶舱） | **官方 `@stencil-hq/tern` TSX SDK 写的 TSP pane 程序**（`connect` → `session.open({ mode:"screen", font:"sans", closable:true })` → `surface.render(...)`） | `tern-surface`（`md`/`diff`/`table`/`tree`/`tool`/`questions`/`trace` 等 omp 同源原生 kind） | **TS / TSX（Node 24）** | 不用写 Rust、不受 `ui.luau` 沙箱限制；天然支持 Tern 远程 pane 与 SSH |
| 原生 diff 内联 AI 批注与点击派修 | `window.luau` 调 `cx.git:annotate` | Tern 原生 Review / Git diff 视图 | Luau（`annotate.luau`）+ TS Core | 不自己画 diff 编辑器 |
| 个别强 Web 生态组件（如富文本批注编辑器、特殊可视化，按需） | pane 内 TSP `web` 节点或 `ui.embed` + `web.embed` | 系统 `WKWebView`（macOS） | TS 局部页面 | 不打包 Chromium；只放 pane，不放 sidebar |
| 手机/浏览器远程审批与任务提交（无 Tern 环境） | `packages/web-remote` + `clients/web` | 设备自带浏览器 | 原生 ES Module JS（无框架打包器） | 仅作远程访问端，不是桌面 Electron 壳 |

---

## 5. 插件 UI 自动化验证的实测陷阱（必须写进测试工具）

本机 Tern `1.0.6` 实测结论（已在 `plan/tasks/M2.json` 的 `M2-PLG-01` 落地）：

1. `tern plugin types DIR` 会在 `DIR` 下写 `tern.d.luau`（约 170KB），测试脚本应在**临时目录**调用并注入 `luau-lsp` definition 配置，避免污染 git 工作区。
   `luau-lsp` 配置官方形式（`docs/src/reference/api.md`）：
   - 被检代码使用**全局 `tern`**（不要 `require("tern")`——运行期 `require("tern")` 有效，但 `luau-lsp` 不解析它会报 unknown require）；
   - settings 里设 `"luau-lsp.platform.type": "standard"`, `"luau-lsp.sourcemap.enabled": false`, `"luau-lsp.types.definitionFiles": { "@tern": "tern.d.luau" }`；
   - `tern.d.luau` 同时声明 host 与 window 的 `tern`，**静态类型检查不会阻止 window 调 host-only 成员**（如 `tern.block.define`），因此我们的模块边界纪律（host/window/ui 三层目录不交叉 require）必须配合代码 review/静态扫描强制。
2. `tern plugin test DIR [SCENARIO...] [--out DIR]` 是官方无头插件测试器：**无窗口、无 daemon、不加载你机器上安装的插件**，虚拟时钟，自动跑亮/暗两套截图。
   - 场景参数 `SCENARIO` 传**绝对路径**最稳（实测相对路径报 `no scenario ... (not a file, directory or goldens name)`）。
   - `TERN_CONFIG_DIR` 指向临时目录；若场景含 `palette`/`key`/`run` 等交互命令，本机二进制要求设 `STENCIL_FIXTURE_ROOT=<tern源码>/app/tern`（内含 `goldens/`），纯 `shot` 场景不设也能跑。
   - **陷阱 A（退出码 0 假绿）**：插件运行期加载失败（例如 `BlockDef` 缺 `model` 报 `runtime error`）时，进程只打 `WARN tern_plugins: plugin failed to load` 并继续跑完 `shot`，**最终退出码仍是 0**！因此验证脚本必须额外扫描输出中不得出现 `plugin failed to load` / `runtime error:` / `WARN tern_plugins`。
   - **陷阱 B（命令域混淆）**：`dump` 是 `ctl` 控制命令，写进 scenario 会报 ``dump: a control command (ctl), not a scenario one`` 并退出 1。
   - **陷阱 C（断言目标错配）**：`plugins expect "<text>"` 只等待聚焦 pane 的 **terminal `main` surface 内容 / dock / native lens** 文本；对 `ui.luau` 渲染的 UI bundle 文本用它断言会等满 20 秒超时（实测 light/dark 各超时一次，退出码为 1）。UI bundle 的自动化断言应使用：`shot` 产出的 **`*.layout.json`（解析元素 `path`/`visible`/`rect` 断言关键节点存在且可见）** + scenario 内 `a11y click "<selector>"` 等无障碍动作触发交互后再 `shot` 对比；纯 Luau reducer/view-model 逻辑则在临时测试 `host.luau` `init` 里同步执行断言、失败 `error()`（配合陷阱 A 的 stderr 扫描可靠判失败），速度 <0.2s 且零虚拟时钟不确定性。
