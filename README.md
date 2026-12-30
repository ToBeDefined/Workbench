# Workbench — 个人 AI Super-agent 开发工作台

> **架构形态（2026-12-30 起生效）**：**纯 Rust 常驻 `wb-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄插件共用同一后端**。
> 旧的 TypeScript `workbenchd` / `packages` / Web 前端代码已直接移除；历史 TS 基线封存在本地 git tag `archive/pre-rust-rewrite` 中。
> 现行架构总纲：[`docs/architecture/rust-server-mygo-native-architecture.md`](docs/architecture/rust-server-mygo-native-architecture.md)。

> **当前分支 `feat/nsh-desktop` 专用说明**：本分支在保留 `apps/desktop`（MyGo 版，未改动其 UI）的同时，新增了 **`apps/desktop-nsh` —— 纯 Rust Native Shell（NSH `0.11.1`）原生桌面工作台**（零 WebView、零 QuickJS），用于与 MyGo 版并排对比。两版可打包为独立 `.app` 同时运行并连同一个 `wb-server`：
>
> - 一键并排对比（连你的真实任务或隔离演示数据）：`./scripts/compare-clients.sh`（真实 `~/.workbench/wb.sock`）或 `./scripts/compare-clients.sh --demo`（自修复+门禁+Swift/Kotlin Diff 演示环境）
> - NSH 版一键全量自验（含真实 TLS WSS+DPoP+TOTP 安全测试、Headless UI 测试与离屏像素 E2E）：`bash apps/desktop-nsh/scripts/verify-e2e.sh`
> - 打包 NSH 版 App：`bash apps/desktop-nsh/scripts/build-app.sh`（输出 `dist/nsh-desktop/Workbench-NSH.app`）
> - 实现细节、踩坑记录与对比评分表：[`docs/architecture/nsh-desktop-client-implementation.md`](docs/architecture/nsh-desktop-client-implementation.md)，真实像素截图画廊：[`docs/screenshots/nsh/`](docs/screenshots/nsh/)

## 核心特性

- **一个常驻大脑，多种平级界面**：任务闭环在后台 Rust 进程 `wb-server` 中运行。关闭桌面 App 或 Tern，任务照常推进；重新打开任意客户端立即恢复现场并实时同步。
- **零 WebView 原生桌面体验**：`apps/desktop` 使用 [MyGo](https://github.com/egoist/mygo)（锁定 `v1.0.0-beta.18`）GPU 原生 `ui`、`ui/markdown` 流式渲染与官方 `ui/editor` `DiffView` 代码差异查看；原生 `.app` 单二进制约 15MB。静态扫描测试强制保证无 `WebView` 代码。
- **原生一体化标题栏与丝滑动效（零 WebView）**：窗口使用 `TitleBarHiddenInset` 隐藏系统标题白条但保留 macOS 原生红绿灯、窗口阴影/圆角/缩放边；自绘 46px 顶栏支持拖动、双击缩放、任务面包屑与状态徽章、`⌘K` 快速发起、`⌘B` 弹簧收展侧栏。动效参数提取自 magpie 的 CSS 曲线（`cubic-bezier(.23,1,.32,1)` / `(.22,1,.36,1)`），用 MyGo 原生 `ui.Transition`（只重绘不重跑组件绑定）、弹簧物理与 `Match` 几何滑动实现：下划线/分段滑块滑行、弹窗弹簧出入场、子标签交叉淡入、时间线新消息增量入场、按钮按压回弹、官方深色 `ToastViewport` 通知。接入经实测兼容 `mygo v1.0.0-beta.18` 的 **CrychicUI**（`agent.ToolCall` 弹簧折叠卡、`agent.Plan` 轨道动画等），统一经 `internal/components` 适配层隔离并全局静音音效。
- **任务第一维度（Task-First）界面**：左栏只放按「需要你处理 / 进行中 / 已完成 / 未通过」分组的任务列表（支持搜索与过滤），右栏是选中任务的专属工作台——**内联 Gate 审批横幅**在所有子标签之上置顶可直接批准；任务内 4 个子标签聚合「对话与插话（实时事件时间线 + 常驻底部插话栏）」「代码变更（工作区 / MR Diff 与创建 Draft MR）」「验证与截图（独立验收 + 模拟器原生截图）」「计划与上下文（假设账本 / 工作流 DAG / Harness 胶囊预览与交接）」。新建任务为模态弹窗；目录池、全局 MR、代码浏览、设置收在侧栏底部工具坞。详见 [`docs/design/task-first-ui-design.md`](docs/design/task-first-ui-design.md) 与真实渲染画廊 [`docs/design/ui-gallery.html`](docs/design/ui-gallery.html)。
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
native/                  Rust workspace
  crates/wb-server/      常驻 Server、Supervisor 闭环、DAG 引擎(workflow.rs)、移动流水线(mobile.rs)、omp RPC v2 / ACP v1 驱动、存储、远程安全、CLI、原生桥
  crates/cmd-guard/      Shell 命令风险静态分析内核（进程内库调用）
  crates/tree-hash/      Git tree OID 计算（与 git write-tree 对齐）
  crates/log-digest/     流式大日志根因签名与上下文压缩
apps/desktop/            MyGo 纯原生桌面 App（Go，零 WebView）
clients/tern-plugin/     Tern Luau 薄插件（经原生 wb-stdio-bridge 连 wb-server，保留原生 UI 与窗口联动）
contracts/               wb-server schema 导出的 JSON Schema 契约
scripts/verify.sh        6 阶段全离线一键自验（不碰屏幕、不调付费模型、不改用户配置）
scripts/verify-live-mobile.sh 真机无头移动流水线验证（真实编译 iOS .app 与 Android APK 并在无窗口设备跑点击断言截图）
scripts/install-local.sh 用户手动安装脚本（装 release 二进制、.app、launchd 常驻、Tern 配置）
docs/                    全部设计与实施文档（现行文档见下）
```

## 快速自验（离线、安全、零外部副作用）

需要本机装有：Rust toolchain（cargo/rustc）、Go（1.27+）、`python3`（仅用于 Luau 测试包装器与 Schema JSON 校验，**构建与测试均不需要 Node/npm**）；插件测试需要 macOS 上的 Tern 二进制（默认 `/Applications/Tern.app/Contents/MacOS/tern` 或 `tern` 在 PATH），可选 `luau-lsp`（放入 `.workbench-local/tools/luau-lsp/luau-lsp` 或 PATH）。

```bash
make verify
# 等价于：bash scripts/verify.sh
```

通过时最后一行输出：`ALL_OFFLINE_VERIFICATION_PASSED`。它会自动跑完：

1. Rust `wb-server`、`wb`、`wb-stdio-bridge` 构建与全 workspace 测试（含真实 SQLite WAL、git worktree、假 omp RPC v2 与假 ACP stdio 集成测试）。
2. MyGo 官方 `uivet` 静态检查（0 问题）+ Go `go vet` + `go test -race` 全量测试（单元测试 + `ui.NewTester` **无窗口**端到端测试，挂载与正式 App 共用的 `app.Mount` 连接真实 `wb-server`：跑通模态发起、两轮自修复、最近事件时间线、跨子标签置顶 Gate 横幅批准、任务内插话、代码 Diff、上下文胶囊预览，以及「高频流式推送风暴中连续打字、切标签、开关弹窗」零数据竞争压力测试，以及逐帧像素差验证动画真实多帧插值与收敛的测试）。
3. `Workbench.app` 打包、`codesign --verify`、以及 `.app` 二进制 `--self-test`（不弹窗自检连 Server）。
4. `wb` CLI 通过 UDS 做 `doctor` / `launch` / `overview` 冒烟测试，并刷新 `contracts/wb-server-schemas.json`。
5. Tern Luau 插件 7 个单测、`smoke` 与 `typecheck`。

## 如何运行工作台

### 1. 长期使用（当前已在方式 A 安装并就绪）

当前机器已按推荐的方式 A 安装完成；如需重装或升级二进制，重新运行 `bash scripts/install-local.sh` 即可。当前已就绪的组件：
- 后台常驻 Rust Server（launchd 服务 `dev.workbench.server`）：`~/.workbench/bin/wb-server`，socket 位于 `~/.workbench/wb.sock`（开机自启、崩溃自动拉起）。
- 原生桌面 App：`~/Applications/Workbench.app`（**双击即可打开**并连上后台）。
- Tern 插件已热重载并 `ready`：在 Tern 命令面板执行 `Workbench: Open Attention Inbox`（打开 Mission Control）或 `Workbench: Open Cockpit in New Tern Window`（新开独立窗口），快捷键 `ctrl+alt+space` 打开 Omni。
- Tern 原生 ACP 聊天：运行 `/Applications/Tern.app/Contents/MacOS/tern acp wb-omp`，或在 Tern 的 agent 选择器中选择 `Workbench (Rust Server native bridge)`。

完整细节与卸载步骤见 [`docs/architecture/remote-security-and-macos-setup.md`](docs/architecture/remote-security-and-macos-setup.md)。

### 2. 临时手动跑（不修改任何系统或 Tern 配置）

```bash
cargo build --manifest-path native/Cargo.toml -p wb-server --bins
mkdir -p /tmp/wb-demo-home
./native/target/debug/wb-server serve --home /tmp/wb-demo-home --socket /tmp/wb-demo-home/wb.sock &
# 等 stderr 出现 WB_SERVER_READY 后，构建并打开 App 指向该 socket：
bash apps/desktop/scripts/build-app.sh
./dist/mygo-desktop/Workbench.app/Contents/MacOS/Workbench --server-socket /tmp/wb-demo-home/wb.sock
```

### 3. 命令行操作（Rust `wb` CLI）

```bash
cargo run --manifest-path native/Cargo.toml -p wb-server --bin wb -- --socket ~/.workbench/wb.sock doctor
cargo run --manifest-path native/Cargo.toml -p wb-server --bin wb -- --socket ~/.workbench/wb.sock launch --goal "修复 result 使其等于 42 并通过验收" --cwd /path/to/repo
```

### 4. 重跑真机移动验证 / 生成 UI 审查截图

```bash
make verify-live-mobile
# 仅在指定目录输出离屏 UI PNG（全程 ui.Tester 无窗口 CPU 渲染）：
(cd apps/desktop && WB_UI_PREVIEW_DIR=/tmp/wb-ui-shots go test -count=1 ./internal/e2e -run TestRenderOffscreenPreviews)
```

## 文档索引

- **现行总纲**：[Rust wb-server + MyGo 原生架构](docs/architecture/rust-server-mygo-native-architecture.md)
- **移动流水线与 DAG 工作流**：[mobile-and-workflow-pipeline.md](docs/architecture/mobile-and-workflow-pipeline.md)
- **任务第一维度 UI 规范与真实截图画廊**：[task-first-ui-design.md](docs/design/task-first-ui-design.md) · [ui-gallery.html](docs/design/ui-gallery.html)
- **协议与 RPC 契约**：[protocol-and-rpc-contract.md](docs/architecture/protocol-and-rpc-contract.md)
- **数据模型与防巨表**：[data-model-and-storage-bloat-guard.md](docs/architecture/data-model-and-storage-bloat-guard.md)
- **GPUI 与 NSH 桌面 UI 选型评估（含本机编译与测试实测数据）**：[ui-framework-gpui-nsh-evaluation.md](docs/architecture/ui-framework-gpui-nsh-evaluation.md)
- **MyGo 与 NSH 长期路线深度对比（含 NSH UI 效果、动画与离屏自验专题）**：[mygo-vs-nsh-longterm-analysis.md](docs/architecture/mygo-vs-nsh-longterm-analysis.md)
- **NSH 桌面工作台完整实现与对比手册（`feat/nsh-desktop`）**：[nsh-desktop-client-implementation.md](docs/architecture/nsh-desktop-client-implementation.md)
- **Super-agent 自主闭环**：[superagent-loop-in-rust.md](docs/architecture/superagent-loop-in-rust.md)
- **远程安全与本机安装手册**：[remote-security-and-macos-setup.md](docs/architecture/remote-security-and-macos-setup.md)
- **直接替换实施记录与 backlog**：[docs/plan/rust-mygo-direct-replacement-plan.md](docs/plan/rust-mygo-direct-replacement-plan.md)

## 关于语言与仓库中残留的少量 JS 文件说明

- **产品代码语言**：后端 `native/` 100% Rust，独立桌面 App `apps/desktop` 100% Go；`clients/tern-plugin` 是 Tern 插件沙箱的 Luau 薄客户端（Tern 只支持 Luau 插件）。**没有任何 TypeScript（`.ts`/`.tsx` 为 0）**。
- **仓库里为什么还有少量 `.js` / `.mjs`？** 全部只剩两类非产品资产，已在 `.gitattributes` 标记 `linguist-vendored`：
  1. `evals/`：Super-agent 评测基准数据集里故意带 bug 的 JS 被测小工程（`src/index.js`）与评测判分脚本（`hidden-checks/*.mjs`），相当于测试语料（详见 `evals/README.md`），不编译也不进入运行时。
  2. `docs/design/assets/js/`：早期 HTML 流程图与静态设计稿页面用的浏览器脚本（详见 `docs/design/README.md`），属于本地静态文档，不参与任何产品功能。现行 UI 效果请看 `docs/design/ui-gallery.html`。
- 原 `scripts/` 下早期 TS 计划的 `.mjs` 生成/审计脚本已删除；`plan/` 历史任务 JSON 数据保持原样只读归档。
