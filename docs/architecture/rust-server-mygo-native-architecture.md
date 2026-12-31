# Workstation 现行架构总纲：纯 Rust workstation-server + MyGo 原生桌面 App（零 WebView）

> **历史归档（2026-12-30 起已被替换）**：本文记录的 MyGo（Go）桌面方案已由纯 Rust NSH（Native Shell `0.11.1`）桌面客户端替换并删除旧代码。现行实现请阅读 [`nsh-desktop-client-implementation.md`](nsh-desktop-client-implementation.md)。

> **生效日期**：2026-12-30  
> **地位**：**当前唯一生效的架构总纲**。此前基于 TypeScript `workstationd` / `packages/*` / `clients/web` / TSP 插件内重编排的文档均作为历史演进记录保留（各篇顶部已加替代说明），不再代表实现。  
> **历史代码基线**：旧 TS 全量代码封存于本地 git tag `archive/pre-rust-rewrite`（基线提交 `f5c5b41`），工作区中已**直接物理删除**，无任何 TS 过渡桥接层。

---

## 1. 三条硬约束（用户拍板，不可妥协）

1. **不用过渡，直接改，直接移除旧代码**：Server 核心直接以 Rust 从零实现为 `workstation-server`，删除 `apps/workstationd`、`apps/workstation-runner`、`apps/workstation`（TS 版）、`packages/`（36 个 TS 包）、`clients/web`、`test-e2e/`、根 `package.json`/`pnpm-lock.yaml`/`tsconfig.base.json`/`vitest.config.ts` 及旧 Node 构建/同步脚本。仓库运行时**零 TypeScript 依赖、零 Node 进程**，连仓库离线自验脚本也已改为 Python3（`clients/tern-plugin/scripts/verify.py`），构建与测试全流程同样**不需要 Node/npm**（已移除 `verify.mjs`、`package.json` 及旧 TS 期 `.mjs` 脚本）。
2. **Server 主力使用 Rust，UI 只负责调度与展示**：一个常驻后台 `workstation-server` 进程持有全部状态、任务闭环、Agent 子进程、数据库、锁与远程连接。**关掉任何 UI，后台任务照常执行**；重新打开 UI 即从 Server 恢复现场并实时同步。
3. **不允许嵌入 WebView**：桌面 App 100% 由 MyGo 原生 GPU `ui` 绘制（Metal/CoreAnimation 原生窗口与自绘控件），不内嵌 `WebView` / `WKWebView` / Chromium。代码中有静态扫描测试强制保证非测试 `.go` 文件不出现 `WebView`/`WKWebView` 符号。

---

## 2. 进程拓扑：一个大脑，三种平级客户端

```
                         ┌──────────────────────────────────────────────┐
                         │  workstation-server (Rust 常驻主进程, launchd 可托管)   │
                         │  ├─ SQLite (WAL) + artifacts/ 文件存储         │
                         │  ├─ Supervisor 自修复闭环 / 假设账本 / Gate     │
                         │  ├─ omp RPC v2 驱动 + 通用 ACP v1 驱动         │
                         │  ├─ 进程内安全内核 (cmd-guard/tree-hash/...)   │
                         │  ├─ 工作区隔离/目录池/互斥锁/设备租约           │
                         │  └─ Hub 广播 + 游标 fanout + scope 鉴权         │
                         └───────┬──────────────────┬──────────────┬────┘
                                 │                  │              │
                    UDS JSON-RPC │        UDS JSON-RPC│      UDS JSON-RPC
                   (或 WSS+TLS)  │       (透明字节管) │              │
            ┌────────────────────┴─┐  ┌──────────────┴───────┐  ┌───┴────────────────┐
            │ ① MyGo 原生桌面 App  │  │ ② Tern Luau 插件     │  │ ③ Rust `workstation` CLI    │
            │ apps/desktop (Go)    │  │ clients/tern-plugin  │  │ (native/.../bin/workstation)│
            │ 纯 GPU 原生绘制      │  │ 经原生 Rust 二进制   │  │ 脚本化 / 终端操作  │
            │ 零 WebView           │  │ `workstation-stdio-bridge`    │  └────────────────────┘
            └──────────────────────┘  │ + Tern 原生 ACP 聊天 │
                                      │ 直连 `workstation-server     │
                                      │  acp-stdio` (`workstation-omp`)│
                                      └──────────────────────┘
```

- **UDS（本地默认）**：Unix Domain Socket，路径默认 `~/.workstation/workstation.sock`（可通过 `--socket` 覆盖）。本地 UDS 连接视为本机全权操作者（`full=true`），免登录即可调用全部方法。
- **WSS / WS（远程/跨设备）**：可选 TCP/WebSocket 监听，仅显式传 `--wss-bind` 才开启。**非 loopback 必须同时具备 TLS 证书/私钥且 `remote_enabled=true`**，否则启动直接报错退出（fail-closed）。所有远程连接必须先通过 `auth.login`（token + Ed25519 DPoP 证明）鉴权，再按最小 scope 访问。
- **Tern 接入有两条互补路径**：
  1. **插件工作台入口（Mission Control）**：`clients/tern-plugin`（Luau）通过原生编译的 `workstation-stdio-bridge` 子进程（stdin/stdout NDJSON ↔ UDS 透明管道）与 `workstation-server` 通信。Luau 插件只做界面渲染与轻量交互状态，不含重型编排。
  2. **Tern 原生 ACP 聊天体验（`workstation-omp`）**：把 `workstation-server acp-stdio --socket <sock>` 注册为 Tern 自定义 ACP agent（`settings.json` 的 `agents.custom`，id 为 `workstation-omp`）。用户在 Tern 里 `tern acp workstation-omp` 即可用 Tern 原生聊天 UI（markdown、代码块、工具卡片、Tern 风格 diff 等）对话，底层任务仍托管在 `workstation-server` 中，与桌面 App、Luau 面板实时同步。

---

## 3. Rust Server 内部分层（`native/crates/workstation-server/`）

严格按「接入与传输 → 鉴权与作用域 → 编排与读模型 → 存储与事件 → 内核与外部驱动/系统」分层：

```
┌──────────────────────────────────────────────────────────────────────┐
│ 接入层: server.rs (UDS / WSS+TLS, NDJSON 会话, bridge.* 订阅扇出)      │
│         acp_stdio.rs (对外 ACP v1 stdio Server)  bridge.rs (原生桥)    │
├──────────────────────────────────────────────────────────────────────┤
│ 安全层: auth.rs (Ed25519 DPoP 验签, jti 防重放, TOTP step-up, IP 锁定) │
│         hub.rs (最小权限 scope 判定 has_scope)  policy.rs (策略裁决)    │
├──────────────────────────────────────────────────────────────────────┤
│ 应用层: supervisor.rs (任务闭环状态机, 插话仲裁, 门禁等待, 自修复)      │
│         read_model.rs (overview / mission / resources 读模型投影)      │
│         capsule.rs (跨 Harness 上下文胶囊与已证伪假设打包)             │
├──────────────────────────────────────────────────────────────────────┤
│ 领域/存储层: store.rs (Store::tx 事务提交后立即广播事件, DAO)          │
│              db.rs (独立 SQLite 线程, WAL, DDL/索引, 备份关闭)          │
│              hub.rs (进程内事件/推送/topic 广播总线)                    │
├──────────────────────────────────────────────────────────────────────┤
│ 工作流/移动: workflow.rs (声明式 DAG 多节点引擎, 并行子任务与门禁)     │
│              mobile.rs (iOS/Android 无头构建装机/UI断言/截图流水线)   │
├──────────────────────────────────────────────────────────────────────┤
│ 驱动与内核层:                                                        │
│  drivers.rs: omp RPC v2 (主力, 含 rpc_chunk base64 重组/协议协商)       │
│              + 通用 ACP v1 stdio client (连接外部 ACP agent)          │
│  verify.rs: 独立验收执行、进程组超时、保护文件快照还原、防作弊         │
│  workspace.rs + gitops.rs: worktree / 目录池 / in-place 隔离与 Diff    │
│  gitlab.rs: GitLab MR 查询、MR diff 展开为左右文本、创建 Draft MR      │
│  native/crates/cmd-guard, tree-hash, log-digest (同进程库直接调用)    │
└──────────────────────────────────────────────────────────────────────┘
```

### 关键设计原则

- **逻辑 / 数据 / UI 分离**：
  - UI（Go `views/*`、Luau `views/*`）只发起 RPC 与渲染读模型/事件，不直接读写 SQLite，不跑 Agent，不做任务调度。
  - `read_model.rs` 专门负责把多表聚合为 UI 友好的 `overview` / `mission` / `resources` 视图（带 15s 设备信息缓存，避免每次刷新都 fork `xcrun simctl` / `adb`）。
  - `store.rs` 是唯一的持久化写入入口，所有写操作走 `Store::tx` 事务，并在事务 `commit` **之后**通过 `hub.publish_event` 广播（保证订阅者收到事件时一定能从 SQLite 查到该事件）。
- **原 native sidecar 改为进程内库调用**：
  - 原 `workstation-native-worker` 二进制及 `cmd-guard-sidecar`、`tree-hash-sidecar`、`log-digest-sidecar` 三个 `src/bin/*` 已删除。
  - `workstation-server` 通过 crate 依赖直接调用 `workstation_cmd_guard::analyze`、`workstation_tree_hash::*`、`workstation_log_digest::*` 函数，零 IPC 序列化开销、零额外常驻子进程。语言分工减少了跨进程边界，符合性能与可维护性目标。
- **单写者 SQLite 线程模型**：
  - `Db` 在专属 OS 线程上持有单个 `rusqlite::Connection`，所有数据库操作通过 channel + oneshot 投递执行，进程内不会有多连接写冲突（`SQLITE_BUSY` 风险最小化）。
  - 慢查询/大事务不阻塞 Tokio 异步 worker 线程。

### 驱动分工

- **`omp-rpc`（默认主力，`driverKind: "omp-rpc"`）**：直接驱动 `omp` 二进制 `--mode rpc`。
  - 严格对齐 omp RPC v2 协议：启动等 `ready` → 发送 `negotiate_protocol`（协议版本 `2`）→ 处理 `rpc_chunk` base64 分片重组 → 发送 `prompt`（保留 `nativePromptId`）。
  - 回合判停：收到 `prompt_result` 且 `sessionSettled == true`，或收到 `session_settled` 后主动调用 `get_state` 确认 `isSettled && !hasPendingAsyncWork && !isStreaming` 后才算回合落定，避免在 omp 后台异步任务未收尾时误判完成。
  - 支持 `steer` / `follow_up` / `abort`；支持 `extension_ui_request`（权限/确认/选择/输入）→ 经策略裁决自动放行或开 Gate → 回传真实 omp option 字符串的 `extension_ui_response`。
- **通用 ACP v1 驱动（`driverKind: "acp"` / `"acp:<command line>"`）**：通过 stdio JSON-RPC 连接外部 ACP agent（如 `claude-code-acp`、`gemini --acp` 等）。
  - 处理 `session/request_permission`（映射到策略/Gate）与 `fs/read_text_file`、`fs/write_text_file`（宿主文件接口沙箱）。
  - 支持 `session/new`、`session/load`（带 `resume_thread_id` 恢复会话）与 `session/cancel`。
  - `driverKind` 形如 `acp:/path/to/agent --flag` 时，`acp:` 后的命令行字符串按空白拆分启动（因此路径中不要包含未转义空格，或把包装脚本放在无空格路径下）。也可通过 `driverCommand` 参数覆盖 omp 二进制命令用于测试/自定义。

---

## 4. MyGo 原生桌面 App 技术栈（`apps/desktop/`）

- **框架与版本**：`github.com/egoist/mygo v1.0.0-beta.18`（在 `go.mod` 中精确锁定 beta.18，本机 Go `1.27.4 darwin/arm64`）。
  - **为什么不用 `lobe-mygo`**：调研发现 `lobe-mygo` 最新发布版锁定在 `mygo v0.10.0`，其 `Context` 创建窗口、`ui.Element` 构造器签名与 `v1.0.0-beta.18` 不兼容，强行使用会产生大量类型不匹配或被迫降级 MyGo 主框架。
  - 因此直接使用 MyGo beta.18 **官方自带的原生组件包**，不引入第三方 UI 封装库：
    - 基础组件与布局：`ui.View`、`ui.Dynamic`（响应式结构重算）、`ui.Text`（闭包动态文本绑定）、`ui.Button`、`ui.TextInput`、`ui.ScrollView` 等。
    - Markdown 渲染：官方 `ui/markdown`（`markdown.View` / `markdown.Stream` 流式渲染）。
    - 代码 Diff 查看：官方 `ui/editor` 的 **`editor.DiffView`**（`editor.DiffState{Old: editor.NewBuffer(...), New: editor.NewBuffer(...), Layout: editor.DiffSplit | editor.DiffUnified}`）。`repo.diff` 与 `gitlab.getMrDiff` 直接返回每个文件的 `oldContent`/`newContent` 文本，原生 DiffView 直接消费，无需 HTML 渲染 diff。
    - 样式系统：官方 `style` 包（`s.Of`、`s.Background`、`s.TextColor`、`s.Radius`、`s.PaddingX` 等原子样式组合）。
    - 浮层/弹窗：统一封装在 `internal/theme/theme.go` 的 `Modal(open, width, build)`（基于官方 `ui.DialogBase`，直接给 `panel` 设置深色 `Card` 背景、14px 圆角、细边框与阴影，配合半透明压暗遮罩），避免默认面板与内层卡片嵌套成双框。
    - 全局深色主题：`theme.EnsureWindowTheme()` 在渲染根节点把 `ctx.SetTheme(...)` 设为与工作台一致的深色 `ui.Theme`（`Background=#0E131A`、`Surface=#141B24`、`Border=#202A37`、`Text=#ECEFF5`、`Accent=#3B7EF6`、`Dark=true`）。**这一步不可省略**：MyGo 的 `style.Palette.*` 令牌（默认按钮边框、Markdown `Text`、代码块 `LightDark` 语法色等）按窗口 Theme 解析，不设置会回退浅色主题导致白边框与 Markdown 黑字。
- **响应式与主线程模型**：
  - 状态容器在 `internal/store/store.go`：泛型信号 `Sig[T]` 基于 `ui.NewSignalFunc` 实现，用 `reflect.DeepEqual` 做相等性判断（解决 Go 切片 `[]T` 不可比较、默认 `Signal[T comparable]` 无法直接实例化的问题）。
  - 所有 RPC 调用（UDS JSON-RPC）在后台 goroutine 执行，结果通过 MyGo 官方 `ctx.Post`（测试中为 `capturedCtx.Post`）投递回 UI 主线程更新 Signal，**绝不在后台 goroutine 直接改 UI Signal 触发绘制**。
  - `internal/rpc/client.go`：长连接后台读循环 + `pending` map 匹配请求 id + 断线自动重连 + `CallTimeout` 超时控制。收到推送后 `store.scheduleRefresh` 做 **220ms 防抖合并**，避免 token 洪流导致 UI 高频整页刷新。
- **零 WebView 保证**：
  - App 全部界面由 MyGo 原生控件绘制；`cmd/desktop/main.go --self-test` 输出 `"zeroWebView": true`。
  - `internal/e2e/app_e2e_test.go` 包含静态源码扫描，非测试 `.go` 文件若出现 `WebView` 或 `WKWebView` 符号立即测试失败。
- **无窗口测试纪律**：
  - 使用 MyGo 官方 `ui.NewTester` 在**完全不创建 OS 窗口**的前提下挂载 `views.Shell` 执行真实点击、聚焦输入框、键盘输入中文文本、断言界面文本。
  - 绝不通过脚本操作用户的鼠标、键盘、窗口焦点或主动弹窗打扰用户。
- **导航与布局（任务第一维度主从工作台，`internal/views/`）**：
  - **左栏 `TaskSidebar`（`task_nav.go`，272px）**：品牌行与连接状态点、蓝色全宽「新建任务」按钮（打开模态 `NewTaskComposerDialog`，不占一级页面）、「全部任务看板」扁平入口、任务搜索框与 `全部/待批/活跃` 过滤 chips、按 `需要你处理 / 进行中 / 已完成 / 未通过` 分组的任务列表（行内显示状态图标、状态文案、项目目录名、活跃轮次，选中行左侧 2.5px 蓝色指示条）、底部一行 4 等分无边框工具坞（`资源`、`MR`、`代码`、`设置`）。
  - **右侧主区（`shell.go`）**：
    - `ActiveTab=="task"` 且有 `SelectedID` → **`TaskWorkspace`**（不包外层 ScrollView，各子页内部滚动）：任务头栏（标题、`StatusBadge`、Ghost 头栏操作按钮、meta chips、`SlimProgress` 四阶段细步条）→ **内联 Gate 审批横幅 `renderInlineGateBanner`**（读 `m.OpenGates`，位于子标签栏**之上**，在任何子标签下都能直接批准）→ 4 个 `UnderlineTab`：
      - `对话与插话`（`session.go`）：`context.events {taskId, limit:160, tail:true}` 拉取的最近事件时间线（目标卡、agent Markdown、工具单行、报错红卡、用户插话气泡、`task_done` 等）+ 常驻底部插话栏（`auto/steer/interrupt`）+ 右侧计划/契约/最近验收检查器；
      - `代码变更`（`task_tabs.go`）：工作区 Diff / 关联 MR Diff 切换、并排 / 统一、创建 Draft MR 弹窗，左文件列表 + 右侧全高原生 `editor.DiffView`；
      - `验证与截图`（`task_tabs.go`）：Core 独立验收记录 + 移动运行卡片 + 步骤断言 + 原生手机框位图预览 + 放大原图弹窗；
      - `计划与上下文`（`context_tab.go`）：假设账本与决策、工作流 DAG（可跳子任务）、Harness 胶囊预览（`context.preview`）与执行交接。
    - 其余 `ActiveTab`（`board` 任务看板、`pool` 资源与设备、`mr` 全局 GitLab MR、`code` 代码浏览、`settings` 连接与设置）→ 统一单标题头工具脚手架 + 内部 `ScrollView`（无双重标题）。

---

## 5. 语言分工与取舍结论

| 语言 | 负责范围 | 目录 | 为什么这样分工 |
|---|---|---|---|
| **Rust** | 常驻 Server、SQLite 存储、Supervisor 自修复闭环、omp RPC v2 与 ACP v1 驱动、Gate/Policy 策略、DPoP/TOTP 安全鉴权、GitLab/worktree/目录池互斥、进程内 native 安全内核、`workstation` CLI、`workstation-stdio-bridge` 原生桥、ACP stdio 服务端 | `native/crates/workstation-server`（及 `cmd-guard`、`tree-hash`、`log-digest`） | 性能高、内存安全（处理不可信 agent 输出与 shell 解析）、单二进制部署无运行时依赖、Tokio 并发处理多 agent/多客户端长连接 |
| **Go** | 仅桌面客户端：MyGo 原生 GPU UI、视图组件、客户端侧轻量 Store/Signal、UDS RPC 客户端与重连 | `apps/desktop` | MyGo 官方框架本身是 Go 生态；客户端无重业务编排，UI 状态与网络层薄、编译快（14.8MB 单二进制）、迭代快 |
| **Luau** | Tern 插件内的薄客户端界面与交互意图转发（通过原生 `workstation-stdio-bridge` 或直接调 Tern API） | `clients/tern-plugin` | Tern 插件宿主原生运行 Luau；插件只做展示层与打开 Tern 窗口/原生聊天等宿主能力调用，重逻辑全部下沉 Rust Server |
| **Python** | **仅测试夹具**：模拟 omp RPC v2 与 ACP v1 协议的假 agent 脚本（讲真实线协议，写真实文件制造验收失败/修复/篡改场景） | 测试代码内的内联脚本 | 离线确定性验证闭环逻辑、零付费模型调用、测试结束自动清理 |
| **Shell** | 一键离线自验（`scripts/verify.sh`）、本地安装（`scripts/install-local.sh`，由用户自行决定是否运行）、`.app` 打包（`apps/desktop/scripts/build-app.sh`） | `scripts/`、`apps/desktop/scripts/` | 串联 cargo / go / codesign / 离线测试工具链 |
| **已移除** | TypeScript / Node 运行时与 npm/pnpm 构建链 | 无（已删除） | 按用户拍板直接移除，消除双引擎心智负担与 Node 进程开销 |

---

## 6. 保留与未保留资产边界

- **保留未动**：
  - `plan/` 目录下历史 154 任务 DAG 基线 JSON 与 `scripts/plan`、`scripts/design`（作为历史规划档案保留，字节未改）。
  - `evals/` 评测数据集。
  - `docs/design/` 下此前生成的 HTML 流程图与界面设计稿（历史视觉参考）。
  - `clients/tern-plugin` 的 7 个 Luau 单测、smoke 与 `luau-lsp` typecheck 继续全绿。
- **清理**：
  - 删除了 `apps/workstation/dist` 等旧编译产物、`node_modules`。
  - `.gitignore` 已加入 `/native/target/`、`/dist/`、`.workbench-local/`、`node_modules/`，构建产物不会误提交。

---

## 7. 配套文档索引

- 线协议、订阅游标、RPC 方法与权限 scope 表：[`./protocol-and-rpc-contract.md`](./protocol-and-rpc-contract.md)
- SQLite 数据模型、索引与防巨型表硬措施：[`./data-model-and-storage-bloat-guard.md`](./data-model-and-storage-bloat-guard.md)
- Rust Super-agent 自主闭环状态机与自修复机制：[`./superagent-loop-in-rust.md`](./superagent-loop-in-rust.md)
- 远程安全模型、边界与本机安装/运行手册：[`./remote-security-and-macos-setup.md`](./remote-security-and-macos-setup.md)
- 本轮直接替换实施计划与验收记录：[`../plan/rust-mygo-direct-replacement-plan.md`](../plan/rust-mygo-direct-replacement-plan.md)


---

## 8. 本机当前运行状态（2026-12-30 已按方式 A 安装并实测）

在用户确认「自行决定方式并测试验证能力」后，已正式执行 `bash scripts/install-local.sh` 并完成了真机非弹窗验证：

- **后台常驻**：`launchd` 服务 `dev.workstation.server`（`RunAtLoad` + `KeepAlive` + `ThrottleInterval=5`）运行 release 版 `~/.workstation/bin/workstation-server`，socket 为 `~/.workstation/workstation.sock`（`0600`）。plist 注入了包含 Homebrew、Android SDK `platform-tools`/`emulator`、`~/.local/bin`、nvm 的 `PATH` 以及 `JAVA_HOME`（自动探测为 JDK 17）、`ANDROID_HOME`、`WORKSTATION_CORE_SOCKET`，保证后台环境下能找到 `omp`、`adb`、`xcodebuild`、`git`、`java` 等工具。
- **原生桌面 App**：已安装至 `~/Applications/Workstation.app`（双击即可连接默认 `~/.workstation/workstation.sock`；ad-hoc 签名验证通过，无 WebView）。新建任务表单已支持选择 `omp-rpc` / `ACP agent` 或输入自定义 ACP 命令（提交为 `driverKind = "acp:<命令>"`）。
- **Tern 集成（已生效）**：
  - 插件 `workstation` 已通过 `plugins/workstation.path` link 到本仓库，`tern plugin reload workstation` 热重载后 `status: "ready"`、`problems: []`。
  - `kv.json` 的 `localBridge` 指向 `~/.workstation/workstation.sock` 与 `~/.workstation/bin/workstation-stdio-bridge`。
  - `settings.json` 的 `agents.custom` 中 `workstation-omp` 已原地更新指向 `~/.workstation/bin/workstation-server acp-stdio --socket ~/.workstation/workstation.sock`，原有自定义 agent（`kimi-code`、`cursor`）完整保留（修改前均已时间戳备份到 `~/.workstation/backups/`）。
  - 在 Tern 命令面板中可用的命令：`Workstation: Open Attention Inbox`（打开 Mission Control 标签页）、`Workstation: Open Mission Warroom Tab (3-pane)`、`Workstation: Open Cockpit in New Tern Window`（新开独立 Tern 窗口）、`Workstation: Open Omni Composer`（快捷键 `ctrl+alt+space`）；状态栏也有 `Workstation` 挂件。


---

## 9. 全部剩余目标收口（2026-12-30 第三轮：移动闭环、DAG 引擎、MR/代码面板、远程客户端与 UI 重塑）

- **移动端一体化闭环**：新增 `mobile.rs`，在 Supervisor `verifying` 阶段接入 iOS（baguette + simctl）与 Android（adb + uiautomator）无头设备租约、构建、安装、启动、UI 操作/文本断言与 PNG 截图取证，失败证据回投自修复（`infra_busy` 转 `device_busy` Gate 不烧模型预算）。已在本机真实 iOS 模拟器与 `-no-window` Android 模拟器上实测通过（详见 [`./mobile-and-workflow-pipeline.md`](./mobile-and-workflow-pipeline.md)）。
- **声明式 DAG 工作流**：新增 `workflow.rs`，`mode: "workflow"` 真正进入多节点有向无环图执行器（Kahn 环检测、`maxParallel` 有界并发、子任务隔离租约、上游产出摘要注入、失败 Gate 支持 `retry_node`/`skip_node`/`abort`、父任务 `work_units` 进度投影）。
- **GitLab MR 与代码浏览**：后端新增 `gitlab.listProjects`（项目搜索）、`gitlab.getMr`、`gitlab.testConnection`、`gitlab.getConfig`、`gitlab.setConfig`（Token 写入 0700 私有目录的 0600 文件，永不进 SQLite 也不回显，且仅允许本机 UDS 写入）、`repo.tree` 与 `repo.file`（沙箱路径保护）。MyGo App 新增 **GitLab MR** 面板（项目搜索/状态筛选/MR 列表/原生 `DiffView` 展示 MR 变更/创建强制 `Draft:` 前缀 MR）和 **代码浏览** 面板（原生 `editor.View` 只读语法高亮 + 行号 + 自定义深色主题）。已对本地真实 HTTP 模拟 GitLab 服务器完成集成测试。
- **MyGo App 远程客户端**：`internal/rpc/wsclient.go` 基于纯 Go `coder/websocket` + `crypto/tls`（默认严格系统根证书校验、支持自定义 PEM CA）实现 WebSocket 长连接、`auth.login`（Ed25519 DPoP 证明，`jti` 每次随机，`htu` 绑定）鉴权后再置为在线、自动重连、心跳与 `StepUpAndRelogin`（TOTP 换 5 分钟提权 token 并在原连接重登更新 scope）。设备私钥存放在 `~/.workstation/desktop-dpop.key`（`0600`）。「连接与设置」页支持一键通过本机 UDS 临时连接签发绑定本机公钥的远程 Token、一键切换 UDS/WSS；远程审批高危 Gate 遇到 `step_up_required` 时自动弹出 TOTP 输入对话框并在提权后自动重试原操作。已用 Go 端到端测试连接真实 TLS `workstation-server` 验证通过。
- **UI 全面重塑与离屏像素审查**：按 `docs/design/mygo-native-ui-design-system.md` 建立设计系统（冷调墨蓝石板底色 + 唯一信号青绿强调色、发丝边框与层级圆角梯度、左对齐侧栏分组导航、KPI 指标条、驾驶舱四阶段步条 + 子标签 + 常驻插话栏；原生 `DiffView` 与 `editor.View` 应用自定义深色 `Theme` 及 `Width(Fill)/Height(Fill)` 尺寸）。使用 `ui.Tester.Image()`（纯 CPU 光栅化，不开窗口）渲染 10 张界面截图逐张审查并修复了非激活按钮回退白底、导航文字居中、徽章横向拉伸、编辑器尺寸塌缩等问题；`WORKSTATION_UI_PREVIEW_DIR` 环境变量可随时重生成审查图。
- **Schema 契约**：`workstation-server schema` / `contracts/workstation-server-schemas.json` 现导出 **20 个**核心类型（新增 `mobileStep`、`mobileVerifySpec`、`mobileRunResult`、`workflowNodeSpec`、`workflowSpec`）。


---

## 10. 关于仓库中少量 `.js` / `.mjs` 文件的精确说明与统计（2026-12-30 清理后）

为回应「代码量还是非常多的 JS」疑问做过一次全磁盘与全 Git 索引核查，发现并清理了两处非源码残留：

1. **磁盘未跟踪残留（已彻底清除）**：`packages/<子包>/node_modules/`（之前 `git rm` 删了跟踪源码但磁盘上留了 13MB 的 `node_modules` 目录）已物理删除；`.workbench-local/` 里 2.3GB 旧构建缓存与 `start-workstation.mjs` / `preview-ui.mjs` 等临时脚本已清理（仅保留 `luau-lsp` 工具二进制）。
2. **Git 跟踪的 `.mjs` 大幅减少**：
   - 将 Tern 插件离线测试器从 `verify.mjs`（688 行 Node 脚本）1:1 改写为纯 Python3 标准库的 `verify.py`，删除 `clients/tern-plugin/package.json` 与 `verify.mjs`。日常 `make test` / `scripts/verify.sh` **完全不调用 Node**。
   - 删除已不再使用、管理旧 TS 任务/设计稿/旧评测的 `scripts/plan/*.mjs`、`scripts/design/*.mjs`、`scripts/eval/*.mjs`（共 7 个 `.mjs` 文件、约 5,000 行）。`plan/` 历史基线 JSON、`docs/design` 静态 HTML 产物与 `evals/` 数据集内容字节未改。
3. **清理后仍然保留的 `.js` / `.mjs` 只有两类非产品资产**（已用 `.gitattributes` 标记 `linguist-vendored`，避免 GitHub 语言占比把测试语料和设计稿脚本算作产品代码）：
   - `evals/`：Super-agent 评测基准测试集——其中 `.js` 是故意注入 bug 的被测小 JS 工程（评测任务就是修这些 JS 工程），`.mjs`（`evals/v1/hidden-checks/`）是评测时调 Node 跑断言判题的脚本。它们是测试语料（testdata），绝不能改成 Rust（改了就不是测「修 JS 题」了），详见 `evals/README.md`。
   - `docs/design/assets/js/`：早期用户要求制作的 HTML 流程图与交互设计稿页面的浏览器本地脚本（10,779 行），属于离线静态设计文档，不进入任何产品进程，详见 `docs/design/README.md`。现行真实 UI 效果请以 `docs/design/ui-gallery.html` 为准。

---

## 11. 任务第一维度 UI 重塑与审查记录（2026-12-30 第二轮）

- **触发**：用户反馈上一版「按后端功能模块分侧栏（门禁列表、Diff、MR、移动…）像后台管理系统、偏丑」，要求以任务为第一维度、提升视觉精致度。
- **Rust 存储/RPC 支撑**：`store.rs` 新增 `recent_events(task_id, limit)`（`WHERE task_id=?1 ORDER BY seq DESC LIMIT ?2` 后反转正序）；`context.events` / `events.history` 支持 `tail: true`（配合 `taskId`）返回最近 N 条事件，供会话时间线一打开就是最新现场而不是最早 160 条。
- **Go 状态层**：新增 `internal/store/task_view.go`（`Store.TV`：搜索/过滤/时间线/`ChangesSource`/弹窗开关/`CtxSubTab`/`Capsule*` 信号与 `OpenComposer`、`SetDetailTab`、`LoadTaskTimeline`、`PreviewCapsule`）；`Store.SetTab` 支持 `task/board/pool/mr/code/settings`（兼容旧 `detail/overview/attention` 重定向），`SelectTask` / 发起成功统一进入 `task + session`。
- **视觉根因与像素级修复**（全部经 `ui.Tester` 离屏 PNG 逐张审查确认）：
  1. **浅色 Palette 串色**：修复前未调用 `SetTheme`，导致 `Palette.Border` 渲染出白色按钮描边、`markdown.DefaultTheme` 的 `Palette.Text` 把正文渲染成近黑不可见、`ui.Dialog` 默认面板与内层固定宽 Column 叠成白底套娃。修复后 `EnsureWindowTheme` 注入深色 `ui.Theme`，并在 `buildMarkdownTheme` 显式写死 `Text/Strong/Muted/Code` 等颜色。
  2. **按钮样式收敛**：头栏操作改用无边框 `BtnGhost`（去掉原先 `查看 Diff`/`切 Harness` 随当前子标签轮流变蓝的干扰），新增 `BtnGhostDanger` 仅用于「取消」；`Pill` / `SmallIconBtn` 改无边框 chip；选中任务行用 `#18253A` 蓝调底 + 左侧 2.5px Accent 竖条。
  3. **模态框统一**：5 个弹窗全部改用 `theme.Modal`（`ui.DialogBase` + 深色 `panel` 直样式），新建任务选项按「模式 / 隔离 / 档位 / 驱动 / 移动验证」带标签分行。
  4. **语义准确的时间线**：对齐 `supervisor.rs` 真实事件类型（`agent_message`、`tool_started`、`tool_finished`、`verification_completed`、`gate_opened`、`prompt_submitted`、`prompt_sent`、`task_done` 等）；工具参数优先提取 `command`/`path` 等字段而非裸 JSON，错误事件渲染红色警示卡。
- **无窗口自动化验证（零付费模型调用）**：
  - `TestMyGoAppEndToEndAgainstRealRustServer`：假 omp `lie_then_fix` 两轮自修复至 `done` → `tail=true` 拉到含 `42` 的真实 `agent_message` → 任务内 `假设账本` 与真实 `context.preview` 胶囊预览 → 切 `代码变更` 加载真实 Diff 文件 → 底部插话 `steer` 送达 → 底部工具坞 `资源` 与侧栏任务行往返导航 → 零 WebView 静态扫描。
  - `TestTaskInlineGateBannerEndToEnd`：假 omp `git push origin main` 权限请求在 A2 下开 Gate 并阻塞 → 会话页显示内联横幅 → 切到 `代码变更` 子标签横幅仍置顶可见 → 在 `代码变更` 页直接点击批准 → omp 收到 `extension_ui_response` 并完成任务到 `done`。
  - 全量 `bash scripts/verify.sh` 输出 `ALL_OFFLINE_VERIFICATION_PASSED`。

---

## 12. 桌面 App 易崩溃（Go panic exit 2）根因与根治记录（2026-12-30）

### 现象与证据链

用户反馈桌面 App「很容易 crash」。排查确认这不是原生 Metal 崩溃，而是 **Go 运行期 panic / fatal error 以退出码 2 退出**：

1. **无 `.ips` 崩溃报告**：`~/Library/Logs/DiagnosticReports/` 无 `Workstation` 文件，因为 Go `panic` / `fatal error` 直接调用 `exit(2)`，不产生硬件信号崩溃报告；且由 `open` 启动的 GUI 应用 stderr 被丢弃。
2. **launchd 退出码铁证**：统一系统日志中 `runningboardd` 记录 `termination reported by launchd (0, 0, 512)`，`512 >> 8 = 2`，正是 Go panic 退出码。
3. **死亡时间点**：统一日志显示进程 `IMKClient` / `CursorUIViewService` / `inputanalyticsd` 连接刚激活（用户点击输入框并打字后约 170ms）即退出。
4. **MyGo 自身运行期警告**：用终端启动同一 `.app` 二进制捕获 stderr，立即看到 MyGo 明确告警：
   `mygo: ... reads a signal on a goroutine: signals belong to the main thread, and the app may panic later, anywhere in MyGo`（定位到 `store.go` 的 `scheduleRefresh` 与 `RefreshOverview` 调用链）。
5. **`go test -race`**：直接报出 `reactive.(*Signal).Get` / `Signal.Set` / `reactive.changed` 的数据竞争。

### 根因

MyGo 的响应式依赖图（包级 `rt` 状态、观察者链表、`changed()` 同步触发的 `flush()`）**不是线程安全的，只能在主 UI 线程访问**。旧代码同时违反了这一点：

- **`main.go` 漏接 `SetPoster` 且启动顺序错误**：`main.go` 在创建窗口前直接调 `st.BindClient` + `st.RefreshOverview()`，从未调用 `SetPoster`；`Store` 默认 poster 是 `func(f){ f() }`（在当前调用 goroutine 上直接执行）。于是所有后台 RPC 回调 goroutine、推送 reader 回调、定时器回调一调 `s.onUI` 就在后台线程直接执行 `Signal.Set` → `changed()` → 若不在批处理中则**在后台 goroutine 同步执行 `flush()` 跑 UI 视图重建**。当用户正在输入框打字（主线程高频 `track()`/`Get()`/`Set()` 与视图遍历）时，两个线程并发读写同一棵未加锁的依赖链表与引擎 map → `concurrent map read and map write` 或视图状态 panic → 退出码 2。
  - **为什么此前 E2E 全绿却测不出来**：旧 E2E 手动调了 `st.SetPoster(capturedCtx.Post)` 把回调都串行到了测试线程，掩盖了 `main.go` 没接线的 bug；而 `ui.NewTester` 下 `windowsMain` 为空，MyGo 运行期的跨 goroutine 检查器也不启用。
- **定时器/推送回调裸调 `.Get()`**：`scheduleRefresh`（`time.AfterFunc` 定时器 goroutine）、`handlePush`（RPC reader goroutine）、`RefreshLedger` / `mobile.refreshSoonAfterMobile` 的 goroutine 内直接读 `s.SelectedID.Get()`，`track()` 会触碰全局 `rt` 追踪指针。
- **视图漏包 `ui.Dynamic` 的一次性读取**：官方 `uivet` 静态检查报出 32 处问题。除线程问题外，还有多处在 `Children` / `Modal` view body（只运行一次）里直接 `.Get()` 导致 UI 不刷新：截图放大弹窗的位图加载完后不显示、`LaunchBusy`/`DraftBusy`/`StepUpBusy` 加载文案不变、MR Diff 切文件/切布局不更新、底部工具坞选中高亮不变等。

### 修复措施

1. **统一生产与测试挂载入口 `internal/app.Mount`**（`apps/desktop/internal/app/root.go`）：
   - `main.go` 和 `app_e2e_test.go` 共用同一 `Mount` 函数，测试不再走与生产不同的手动接线。
   - 严格顺序：先 `st.SetPoster(uic.Post)` → 再 `uic.Post(startOnce)` 把 `BindClient` 与初始设置推到主线程事件回调里执行（既保证 `poster` 先于一切 RPC 回调就绪，又满足 MyGo「禁止在组件 body 内写 Signal」的运行时规则）。
2. **消除所有后台线程信号访问**：`handlePush`、`scheduleRefresh`（拆出仅 UI 线程执行的 `scheduleRefreshNow`，`AfterFunc` 回调体内重新 `s.onUI`）、`RefreshLedger`、`SetTab`、`LoadDiffFor`、`OpenDiffForTask`、`refreshSoonAfterMobile` 中的所有 Signal `.Get()`/`.Set()` 与定时器字段读写全部收进 `s.onUI` 闭包；后台 goroutine 只做纯 RPC 网络请求与局部变量计算。
3. **视图层清零 `uivet` 问题**：外层 `ui.Dynamic` 内的信号值提升为局部变量供内层 `Children` 使用；弹窗内随异步任务变化的按钮状态、截图位图、代码选中态单独用 `ui.Dynamic` 绑定（输入框本身不包进 `Dynamic`，避免打字时重建丢焦点）；`EnsureWindowTheme` 用 `ui.Untrack` 读取当前 Theme。最终 `uivet` **0 问题**。
4. **纯单测 poster 对齐**：`store_test.go` 使用排队式 `uiPump`，由测试 goroutine 在 `waitUntil` 中排空，与生产主线程模型一致，`go test -race` 零竞争。

### 永久自动化防线与实测结果

- **仓库内置 `tools/uivet`**：独立 `go.mod`（模块名 `github.com/egoist/mygo/cmd/uivet-runner` 以满足 Go `internal/` 可见性规则，不污染 `apps/desktop/go.mod`），直接调用 MyGo 官方 `internal/uivet.Check`。
- **`scripts/verify.sh` 与 `Makefile test`** 第 3 阶段现强制执行：`uivet` 0 问题检查 + `go vet` + `go test -race -count=1 ./...`。
- **回归守卫测试**：
  - `internal/e2e/wiring_guard_test.go`：静态断言 `main.go` 必须通过 `app.Mount` 启动 `BindClient`、`app.Mount` 必须先 `SetPoster` 再投递 `startOnce`、禁止 inline poster。
  - `TestInteractiveTypingDuringPushStorm`：假 omp 模拟 320 条 `text_delta` 流式 delta + 32 对 `tool_execution_start/end` + 验收事件风暴期间，测试连续聚焦输入框打中文、切 4 个子标签、开关新建任务弹窗，在 `-race` 下验证无竞争、UI 完整、`tail` 时间线包含真实工具与 Agent 消息。
- **真实 Metal 窗口浸泡（非 `NewTester`）实测**：
  - 正式 release `.app` 二进制连隔离 `workstation-server` + 假 omp，跑 450 delta/任务 × 2 并行任务 + 40 条 `steer` 插话 RPC + 每 50ms 一次 CLI `overview` 轮询共 22 秒：**进程存活、stderr 0 字节（0 条 MyGo 警告、0 panic）、两个任务均独立验收通过到 `done`**。
  - `CGO_ENABLED=1 go build -race` 编译的**真实 Metal 窗口二进制**开启 `GORACE=halt_on_error=1`，跑 3 轮流式任务 + 45 条插话 + 每 30ms 一次 CLI 轮询共 16 秒：**进程存活、stderr 0 字节、零数据竞争**。

---

## 13. 原生一体化标题栏、magpie 动效调研与 CrychicUI 接入（2026-12-30）

### magpie 的 UI 技术栈核实（给用户的确凿答案）

用户问及 `https://github.com/yetone/magpie` 是否使用 MyGo、以及它的丝滑动画。核查结果：

- **magpie 的桌面 UI 不是 MyGo，而是 Wails v3 + 系统 WebView（macOS 为 WebKit）的 HTML/CSS 界面**（其终端 TUI 另用 `bubbletea`）。三处证据：
  1. `magpie/go.mod`（核查版本 `v0.1.8049`）直接依赖 `github.com/wailsapp/wails/v3 v3.0.0-beta.24`，`internal/gui/app.go` import `wails/v3/pkg/application`；全仓库 `.go` 代码无任何 `egoist/mygo` 引用。
  2. 本机 `/Applications/magpie.app`（`0.1.7926`）二进制 `otool -L` 链接 `/System/Library/Frameworks/WebKit.framework`。
  3. 二进制符号表包含 `github.com/wailsapp/wails/v3/internal/assetserver/webview...`。
- **它动画丝滑的原因**：HTML/CSS transition 由 WebKit 合成器线程跑插值与光栅化，不重跑业务组件树；其 `internal/gui/glide.go` 用 `cubic-bezier` 曲线同步原生窗口高度变化，保证窗口边缘与内部 CSS 动画同步。其窗口为 `Frameless: true`（完全自绘标题栏）。
- **我们把它的动效配方搬到 MyGo 原生 GPU（零 WebView）**：
  - 从其打包前端 CSS 中统计出的核心曲线与时长（`internal/gui/assets`）：
    - `cubic-bezier(.23, 1, .32, 1)`（出现 **72 次**，expo-out 主曲线）与 `cubic-bezier(.22, 1, .36, 1)`（**19 次**）；
    - 颜色/背景 hover **120–150ms**（`background .12s, color .12s`、`background-color .15s`）、透明度过渡 **150–180ms**、位移/缩放入场 **200–220ms**。
  - 落地在 `apps/desktop/internal/theme/motion.go`：`EaseExpoOut`、`EaseSoftOut`（`ui.CubicBezier`）与 `AnimFast`/`AnimHover`/`AnimEnter`/`AnimFade`，映射为 MyGo 原生 `ui.Transition` 与弹簧参数（`ui.Snappy`、`ui.Smooth`）。
  - **为什么原生 MyGo 动画同样高效**：`ui.Transition` 文档明确保证 *"A running transition paints, and lays out only for Size, but never runs a binding or a component, and the window draws frames only while one moves"*——动画帧只插值绘制属性并在有运动时请求帧，完全不重跑 Go binding 或组件树，等价于 CSS 合成器线程的工作方式。

### 第三方 MyGo 组件库调研与选择性接入（CrychicUI）

实测各主流候选库对 `mygo v1.0.0-beta.18` 的版本兼容性（读其发布 `go.mod` + 临时模块真实编译与 `ui.Tester` 离屏渲染）：

| 库 | `go.mod` 声明的 mygo | 结论 |
|---|---|---|
| `lobe-mygo`（含 `main` 最新伪版本 `v0.0.0-20261204...`） | `v0.10.0` | 不兼容（旧 v0.x API） |
| `shadcn-ui-mygo v1.0.1` | `v0.11.1` | 不兼容（旧 v0.x API） |
| `smallnest/uix v0.2.3` | `v0.4.5` | 不兼容（过旧 v0.4 API） |
| `oneo-me/onevra` | 未声明 mygo | 不采用（依赖未声明完整） |
| `CrychicUI v1.1.1` | `v1.0.0-beta.15`（MVS 取我们的 `beta.18`） | **实测在 `beta.18` 下编译与离屏渲染通过，选择性接入** |

接入方式（保证可维护性与解耦）：

- **适配层隔离**：新增 `apps/desktop/internal/components`（`components.go`），所有第三方组件调用收口在该包内，视图层不直接 import CrychicUI；配色由 MyGo `Palette` 令牌驱动，自动贴合工作台深色 Token。
- **音效彻底关闭**：`components.init()` 调用 `sound.SetEnabled(false)`。核查 `sound.emit` 源码确认：`enabled=false` 时仅写入有界内存 ring buffer 并打一条默认被抑制的 `slog.Debug`，**直接 `return`，不合成 PCM、不触碰音频设备、不启动音频 goroutine、不输出 stderr**。
- **接入的组件**：`agent.ToolCall`（工具调用弹簧高度展开/收起、chevron 180° 旋转、运行旋转图标/成功/失败状态标记）、`agent.Plan`（计划轨道颜色 `ui.Transition{Colors:true, ui.Smooth}` 过渡、阶梯入场）；按钮与门禁/Toast 结合自研组件或 `Palette` 定制。

### 原生一体化标题栏与交互升级

- **隐藏系统标题条、保留原生窗口控制**：`WindowOptions.TitleBarStyle = mygo.TitleBarHiddenInset`，`TrafficLightPosition = &mygo.Point{X: 14, Y: 14}`。保留 macOS 原生窗口阴影、圆角、四边缩放、原生红绿灯按钮。
- **自定义 46px 顶栏 `internal/views/titlebar.go`**（`UnifiedTitleBar`）：
  - 用 `ctx.TitleBar()` 的 `Left` 动态计算左侧占位，精准避开原生红绿灯（全屏时 `Left=0` 自动收回占位）；
  - 顶栏整体 `.DragWindow()`（空白处按住拖动窗口、双击缩放，内部按钮自动吃自己的点击）；
  - 左侧：侧栏开关（`panel-left` 矢量图标，`⌘B` 快捷键，宽度通过 `ui.Transition{Width: true}` 260ms 平滑收展，外层 `Overflow(Clip)` 包裹固定宽 272 的内层避免挤压变形）；中间：面包屑（`Workstation › 当前任务标题` + 实时 `StatusBadge` 或工具页名）；右侧：`快速发起`（`⌘K` 打开 Omni 弹窗）与连接状态点。
- **去掉工具页双重标题头**：`board`/`pool`/`mr`/`code`/`settings` 的标题统一由一体化顶栏面包屑承担，内容区直接进入面板，省出约 70px 垂直空间。
- **Tab 与分段控件（无桥接副作用的原生实现）**：`TaskTabs`（子标签下划线）和 `SlidingPills`（分段滑块）直接使用 `ui.Button` + `ui.Show` + **`ui.Transition{Match: sharedMark, Animation: ui.Snappy}`**（MyGo 原生 matchedGeometryEffect），下划线/滑块以弹簧从旧位置滑向新位置；文字颜色通过 `s.TextColor(func() s.Color {...})` 闭包绑定在同一节点上插值过渡。直接操作 ID 信号（`DetailTab`、`CtxSubTab`、`TaskFilter`、`PoolSubTab`），**不使用会产生初始化副作用的双信号桥**。
- **弹窗与时间线动画**：
  - `theme.Modal`（全部 5 个模态框）：backdrop `Opacity` 淡入/淡出（110ms 退场），面板 `Snappy` 弹簧从 `Scale(0.96), Y(14), Opacity(0)` 入场，130ms `EaseIn` 退场；Esc 与点击遮罩关闭原生生效。
  - `TaskWorkspace` 子标签内容：`TabPaneMotion` 交叉淡入淡出（210ms 入 / 120ms 出），只过渡绘层。
  - 任务列表与时间线：使用 `ui.For` 按键保活（任务 `t.ID`、时间线事件 `Seq`），配 `Transition.Position` 让行平滑滑位；时间线新消息/工具卡单独播 `Enter` 上浮淡入，**不重刷旧行、不跳动滚动位置**。工具开始/结束按 `toolCallId` 配对，卡片状态从旋转执行中平滑变为成功/失败；失败工具默认展开。
- **原生 Toast 反馈**：根节点挂 `ui.ToastViewport(nil)`，通过 `ui.Watch(st.Notice.Get, ...)` 把 `Store` 通知送入 MyGo 官方通知栈（3.4s 自动关闭、错误 5.2s、悬停暂停计时、Esc 关闭、最多 3 条堆叠）；`buildWindowTheme` 显式设置 `Inverse=#1E2C40` / `InverseText=#EEF3FC` 使 Toast 为深蓝灰高亮卡片而非白底；首次挂载不弹启动 Toast。

### 动画真实性的自动化验证（不靠「代码里写了 Transition」就当动画生效）

新增 `internal/e2e/motion_test.go`（全部在 `go test -race` 下运行）：
- 注意 MyGo `ui.Tester` 默认会关闭/跳变部分过渡，测试显式调用 `tst.SetReduceMotion(false)` 并按 `16ms` 虚拟时钟逐帧调用 `tst.Frame()` 采样。
- 对屏幕真实像素做连续帧差统计（排除 ±8 抗锯齿灰度噪声）与结束静止阈值判定，严格验证：
  1. 子标签下划线窄条在切换时存在 **≥5 个连续运动的帧间过渡**（非瞬移）且最终完全静止，同时面板过渡连续 **≥8 帧** 变化；
  2. `⌘B` 侧栏收展宽度曲线连续多帧插值且收敛，并且主区左对齐的「任务目标」文本 `X` 确实左移超过 200px（主区真实变宽）；
  3. `⌘K` 弹窗弹簧入场多帧插值收敛，`Esc` 正常关闭；
  4. CrychicUI `ToolCard` 点击展开高度动画多帧插值收敛且展开区可见。

同时将接线与并发门禁保持在 `scripts/verify.sh`：`uivet` 0 问题 + `go vet` + `go test -race ./...` 全量通过。

- **产物体积与许可说明**：接入 CrychicUI `agent`/`button`/`feedback`（含其图标库）后，Go 侧 `.app` 可执行文件约 **20MB**（此前约 15MB）；`otool -L` 仅链接 `libSystem`/`libresolv`/`CoreFoundation`/`Security`，**完全不链接 WebKit/WebView**。CrychicUI 为 MIT 许可（图标为 Lucide 图标集），其 LICENSE 与第三方声明随 Go module 分发，不引入运行时外部依赖进程。
