<p align="left">
  <img src="docs/design/brand/logo-mark-on-tile.svg" width="56" height="56" alt="Workstation Logo" />
</p>

# Workstation — 个人 AI Super-agent 开发工作台

> **品牌与标识命名约定**：所有产品标识统一使用完整词 **`workstation` / `Workstation` / `WORKSTATION`**，不使用 `wb` 或 `ws` 品牌缩写。具体为：App `Workstation.app`；CLI 与可执行文件 `workstation` / `workstation-server` / `workstation-stdio-bridge`（安装于 `~/.workstation/bin/`）；Cargo package 统一为 `workstation-*`（桌面 App 为 `workstation-desktop`，桌面核心库为 `workstation-desktop-core`）；RPC 方法前缀 `workstation.*`；URL scheme `workstation://`；Bundle ID `dev.workstation.superagent`；launchd Label `dev.workstation.server`；数据目录 `~/.workstation`（socket `workstation.sock`、默认数据库 `workstation-server.db`）；环境变量前缀 `WORKSTATION_*`（如 `WORKSTATION_CORE_SOCKET`、`WORKSTATION_HOME`）；引擎标识 `rust-workstation-server`；启动哨兵 `WORKSTATION_SERVER_READY`；token 前缀 `workstation_`；Tern 插件 id `workstation`、自定义 agent id `workstation-omp`、Lua host op 前缀 `workstation.*`；契约 schema 文件 `contracts/workstation-server-schemas.json`。
> 保留不动的非品牌名称：标准 WebSocket 协议 URL `ws://` / `wss://`、WebSocket 票据字段 `ws_ticket*`、npm 历史依赖名 `ws` / `@types/ws`、代码内既有的非品牌局部变量（如 `ws_url`），以及本机仓库根目录 `/Users/tbd/Git/Other/Workbench`、GitHub 仓库名 `Workbench` 和 gitignored 工具缓存目录 `.workbench-local/`。
> 运行 `bash scripts/install-local.sh` 会自动迁移旧安装：注销并备份旧 launchd `dev.workbench.server`、将 `~/.workbench` 数据无覆盖合并迁入 `~/.workstation`、清理旧 `wb*` / `ws*` 旧二进制与陈旧 socket、迁移 Tern `plugin-data/workbench` 与 `wb-omp` / `ws-omp` agent 引用到 `workstation-omp`、unlink 旧插件 `workbench` 并 link 新插件 `workstation`、清理旧 `~/Applications/Workbench.app` 并安装 `Workstation.app`。

## 核心特性

- **一个常驻大脑，多种平级界面**：任务闭环在后台 Rust 进程 `workstation-server` 中运行。关闭桌面 App 或 Tern，任务照常推进；重新打开任意客户端立即恢复现场并实时同步。
- **100% Rust 纯原生桌面 App（零 WebView / 零 QuickJS）**：`apps/desktop` 使用 [Native Shell (NSH)](https://github.com/longbridge/nsh)（精确锁定 `=0.11.1`，`default-features = false` 按需裁剪）原生 AppKit/CoreText 渲染。生产依赖树零 `quickjs`/`nsh-js`，二进制不链接 `WebKit` / `JavaScriptCore`（`verify.sh` 自动强制断言）。
- **原生标题栏与物理动效**：`TitleBarStyle::Hidden` 保留 macOS 原生红绿灯并由 `title_bar()` 自动测量避让、全屏切换平滑跟随；按钮/卡片过渡曲线与 `Motion` 预设（如 `FadeInUp`/`ZoomIn`）在 UI 线程原生播放，引擎繁忙也不卡顿；自动遵循系统减少动态效果设置。
- **「经纬织梭 W」品牌与七套主题色系统（3 款白肤 + 4 款暗肤）**：全新自绘 `.icns` 图标同时接入 `.app` 包与运行时 Dock。主题色上**主行动色与门禁色严格解耦**——默认冰川青蓝主色（`#38BDF8` 配深海墨字）负责操作，琥珀金专职门禁拍板，青玉绿专职独立验收；内置**白肤 3 款（瓷白冰川蓝 / 暖玉青碧 / 霜白曜石）+ 暗肤 4 款（冰川青蓝 / 曜石月白 / 熔岩暖铜 / 星云紫晶）共 7 套完整色板**：白肤通过 `Appearance::Light` 同步切换原生窗口红绿灯与浅色 Diff/Markdown；点标题栏「●●● 主题」按钮或设置页即可实时切换并自动记忆（`~/.workstation/desktop-theme`）。工作台头部带**四阶段自主闭环轨道**（方案设计 → 编码实现 → 独立验证 → 交付发布实时着色）。
- **任务第一维度（Task-First）界面**：左栏为可搜索/筛选的任务列表（待审批门禁优先排序 + 一键聚焦横幅、等宽通栏分段筛选，接入 `bridge.subscribe`/`live.subscribe` 实时推送，跨客户端改动毫秒级同步）；右栏为选中任务工作台——**Gate 审批横幅在全部 5 个子标签之上置顶可直接批准**（支持 `actionDigest`/`expectedRevision` 防重放与远程 TOTP 提权重试）；子标签聚合「会话与执行流（流式 `TextView` Markdown + 工具折叠卡 + 常驻插话栏）」「代码改动 Diff（原生 `DiffView`）」「移动端验证」「计划与上下文（Plan / 假设与决策 / DAG / 验收记录 / 跨 Harness 胶囊）」以及「内嵌终端」。
- **原生重型组件与独立多窗口**：内置 `DiffView`（Split/Unified 与单文件/全量 Patch 原地切换不 remount、`DiffViewApi` 展开/折叠）、原生 `Editor`（50+ 语言语法高亮代码浏览）、`Terminal` + 真 `forkpty` 交互式 Shell（支持 Ctrl-C / 清屏 / 重启 Shell），并支持声明式多窗口弹出独立 Diff 审阅窗、独立终端窗、任务看板窗。新建任务 / `⌘K` 快速派发 / Draft MR / 截图放大为窗口内覆盖层，ESC 快捷关闭。
- **扩展面板齐全**：目录池导入与互斥租约（适配 `FutuClient1..N` 多目录并行模式）、iOS/Android 模拟器无头启停与移动验证截图查看/放大、GitLab MR 列表/搜索/Diff/强制 Draft MR、连接与设置面板（本机 UDS 与远程 WSS+TLS+DPoP 切换、一键签发绑定本机公钥的 Token、自定义 CA 路径、显式 TLS 跳过开关、FPS 性能面板）。
- **Super-agent 自主闭环（默认 `autonomy` + `A2`）**：发送目标后自动探测/执行验收命令，独立验证 agent 产出（不信任 agent 自报），失败证据自修复回投，受保护测试/验收脚本被篡改时字节级还原并判违规，语义停滞自动熔断开 Gate 请求人工换方向。
- **iOS / Android 一体化移动验证（已在真机模拟器验证）**：`mobile.rs` 自动租用未启动模拟器并无头启动（绝不干扰你正在用的设备、绝不弹 Simulator 窗口），执行 xcodebuild/gradlew 构建、安装、启动与点击/输入/文本断言，截图落盘为原生证据，失败自动带证据回投自修复。也支持 `mode: "workflow"` 多节点 DAG 工作流引擎（有界并行子任务、上游摘要注入、失败节点 Gate）。
- **扩展面板齐全**：原生语法高亮代码浏览器、本地工作区 Diff（原生 `editor.DiffView`）、GitLab MR 面板（项目搜索、MR 列表、原生 DiffView 看 MR Diff、创建强制 `Draft:` MR 且绝不自动合并）、设备与移动截图证据查看器、连接与设置面板（App 端 WSS+TLS+DPoP 远程客户端、一键签发绑定本机公钥的 Token、TOTP 提权弹窗自动重试、GitLab Token 0600 文件安全存储）。
- **多 Harness 支持 + 上下文胶囊**：主力走 `omp` RPC v2 驱动（`omp-rpc`），同时支持任意 ACP v1 stdio agent（`acp-v1` / `acp:<cmd>`）；跨 Harness 切换时生成包含「已证伪方案（禁止重走）」的上下文胶囊无缝交接。
- **多工作区策略与互斥**：支持单仓 `worktree`、多本地目录池 `pool`（适配 `FutuClient1..N` 由根壳仓拉取子仓的管理模式）、原地 `in-place`（写者租约互斥）与自动识别 `auto`；模拟器/设备租约避免并发抢同一台模拟器。
- **安全第一**：
  - 默认只监听本机 Unix Domain Socket（`0600` 权限，目录 `0700`）。远程 WS/WSS 默认关闭；非 loopback 必须 TLS 证书 + 显式远程启用，否则拒绝启动（fail-closed）。
  - 远程连接强制 `auth.login`（Ed25519 DPoP 签名绑定 token、SQLite `jti` 防重放、`iat` 窗口、IP 失败限速锁定）。
  - `gate.resolve` 带 `actionDigest`/`expectedRevision` TOCTOU 校验；远程审批 high/critical 门禁必须 TOTP `auth.stepUp` 获取 5 分钟提权 token。
  - 只创建 GitLab **Draft MR**，故意不提供任何自动合并接口；策略层拦截 `gh pr merge` / `rm -rf` / `git push --force` 等高危命令。
- **防巨型数据库表**：流式 token 只在内存广播不落库；大日志落盘 `artifacts/` 文件、DB 只存路径与 `log-digest` 指纹；严格键集游标分页（配 `(task_id, seq)` 等复合索引）；每 30 秒有界分批清理超上限事件（默认每任务保留最近 2 万条事件，每小批 DELETE ≤500 行）。

## 目录结构

```
native/                  Rust workspace（Clean 分层 + 进程内安全内核）
  crates/workstation-domain/          纯领域模型、工作流规约与 MVI Reducer（零 IO / 零 SQLite / 零 NSH）
  crates/workstation-protocol/        RPC 契约 DTO、JSON Schema 与错误类型
  crates/workstation-application/     应用服务接口与 Port（仓储/驱动/时钟/ID 生成抽象）
  crates/workstation-infrastructure/  SQLite 持久化、git worktree/目录池与外部 Port 实现
  crates/workstation-server/          常驻 Server、Supervisor 闭环、DAG 引擎、移动流水线、omp RPC v2 / ACP v1 驱动、远程安全，以及 CLI `workstation` 与原生桥 `workstation-stdio-bridge`
  crates/cmd-guard/                   package `workstation-cmd-guard`：Shell 命令风险静态分析内核
  crates/tree-hash/                   package `workstation-tree-hash`：Git tree OID 计算（与 git write-tree 对齐）
  crates/log-digest/                  package `workstation-log-digest`：流式大日志根因签名与上下文压缩
apps/desktop/            NSH 纯 Rust 原生桌面 App（package `workstation-desktop`，NSH 0.11.1，零 WebView / 零 QuickJS）
  crates/workstation-desktop-core/  桌面纯 MVI Reducer / 状态映射核心（无 UI 框架依赖）
  scripts/               build-app.sh（打包 dist/desktop/Workstation.app）、verify-e2e.sh（离屏像素 E2E）、demo_fixture.py（演示/测试数据）
clients/tern-plugin/     Tern Luau 薄插件（经原生 workstation-stdio-bridge 连 workstation-server，保留原生 UI 与窗口联动）
contracts/               workstation-server schema 导出的 JSON Schema 契约（workstation-server-schemas.json）
scripts/verify.sh        7 阶段全离线一键自验（不碰屏幕、不调付费模型、不改用户配置）
scripts/run-demo.sh      一键启动带丰富演示任务的隔离 Server + NSH Workstation.app（--stop 清理）
scripts/verify-live-mobile.sh 真机无头移动流水线验证（真实编译 iOS .app 与 Android APK 并在无窗口设备跑点击断言截图）
scripts/install-local.sh 用户手动安装脚本（装 release 二进制、.app、launchd 常驻、Tern 配置）
.githooks/pre-commit     版本化 Git pre-commit 钩子（仅检查暂存区的 Rust/Shell/Python 变更）
AGENTS.md                贡献者与 Coding Agent 本地校验、钩子及 CI 对齐指南
docs/                    全部设计与实施文档（现行文档见下）
```

## 快速自验（离线、安全、零外部副作用）

需要本机装有：Rust toolchain（cargo/rustc，1.99+）、`python3`（仅用于 Luau 测试包装器与 Schema JSON 校验，**构建与测试均不需要 Node/npm**）；插件测试需要 macOS 上的 Tern 二进制（默认 `/Applications/Tern.app/Contents/MacOS/tern` 或 `tern` 在 PATH），可选 `luau-lsp`（放入 `.workbench-local/tools/luau-lsp/luau-lsp` 或 PATH）。

```bash
# 首次克隆后安装版本化 Git pre-commit 钩子（配置 core.hooksPath=.githooks）
make install-hooks

# 快速格式化与离线静态检查（覆盖 native/、apps/desktop/ 以及全部 .sh/.py 脚本）
make fmt
make lint

# 完整 7 阶段离线自验
make verify
# 等价于：bash scripts/verify.sh
```

面向贡献者与 Coding Agent 的仓库布局、本地快捷命令及与 `.github/workflows/ci.yml` 一一对应的本地校验步骤，请参见 [`AGENTS.md`](AGENTS.md)。

通过时最后一行输出：`ALL_OFFLINE_VERIFICATION_PASSED`。它会自动跑完：

1. Rust `workstation-server`、`workstation`、`workstation-stdio-bridge` 构建与全 workspace 测试（含真实 SQLite WAL、git worktree、假 omp RPC v2、假 ACP stdio 集成测试、动态 DAG 规划器与 `workflow.mutate` 原子/CAS/幂等测试、真实二进制 `SIGKILL` 崩溃恢复测试与 UTF-8 边界回归单测）。
2. NSH 桌面客户端纯度门禁（`cargo tree` 零 `quickjs`/`nsh-js`、源码零 `web_view(` 调用）与全部 `cargo test`（单元测试、纯 Rust `Headless` UI 交互测试、实时推送订阅与流式增量集成测试、真 PTY 终端测试、UDS 断线重连测试、真实 TLS WSS+DPoP+Scope+TOTP 提权安全集成测试）。
3. `dist/desktop/Workstation.app` 打包、`codesign --verify`、`otool -L` 确认无 `WebKit`/`JavaScriptCore` 链接，以及 `.app` 二进制 `--self-test`（不弹窗自检连 Server）。
4. `workstation` CLI 通过 UDS 做 `doctor` / `launch` / `overview` 冒烟测试，并刷新 `contracts/workstation-server-schemas.json`。
5. Tern Luau 插件 7 个单测、`smoke` 与 `typecheck`。

此外，`bash apps/desktop/scripts/verify-e2e.sh` 会在真实 AppKit 离屏宿主上跑 **11 个平台测试场景**（`App.test.tsx` 1 + 主 E2E 7 + 主题预设 2 + 动态工作流 DAG 1）并产出 **21 张主像素截图 + 12 张主题截图**（首次需用 `apps/desktop/scripts/setup-nsh-cli.sh` 准备隔离的 NSH 0.11.1 CLI，不覆盖全局 `nsh`）。

## 如何运行工作台

### 1. 长期使用（当前已在方式 A 安装并就绪）

当前机器已按推荐的方式 A 安装完成；如需重装或升级二进制，重新运行 `bash scripts/install-local.sh` 即可。当前已就绪的组件：
- 后台常驻 Rust Server（launchd 服务 `dev.workstation.server`）：`~/.workstation/bin/workstation-server`，socket 位于 `~/.workstation/workstation.sock`（开机自启、崩溃自动拉起）。
- **升级生效提示**：本仓库代码更新后，需运行一次 `make install-local`（会重装二进制、重启后台 launchd `workstation-server` 并同步 `.app`）让新 RPC（如 `workflow.mutate` / `workflow.getGraph`）与启动恢复逻辑在常驻后台进程生效。未重启旧后台前，桌面 App 的 DAG 页会自动降级为只读展示并给出明确提示，不会报错或崩溃。
- 原生桌面 App：`~/Applications/Workstation.app`（**双击即可打开**并连上后台）。
- Tern 插件已热重载并 `ready`：在 Tern 命令面板执行 `Workstation: Open Attention Inbox`（打开 Mission Control）或 `Workstation: Open Cockpit in New Tern Window`（新开独立窗口），快捷键 `ctrl+alt+space` 打开 Omni。
- Tern 原生 ACP 聊天：运行 `/Applications/Tern.app/Contents/MacOS/tern acp workstation-omp`，或在 Tern 的 agent 选择器中选择 `Workstation (Rust Server native bridge)`。

完整细节与卸载步骤见 [`docs/architecture/remote-security-and-macos-setup.md`](docs/architecture/remote-security-and-macos-setup.md)。

### 2. 临时手动跑（不修改任何系统或 Tern 配置）

```bash
cargo build --manifest-path native/Cargo.toml -p workstation-server --bins
mkdir -p /tmp/workstation-demo-home
./native/target/debug/workstation-server serve --home /tmp/workstation-demo-home --socket /tmp/workstation-demo-home/workstation.sock &
# 等 stderr 出现 WORKSTATION_SERVER_READY 后，构建并打开 App 指向该 socket：
bash apps/desktop/scripts/build-app.sh
./dist/desktop/Workstation.app/Contents/MacOS/Workstation --server-socket /tmp/workstation-demo-home/workstation.sock
```

### 3. 命令行操作（Rust `workstation` CLI）

```bash
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock doctor
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock launch --goal "修复 result 使其等于 42 并通过验收" --cwd /path/to/repo --isolation worktree --autonomy A3
# 动态工作流 DAG 在线编辑（先查看图版本与节点，再增/删/重跑）：
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow show --task <taskId>
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow add --task <taskId> --node sec_scan --kind command --command "./scripts/sec-scan.sh" --after impl
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow retry --task <taskId> --node verify --downstream
# 模板库与整图原子应用（Workflow Studio 对应能力）：
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow templates
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock launch --goal "实现导出功能" --mode workflow --tpl wft-builtin-delivery
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow apply --task <taskId> --file graph.json
cargo run --manifest-path native/Cargo.toml -p workstation-server --bin workstation -- --socket ~/.workstation/workstation.sock workflow validate --file graph.json --cwd /path/to/repo
```

### 3.5 动态工作流 DAG（在线增删改、重跑与子门禁裁决）

1. **桌面端（NSH 原生）**：选中任意工作流任务 → 顶部「计划与上下文」→「工作流 DAG」子标签：
   - 右上角 `+ 添加节点`：填写标题、类型（命令验证 / 智能体实现）、命令或 Goal，点击依赖 chip 选择前置节点（或一键「接在末端之后」「并行起点」），保存后单事务写入并立即唤醒调度。
   - 每张节点卡支持 `编辑`（`pending`/`failed`/`done` 等可编辑态，已完成节点修改需勾选「保存后立即重跑」）、`重跑`（仅重跑该节点，保留其它已完成节点）、`移除`（弹窗实时预览 `bypass` 下游接线影响后确认，软删除保留历史审计）、运行中节点的 `插话纠偏`。
   - 顶部「并发上限」可在线调整 `maxParallel`；图版本号 `图 vN` 实时显示。若两个窗口同时编辑同一工作流，`expectedGraphVersion` 乐观锁（CAS）会拒绝后到的过期写并提示版本冲突、保留你的草稿，确认后再次保存即可。
   - 子任务预算/权限门禁会直接出现在父任务顶部 `子任务门禁` 区域，无需跳进子任务即可裁决；`verify_required`（无验收命令）门禁可在卡片备注框填入验收命令后点「补充命令后重验」，或显式确认「接受未验证交付」。
2. **CLI**：使用上面的 `workstation workflow show / add / remove / retry / parallel`（支持 `--ver <expectedGraphVersion>` 做 CAS）。
3. **RPC**：`workflow.getGraph`（`local:read`，返回合并拓扑与运行态的 `nodes`、`graphVersion`、`layers`、`maxParallel`）与 `workflow.mutate`（`task:submit`，批量 `ops` 单事务提交、幂等键去重、版本 CAS，返回 `rewiredEdges`/`warnings`/`parentShouldRun`）。


### 3.6 工作流编排工坊（Workflow Studio：可视化画布、模板库、草稿与不可变版本）

在原有 DAG 在线增删改之上，提供完整的「设计蓝图 → 自动保存草稿 → 预检 → 发布版本 → 实例化运行 → 在线改图继续跑 → 版本回溯」闭环。

1. **入口（NSH 纯 Rust 桌面客户端）**：
   - 左侧底部「工具与资源 → **工作流编排**」打开全宽 **Workflow Studio**（自动收起全局任务侧栏腾出画布宽度，也可一键切回任务）；
   - 任务「计划与上下文 → 工作流 DAG」页新增 **「打开编排画布」**（载入当前任务图到实例编排模式）与 **「存为模板」**（把当前任务图另存为可复用模板）；
   - 新建任务弹窗选 **「工作流 DAG」** 模式时可直接选择模板蓝图，或点击 **「在编排工坊设计 DAG →」**；
   - Studio 工具栏 **「独立窗口」** 或侧栏「独立窗口 → 编排」可把编排面板开成独立原生窗口（与主窗口共享同一 Store 实时同步）。
2. **三栏画布编辑面板**：
   - **左栏**：快速添加四类节点（智能体 / 命令验证 / 移动端验收 / 审批门禁），模板库（搜索、分类筛选、6 个内置只读基准模板、另存副本、归档）与「积木片段」（故障修复闭环、并行双路扇出、交付确认放行组，一键插入预连线子图）。支持点击添加或拖拽组件入画布。
   - **中间原生画布**：CoreGraphics 原生绘制的点阵网格、贝塞尔状态色连线（已完成路径绿线、门禁依赖琥珀虚线）与箭头、连接预览虚线；卡片可拖动（12px 网格吸附、Shift 自由移动、防重叠落点与自动平移露出）、跨层连线自动绕行走廊不穿过中间卡片；点击右侧圆点发起连线（**自动防自环/防循环依赖/防重复**并提示原因）、点击连线选中后删除（按钮或 Delete/Backspace 键）；支持滚轮平移、⌘/Ctrl+滚轮缩放、自动排版、适应画布、MiniMap 跳转与 **撤销/重做（`⌘Z` / `⌘⇧Z`，50 步）**。
   - **右栏 Inspector**：`属性`（按类型展示 goal/command/移动端参数/审批说明、自动重试 `autoRetry`、失败策略 `onFailure`、超时、cwd、依赖 chips、保护路径、实例运行态与子门禁提示及立即重跑/取消）、`预检`（errors/warnings/hints 分级报告 + 拓扑与关键路径统计 + 点击定位问题节点）、`历史`（本地与线上/已发布 Diff、历史版本对比/载入/回滚）。
3. **保存数据与版本模型（防巨表）**：
   - **草稿 Draft**：已有用户模板编辑后约 1.2s 自动防抖调 `workflow.saveDraft`（`expectedUpdatedAt` CAS 防多窗口互踩，严格单调时间戳），只改 `draft_json` 不动已发布版本，也不影响运行任务；重开自动恢复草稿。内置模板只读，修改后保存自动走「另存为我的模板」。
   - **发布版本 Release**：显式「发布版本」通过预检后生成不可变 `v(N+1)` 快照，清空草稿，`expectedHeadVersion` CAS 防重复发版；每模板**最多保留最近 50 版**。「回滚」永远以历史拓扑生成新版本，历史只追加不改写。
   - **实例图版本**：实例每次有效变更在 `workflow_graph_versions` 写快照（**每任务最多 100 版**）并支持幂等键去重（幂等命中先于 CAS 检查直接回放）；**画布布局/拖动单独走 `workflow.saveLayout`**，不递增 `graph_version`、不重排任务列表；完全无变化的 no-op `applySpec` 也不增版本。
4. **节点执行语义升级**：`kind` 支持 `agent` / `command` / `mobile` / `gate`（审批门禁，批准/知情跳过/驳回，不阻塞无关并行分支）；`autoRetry` 失败先自动重试免人工；`onFailure` 支持 `gate`（默认）/`skip`/`fail`（硬失败直接落 `failed` + `task_failed`）；`{{goal}}` 等模板变量运行时插值；子 Agent 自动继承父工作流总目标上下文。
5. **CLI 对应命令**：`workstation workflow templates`、`template-get`、`template-create`、`template-publish`、`apply --task T --file spec.json [--no-start]`、`validate --file spec.json [--template]`、`history`、`rollback --task T --version N`（`launch` 支持 `--tpl <templateId>` 与 `--version` 模板版本号）。

### 4. 重跑真机移动验证 / 生成 UI 审查截图

```bash
make verify-live-mobile
# 生成真实 AppKit 离屏像素截图画廊（11 个平台测试场景 + 35 张主 PNG + 12 张主题 PNG，输出目录可指定）：
bash apps/desktop/scripts/verify-e2e.sh /tmp/workstation-nsh-gallery
# 或直接打开带丰富演示任务的 App 体验：
bash scripts/run-demo.sh
```

## 文档索引

- **现行桌面实现文档（NSH 纯 Rust 客户端）**：[nsh-desktop-client-implementation.md](docs/architecture/nsh-desktop-client-implementation.md)
- **移动流水线与 DAG 工作流**：[mobile-and-workflow-pipeline.md](docs/architecture/mobile-and-workflow-pipeline.md)
- **动态工作流 DAG 与核心链路审查核销**：[dynamic-workflow-design.md](docs/architecture/dynamic-workflow-design.md) · [core-chain-and-workflow-audit.md（含逐项修复核销表）](docs/qa/core-chain-and-workflow-audit.md)
- **工作流编排工坊（Workflow Studio）**：[架构与存储/防巨表/RPC/UX 设计文档](docs/architecture/workflow-orchestration-studio-design.md) · [HTML 设计稿与可交互画布原型](docs/design/workflow-studio-design.html)（`?selftest=1` 自检） · [原型预览 PNG](docs/design/workflow-studio-prototype-preview.png)
- **分层架构与数据交互（UI / 逻辑 / 数据严格分离，Phase 0–3 已实现）**：[Clean 四层 + MVI Reducer + merge3 + 强类型契约设计与落地核销文档](docs/architecture/layered-architecture-and-data-flow-design.md) · [交互式设计稿与竞态/合并模拟器 HTML](docs/design/layered-architecture-data-flow.html)（`?selftest=1` 自检） · [预览 PNG](docs/design/layered-architecture-preview.png)
- **NSH 真实运行截图画廊**：[docs/screenshots/nsh/gallery.html](docs/screenshots/nsh/gallery.html)（37 张主图 + 12 张主题图，含多窗口弹窗归属隔离 36/37 实拍） · [七套主题色原生实像素画廊（含 3 款白肤）](docs/screenshots/nsh/themes/index.html)
- **现行品牌 / UI / 交互设计交付（v2）**：[高保真 UI 设计稿 HTML](docs/design/workstation-v2-ui-design.html) · [可点击交互稿 HTML](docs/design/workstation-v2-interactive.html) · [设计与交互规范](docs/design/workstation-v2-design-system.md) · [设计稿 PNG 预览](docs/design/ui-previews-v2/)
- **协议与 RPC 契约**：[protocol-and-rpc-contract.md](docs/architecture/protocol-and-rpc-contract.md)
- **数据模型与防巨表**：[data-model-and-storage-bloat-guard.md](docs/architecture/data-model-and-storage-bloat-guard.md)
- **架构与分层守护脚本**：[scripts/architecture-guard.sh](scripts/architecture-guard.sh)（已接入 `scripts/verify.sh`、`Makefile test` 与 CI；共享 `workstation-domain` / `workstation-protocol` / `workstation-application` / `workstation-infrastructure` 与桌面 `workstation-desktop-core` 纯 Rust 内核）
- **GPUI 与 NSH 桌面 UI 选型评估（含本机编译与测试实测数据）**：[ui-framework-gpui-nsh-evaluation.md](docs/architecture/ui-framework-gpui-nsh-evaluation.md)
- **Super-agent 自主闭环**：[superagent-loop-in-rust.md](docs/architecture/superagent-loop-in-rust.md)
- **远程安全与本机安装手册**：[remote-security-and-macos-setup.md](docs/architecture/remote-security-and-macos-setup.md)
- **历史方案归档（MyGo 已替换为 NSH）**：[rust-server-mygo-native-architecture.md](docs/architecture/rust-server-mygo-native-architecture.md) · [mygo-vs-nsh-longterm-analysis.md](docs/architecture/mygo-vs-nsh-longterm-analysis.md) · [GPUI 评估](docs/architecture/ui-framework-gpui-nsh-evaluation.md)

## 关于语言与仓库中残留的少量 JS 文件说明

- **产品代码语言**：后端 `native/` 与桌面 App `apps/desktop` **均为 100% Rust**；`clients/tern-plugin` 是 Tern 插件沙箱的 Luau 薄客户端（Tern 只支持 Luau 插件）。仓库内没有任何 Go 代码，也没有 Web 前端。
- **仓库里的少量 `.test.tsx` 是什么？** 共 5 个测试驱动脚本：`apps/desktop/App.test.tsx` 以及 `apps/desktop/e2e/` 下的 `workstation_e2e.test.tsx`、`theme_presets.test.tsx`、`workflow_dynamic_e2e.test.tsx`、`workflow_studio_e2e.test.tsx`。它们是 NSH 官方测试器（`nsh test --target macos --headless`）的**测试驱动脚本**（只写模拟点击/输入/截图步骤），只被测试 CLI 在测试时读取，**不会被打进 `.app`，也不会在产品进程运行**；产品二进制零 JavaScript 引擎、零 JS 代码。
- **仓库里为什么还有少量 `.js` / `.mjs`？** 全部只剩两类非产品资产，已在 `.gitattributes` 标记 `linguist-vendored`：
  1. `evals/`：Super-agent 评测基准数据集里故意带 bug 的 JS 被测小工程（`src/index.js`）与评测判分脚本（`hidden-checks/*.mjs`），相当于测试语料（详见 `evals/README.md`），不编译也不进入运行时。
  2. `docs/design/assets/js/`：早期 HTML 流程图与静态设计稿页面用的浏览器脚本（详见 `docs/design/README.md`），属于本地静态文档，不参与任何产品功能。现行 NSH 桌面 UI 实拍请看 `docs/screenshots/nsh/gallery.html`。
- 原 `scripts/` 下早期 TS 计划的 `.mjs` 生成/审计脚本已删除；`plan/` 历史任务 JSON 数据保持原样只读归档。
