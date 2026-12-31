# 直接替换实施计划与验收记录：Rust workstation-server + MyGo 原生桌面 App

> **日期**：2026-12-30  
> **决策来源**：用户在架构路线讨论后直接拍板三条指令：「1. 不用过渡，直接改，直接移除旧代码」「2. 立即开始」「3. 不允许嵌入 WebView」，同时明确不喜欢 Tauri、Server 主力使用 Rust、UI 只作为 Server 进程的调度和展示、以后既可独立做 App 也可作为 Tern 插件。  
> **执行结果**：**已完成实现、旧代码移除、安全加固、端到端离线自验并提交到本地 `main`**（未 push）。

---

## 1. 方案选型复盘（为什么是这个组合）

在动手前对比过三条路线：

| 路线 | 问题 | 结论 |
|---|---|---|
| 基于 Tern 做深度 fork / 改 Tern 源码 UI | 用户希望保留 Tern 升级能力且不被 Tern 内部 UI 绑定；多 Git 工程/跨 Harness/独立后台诉求强 | **放弃改 Tern 内核**。Tern 作为上游桌面宿主之一，通过标准插件接口 + 原生 ACP stdio 接入 |
| Tauri（内嵌 WebView 写前端） | 用户明确**不希望用 Tauri**、**不允许嵌入 WebView** | **排除** |
| **纯 Rust 常驻 Server + MyGo（Go 原生 GPU UI）桌面 App + Tern 薄插件共用同一后端** | Server 用 Rust 保证性能/安全/稳定，UI 与后端彻底分离，UI 关进程任务照跑；MyGo 纯 GPU 原生绘制无 WebView，同时 Luau 薄插件可连同一 Server | **采纳并落地** |

### MyGo 组件选型关键结论

- 锁定 **`github.com/egoist/mygo v1.0.0-beta.18`**，Go 版本 `1.27.4`（Apple Silicon 实测编译通过）。
- 不使用第三方 `lobe-mygo`（其最新版锁定 `mygo v0.10.0`，Context 与 `ui.Element` API 与 beta.18 不兼容）。直接使用 beta.18 官方自带 `ui`、`style`、`ui/markdown`、`ui/editor`（`editor.DiffView` 原生左右/统一 diff）。
- 无窗口测试用官方 `ui.NewTester` 与捕获的 `ctx.Post` 驱动真实 `views.Shell`，做到**零打扰用户桌面**验证 GUI 交互链路。

---

## 2. 已删除的旧代码清单（直接移除，无过渡桥）

以下文件/目录已执行 `git rm`（或物理删除未跟踪产物），仓库运行与测试**完全不依赖 Node/TypeScript/pnpm**：

- `apps/workstationd/`（旧 TS 主服务，含 M0–M4 `composition*.ts`、`routes/*`、`autonomy/supervisor.ts` 等全部 TS 实现）
- `apps/workstation-runner/`（旧 TS runner 进程）
- `apps/workstation/`（旧 TS CLI，含所有 `commands/*.ts` 与 `dist/`）
- `packages/`（全部 **36 个 TypeScript 包**，含 kernel、storage、contracts、acp、orchestrator、ui 相关包等）
- `clients/web/`（旧 Web 网页前端——用户此前明确指出「我要的是桌面客户端，为什么是个 Web 网页」）
- `test-e2e/`（旧 TS 端到端测试）
- 根构建配置：`package.json`、`pnpm-workspace.yaml`、`pnpm-lock.yaml`、`tsconfig.base.json`、`vitest.config.ts`
- 旧 TS 工程脚本：`scripts/build-native.mjs`、`sync-package-exports.mjs`、`check-import-boundaries.mjs`、`new-package.mjs`、`install-runner.mjs`、`scripts/ci/`、`scripts/lib/`、`scripts/spikes/`、`scripts/fixtures/`
- Rust 过渡 sidecar 形态：`native/crates/workstation-native-worker`、`cmd-guard` / `tree-hash` / `log-digest` 的 `src/bin/*-sidecar.rs` 与对应 `[[bin]]` 配置（改为纯库被 `workstation-server` 直接内嵌调用）。
- Tern 插件中对旧 TS 包的残留引用：`window.luau` 中引用 `packages/tsp-panes` 的 `resolveTspLaunchConfig`、`open_tsp_cockpit`、`open_tsp_mission` 命令已删除（保留纯 argv 构建的 `window/open-cockpit.luau` 供原 `window_spec.luau` 使用）。

### 保留未动的资产

- **git tag `archive/pre-rust-rewrite`**（指向基线提交 `f5c5b41`）：完整保存旧 TS 实现，仅作为历史档案存在，任何时候可 `git show archive/pre-rust-rewrite:<path>` 查阅找回。
- `plan/` 历史 154 任务 DAG 基线 JSON 与 `.plan-state.json`（未修改基线字节）；`scripts/plan`、`scripts/design` 历史生成脚本。
- `evals/` 数据集。
- `docs/` 历史设计文档（顶部统一加了「架构替代说明」指向现行总纲，历史论证过程与 HTML 设计稿保留）。

---

## 3. 分阶段实施与真实交付物

### 阶段 1：Rust `workstation-server` 内核与数据层
- 新建 `native/crates/workstation-server`（加入 `native/Cargo.toml` 自动 workspace 成员），依赖 `tokio`、`rusqlite`（bundled SQLite，WAL）、`serde`/`serde_json`、`schemars`、`parking_lot`、`ed25519-dalek`、`hmac`、`sha1`/`sha2`、`base64`、`tokio-tungstenite`、`tokio-rustls`/`rustls`（ring provider）、`reqwest`（rustls-tls）等。
- 实现 `types.rs`（camelCase 契约 + canonical JSON `action_digest` + `schemars` Schema 导出）、`ndjson.rs`（32MiB 单行上限）、`db.rs`（单写者专属线程 + WAL/PRAGMA + 17 张表与索引 DDL）、`store.rs`（事务提交后广播 DAO、TOCTOU Gate、租约与池槽位、防巨表清理）、`hub.rs`（最小权限 scope 判定 + 广播）。

### 阶段 2：驱动、Supervisor 自主闭环与安全内核
- `drivers.rs`：omp RPC v2（协议协商、`rpc_chunk` base64 重组、双路径回合落定确认、steer/follow_up/abort、`extension_ui_request`）+ 通用 ACP v1 stdio 客户端。
- `supervisor.rs`：任务闭环状态机、工作区准备/续约/释放、策略裁决与 Gate 等待回传、独立验收与失败证据回投自修复、假设账本/工作单元更新、停滞熔断与预算 Gate、三模式插话仲裁、跨 Harness `switch_driver`。
- `verify.rs`：自动探测验收命令、进程组超时 `SIGKILL`、2MiB 有界流式捕获、内嵌 `tree-hash` 与 `log-digest`、保护文件字节级快照与还原、完整日志写 `artifacts/<taskId>/`。
- `policy.rs`：内嵌 `cmd-guard` 风险分析 + 分级规则（critical 永不自动放行、MR 合并绝不自动执行）。

### 阶段 3：多工作区互斥、GitLab、远程安全与多接口形态
- `workspace.rs`、`gitops.rs`：`auto`/`worktree`/`pool`/`in-place` 四种隔离模式与嵌套多 git 仓识别；`repo.diff` 返回文件左右内容供原生 DiffView。
- `gitlab.rs`：MR 列表、MR diff patch 展开（`expand_patch`）为左右文本、创建带 `Draft:` 前缀的 Draft MR（**无自动合并接口**）。环境变量 `WORKSTATION_GITLAB_URL`（默认 `https://gitlab.com`）与 `WORKSTATION_GITLAB_TOKEN`（`PRIVATE-TOKEN` 头），请求超时 30s。
- `auth.rs`：Ed25519 DPoP 验签、token 与 JWK thumbprint 绑定、SQLite `jti` 防重放、`iat` ±120s 窗口、IP 8 次失败锁 60s、RFC 6238 TOTP step-up（±30s 时钟窗口）。
- `server.rs`：UDS JSON-RPC NDJSON 服务 + 可选 WSS+TLS（非 loopback 强制 TLS + `remote_enabled` fail-closed）+ 订阅 forwarder（游标去重与 `try_send` 慢消费者保护）+ 全部 RPC 方法实现。
- `capsule.rs` / `read_model.rs`：跨 Harness 胶囊（含「已证伪方案」）与 Overview/Mission/Resources 读模型。
- 三个二进制入口（`native/crates/workstation-server/src/bin/` 及 `main.rs` 子命令）：
  - `workstation-server serve`（默认）：常驻 Server，`stderr` 打印 `WORKSTATION_SERVER_READY {...}`。
  - `workstation-server acp-stdio --socket <sock>`：对外 ACP v1 stdio 服务端，让 Tern `workstation-omp` 原生聊天直接驱动 Server 任务。
  - `workstation-server stdio-bridge` 及独立二进制 `workstation-stdio-bridge`：stdin↔UDS 原生透明管道，供 Tern Luau 插件零 Node 连接。
  - `workstation-server schema`：导出 JSON Schema。
  - 独立 `workstation` CLI（Rust）：支持 `doctor`、`overview`、`launch` 等子命令与 `--socket` 参数。

### 阶段 4：MyGo 纯原生桌面 App（零 WebView）
- 目录 `apps/desktop`（Go module `workstation/desktop`），结构：
  - `cmd/desktop/main.go`：支持 `--server-socket`（或环境变量 `WORKSTATION_CORE_SOCKET`，默认 `~/.workstation/workstation.sock`）、`--self-test`（只走 UDS RPC 自检输出 JSON 不弹窗）、`--version`。
  - `internal/rpc/client.go`：UDS 长连接客户端、pending 匹配、断线重连、超时控制。
  - `internal/store/store.go`：泛型 Signal（`ui.NewSignalFunc` + `DeepEqual`）、主线程 `Poster` 注入、动作后台执行、220ms 推送防抖刷新。
  - `internal/theme/theme.go`、`internal/views/{shell,attention,overview,launch,detail,diff,pool,omni}.go`：7 个主导航 Tab + 原生 `markdown` + 原生 `editor.DiffView` + 原生 `ui.Dialog` Omni 模态框 + 跨 Harness 切换 + 插话模式胶囊。
  - `scripts/build-app.sh`：生成 `Workstation.app`（`CFBundleIdentifier=dev.workstation.superagent`、最低系统 macOS 14、`workstation://` Deep Link、Retina 支持声明），`CGO_ENABLED=0` 编译并本地 ad-hoc codesign。

### 阶段 5：Tern 薄插件改接、工程脚本、CI 与文档
- Tern 插件 `bridge-client.luau` / `host.luau` 支持原生 `bridgeBinary`（`workstation-stdio-bridge`）并默认使用原生二进制，socket 默认回退 `$HOME/.workstation/workstation.sock`。
- 根 `Makefile`（`build` / `test` / `verify` / `app` / `release-bins` / `install-local` / `clean`）。
- `scripts/verify.sh`（6 阶段全离线一键自验，`set -euo pipefail`，临时进程全部 trap 清理，绝不触碰用户屏幕与配置）。
- `scripts/install-local.sh`（供用户手动运行：装 release 二进制、`.app`、备份并配置 Tern `kv.json` `localBridge` 与 `settings.json` `agents.custom` `workstation-omp`、launchd LaunchAgent 常驻）。
- `.github/workflows/ci.yml`：macOS runner 执行 `cargo test` 与 Go `go vet` / `go test` / 打包 `.app` 验证。
- `contracts/workstation-server-schemas.json`：由 `workstation-server schema` 生成的契约快照。

---

## 4. 本轮收尾代码审查中发现并已修复的真实缺陷（全部有测试闭环）

在写正式安全与协议文档过程中，对代码做了逐行安全与协议核对，额外发现并修复了以下问题（修复前这些问题在部分旧测试未覆盖到的边界会真实触发）：

1. **远程桥接越权漏洞（高危）**：旧 `handle_bridge_local` 处理 `bridge.subscribe` 时内部用合成 `full=true`、scope `local:all` 身份调用快照与业务方法，导致远程只读 token 可通过 `bridge.subscribe` 调用 `pool.import` 甚至 `auth.createToken` 铸币。已改为全程使用调用者真实 `ConnAuth`、快照错误 fail-closed 直接返回错误、禁止嵌套 `.subscribe`/`bridge.*` 包装，并补 6 种攻击向量回归测试。
2. **订阅重放 >500 条断档与实时交接竞态**：旧实现只拉一批 500 条且注册订阅在拉取之后，超过 500 条的历史会产生空洞。已改为「三段式追平 + 共享 `AtomicI64` `fetch_max` 原子游标」，并用 1,250 历史 + 并发 120 实时写入压测验证连续无重无漏。
3. **单任务按全局 `seq` 拉取的索引缺陷**：补 `idx_events_task_global_seq(task_id, seq)` 部分索引，消除跨任务扫描/临时排序。
4. **配置假开关**：`wss_plain_loopback` 与 `remote_enabled` 字段原先声明了未在 `start_server` 检查。已改为真实强制校验，CLI 明文 WS 需显式 `--allow-plain-ws`。
5. **IP 锁定键前缀不一致**：`is_ip_locked` 在 TCP accept 用裸 IP、登录时用 `ws:<ip>` 导致预检不匹配。已统一 strip 前缀使用同一裸 IP 键。
6. **ACP 权限审批「点取消被判批准」高危绕过**：旧 `looks_reject` 不含英文 `cancel` → `Cancel` 映射 `opt_0` → `is_allow_choice("opt_0")` 为 true。已改显式 allow 白名单 + `choiceMap` 精确 `optionId` 映射，端到端证明 `Cancel` 回传 `cancel-opt`。
7. **ACP 宿主 `fs/*` 沙箱缺失与错误回包编码错误**：
   - 旧 `fs/read_text_file` 无路径限制可读 `~/.ssh` 或 Server 签名私钥；现限制在工作区规范路径内、禁敏感凭据目录、禁符号链接逃逸、限 8MiB。
   - 旧 `fs/write_text_file` 拒绝/超时回的是 `result: {"error": ...}` 而非 JSON-RPC `error`，且允许时未正确处理符号链接目标与相对路径 cwd；现增加 `ReplyAcpError` 通道与规范路径解析，拒绝一律回标准 JSON-RPC error，修复相对路径按进程 cwd 写偏的 bug。
   - `allow_session` 会话白名单原先在 `policy` 检查之前判断，可能放宽到 high/critical 风险；现已强制 high/critical 不享受会话快捷放行。
8. **通用 ACP 客户端驱动完全不可用（3 个连环协议 bug，本次首次测出）**：
   - `spawn_acp` 在 `initialize` 握手完成后才启动 stdout reader 任务，而 `call_rpc` 依赖该 reader 投递响应 → 初始化必卡 30s 超时。已改为 reader 先行启动、握手走 `pending` 表、子进程回收由独立 reaper 任务承担。
   - ACP `session/prompt` 响应是**整轮完成**而非「受理 ACK」，但 `handle.prompt` 等它返回后才进 `pump_turn` → 回合中权限请求无人消费死锁。已改为写入子进程 stdin 成功后立即回 ACK，回合完成由 `TurnSettled` 异步通知 `pump_turn`。
   - ACP `Steer` 先写了一条 `session/prompt` 又返回 `Ok(false)` 让上层入队 → 下一轮重复执行同一指令。已改为只返回 `Ok(false)` 不直接写子进程。
   - `Supervisor` 只对 omp 回写 `threadId` → ACP 任务 `threadId` 永远 null。已改为所有驱动统一回写非空 `handle.thread_id`。
9. **远程 Step-Up token 无法实际审批 Gate**：`auth.stepUp` 签发的 token 只含 `gate:resolve:elevated`，过不了 `gate.resolve` 前置的 `gate:resolve` scope 检查。已在 `has_scope` 中使 elevated 蕴含普通 resolve 且签发时同时包含两者，并把测试补到「用提权 token 重新登录并真实把 high 风险 Gate 审批为 `resolved`」。
10. **小表慢增长收口**：在 30 秒 `reconcile_leases` 中补了过期/撤销 `auth_tokens` 清理（原先已有 `dpop_jti` 10 分钟窗口清理），保证安全元数据表也不无限膨胀。

---

## 5. 验证证据汇总（全部真实运行通过）

由 `bash scripts/verify.sh` 统一串起 6 阶段离线验证，最终输出 `ALL_OFFLINE_VERIFICATION_PASSED`：

- **Rust workspace `cargo test`**（全部 0 失败）：
  - `cmd-guard`：7 项（含 shell 混淆展开、`rm -rf` 引号混淆、管道进 shell、`p95` 延迟 < 2ms 基准断言）。
  - `log-digest`：5 项（含 50MB 流式日志 RSS < 32MB、错误签名跨路径稳定、501 级联错误归组）。
  - `tree-hash`：3 项（含 100 个随机 git 仓库与 `git write-tree` 计算结果 100% 一致、linked worktree `.git` 文件处理）。
  - `workstation-server` 集成测试：**16 个测试全过**（`superagent_integration.rs` 10 个 + `security_and_replay_regression.rs` 5 个 + `tern_bridge_integration.rs` 1 个）。
- **Go App**：
  - `go vet ./...` 与 `go test ./...` 全过（含 5 个 `store` 单元测试与 `internal/e2e/app_e2e_test.go` 无头 `ui.NewTester` 驱动真实 `workstation-server` 子进程 + 假 omp `lie_then_fix` 全链路：中文输入发起任务 → 2 轮自修复 `done` → 界面出现「已完成」「假设账本」→ 插话回执 → 原生 DiffView 显示 `result.txt` → Omni 模态框发起第二任务 → 零 `WebView` 静态扫描）。
  - `.app` 打包约 **14.8 MiB** 单二进制，`codesign --verify` 通过；`.app` 内二进制加 `--self-test` 连真实临时 Server 输出：
    `{"attention":0,"engine":"rust-workstation-server","ok":true,"poolSlots":0,"tasks":0,"zeroWebView":true}`（`pid` 为实际运行 PID）。
- **Rust `workstation` CLI**：`doctor`、`launch --no-start`（断言默认 `mode == "autonomy"`）、`overview` 通过 UDS 真实调用通过。
- **契约 Schema**：`contracts/workstation-server-schemas.json` 由二进制导出并校验为含 ≥15 个 Schema 的合法 JSON。
- **Tern Luau 插件**：`window_spec`、`host_store_spec`、`model_spec`、`mr_spec`、`mr_window_spec`、`launcher_spec`、`ui_reconcile_spec` 共 7 个单测套件 + `smoke` + `luau-lsp` `typecheck`（35 个 Luau 文件）在删除全部 TS 包后全部通过。

---

## 6. 当前未验证 / 边界项（诚实清单）

1. **未在用户真实桌面主动弹窗肉眼检查 MyGo 窗口视觉**：遵守「不操作用户屏幕/不主动弹窗」约束，UI 验证全部基于 `ui.NewTester` 无头渲染断言与 `.app --self-test`。用户首次双击打开 `.app` 后的实际视觉细节可能需要按个人审美微调间距/字号/配色（样式集中在 `internal/theme` 与各 view 的 `style` 声明，改起来很快）。
2. **未跑真实 `omp` 大模型会话**：所有自动化测试使用讲真实 omp RPC v2 协议的 Python 假脚本（确定性且零模型费用）。真实 `omp` 路径的二进制解析逻辑 `resolve_omp_bin` 与 `doctor` 已测可用性检查；首次真实任务联调建议用一个小改动任务在 A2 档位观察。
3. **MyGo 处于 Beta 版本**：锁定 `v1.0.0-beta.18`。升级 MyGo 版本时需要跟着 API 做适配并跑 `go test ./...` 与 `scripts/verify.sh`。
4. **Tern 集成脚本未在用户真实 Tern 配置目录执行过**：`scripts/install-local.sh` 已写好并核对 Tern 源码配置 schema，但为避免擅自改动用户运行环境，由用户自行决定运行时机。
5. **安全与平台边界**：见 [`../architecture/remote-security-and-macos-setup.md`](../architecture/remote-security-and-macos-setup.md) §3（远程 Passkey 硬件断言未接入、token scope 是能力级而非按用户行级隔离、无公网中继、依赖时钟同步 ±120s）与 [`../architecture/superagent-loop-in-rust.md`](../architecture/superagent-loop-in-rust.md) §8（`protectedPaths` 按文件快照，目录递归快照未实现）。

---

## 7. 后续迭代 Backlog（按优先级建议）

- **P0（首次真实试用反馈后）**：
  - 根据用户打开 `.app` 的真实观感微调布局密度、中文字体栈、快捷键（如 ⌘K 唤起 Omni 快速发起、⌘Enter 提交任务/批准推荐 Gate）。
  - 目录级 `protectedPaths` 递归快照（或自动扫描测试目录生成文件清单做字节快照），补齐目录保护死角。
  - iOS / Android 模拟器内嵌原生视图增强：当前 `device_leases` 提供设备互斥与租约；后续可在 Rust Server 对接 `simctl io booted recordVideo`/截图或流式帧，通过 Go 原生纹理绘制实时画面（无需 WebView），配合 `baguette` / `idb` / `adb` 做闭环点击验证与证据截图归档。
- **P1（远程与多租户强化）**：
  - 接入 WebAuthn / Passkey 硬件断言作为 `auth.stepUp` 的第二种验证方式。
  - 若需要多账号共享，为 `tasks` 与事件查询加 `owner_principal_id` 行级过滤。
  - 远程 `task_stream:<taskId>` 流式 token 的按需订阅（基于 scope 开放只读流式推送，提高远程观察实时性）。
- **P2（生态扩展）**：
  - 工作区多仓 ChangeSet 编排与多仓多 Draft MR 批量创建联动。
  - GitLab MR 讨论（Discussions）只读拉取展示与人工确认后的行内评论写回（仍保持零自动合并）。
  - Deep Link `workstation://task/<id>` 与 Tern 命令面板双向跳转打磨。


---

## 8. 第二轮：真实 `omp` 协议实测、真实 WSS TLS、方式 A 正式安装与验收（2026-12-30）

在用户要求「哪个方式更好？你自行决定，然后进行测试和验证能力」后，自主选定**方式 A（launchd 常驻后台 + `~/Applications` 原生 App + Tern 联动）**，执行安装并在真实守护进程上做了不弹窗、零模型费用的全链路验证。在此之前先对照真实 `omp` 19.8.16 二进制内嵌 Schema 与本机探测修复了一批协议级隐患（详见 `superagent-loop-in-rust.md` §10）：

- 真实 `omp` `PromptAck.agentInvoked=false` 后不发 `prompt_result` → 驱动自动补 `TurnSettled`（修复本地命令 30 分钟挂起）+ 捕获 `command_output`。
- 启动即发的 `setWidget(autoresearch)` 等免回包通知不再被当成 `ask_user` Gate；`method:"cancel"` 正确关闭对应 Gate 并停止迟到回包。
- `approval:true` 英文选项（`Approve Once`/`Deny`）与普通 `select` 真实选项、`input` `value` 回传、`form` 免 WebView 即时取消、从 `title` 提取 `git push` 风险取最保守裁决。
- `pump_turn` 改为非阻塞对话框调度（`UiResponder` + `dialog_fut`），审批等待期间 `cancel`/打断/取消/进程退出都能即时处理。

### 本轮真实环境验证结果（全部通过）

- **方式 A 安装**：`bash scripts/install-local.sh` 在沙盒 HOME 下两次幂等测试通过（4 份时间戳备份、`plutil -lint` OK、原配置字段保留），随后在本机真实执行成功：
  - `launchd` `dev.workstation.server` 处于 `running`（`keepalive | runatload`），常驻内存 RSS 约 10MB。
  - `workstation doctor` 通过，找到真实 `omp`（`/Users/tbd/Library/Application Support/Tern/omp/bin/omp`）。
  - 原生 App 已装到 `~/Applications/Workstation.app`，`codesign --verify` 通过，二进制 `--self-test`（默认 socket）返回 `"ok":true, "engine":"rust-workstation-server", "zeroWebView":true`。
  - Tern 插件热重载后 `status: "ready"`、`problems: []`；`settings.json` `workstation-omp` 指向已安装 `workstation-server acp-stdio`，`kimi-code`/`cursor` 保留。
- **真实 `workstation-omp` 链路零模型验收**：直接用 `settings.json` 中的 `command + args` 拉起 ACP 进程：
  - `initialize` → `session/new` 在常驻 Server 上创建 `mode: "session"` 任务。
  - 同一时刻用 Tern 插件同款 `workstation-stdio-bridge` 客户端订阅 `mission` 频道，实时收到该任务的事件推送（验证跨接口同步）。
  - `session/prompt` 发 `/dirs` → 流式收到 `session/update` `agent_message_chunk`（含 `Workspace directories`）并返回 `stopReason: "end_turn"`，**0 模型 token**。
- **崩溃自愈与持久化验收**：对 launchd 托管进程发送 `SIGKILL`（`kill -9`），20 秒内 launchd 拉起新 PID（实测从 92020 变为 94216），`doctor` 恢复可用，崩溃前的任务仍完整保存在 SQLite `task.list` 中。
- **新增自动化测试**（`real_omp_and_tls_verification.rs` 3 项 + 原有测试）：
  - 真实 `omp` 19.8.16 二进制 + Supervisor `/dirs` 闭环 `done`（0 Gate、0 模型调用）。
  - 真实 `wss://` TLS 加密 + 明文拒绝 + DPoP/scope/step-up 检查。
  - 100% 真实 omp v2 帧形状的全 UI 生命周期测试（4 个 Gate，含 1 个被 `cancel` 置 `cancelled`、0 个多余 Gate、`form` 零 Gate）。
  - 桌面 App 新增 `TestLaunchDriverSelectionIncludesCustomAcpCommand` 单测；`scripts/verify.sh` 与 `Makefile` 的 Go 测试改为 `-count=1` 防缓存掩盖二进制变更。
  - 全量 `scripts/verify.sh` 再次输出 `ALL_OFFLINE_VERIFICATION_PASSED`。

---

## 9. 原始目标完成度对照（诚实回答「是否已经完成了所有目标」）

**结论：核心后端架构、Super-agent 闭环、真实 omp RPC v2 链路、Tern 双通道接入、零 WebView 原生桌面 App 骨架、远程安全服务端、防巨表与互斥机制均已完成并在真机验证；但原始 10 条目标尚未 100% 全部产品化落地**，剩余明确差距如下：

| 原始目标 | 当前状态 | 已完成内容 | 尚未完成的差距 |
|---|---|---|---|
| 1. 通过 ACP 调用不同 agent | 后端完成 / UI 已通 | 通用 ACP v1 stdio 客户端驱动（`acp-v1`/`acp:<cmd>`）+ `workstation-omp` 对外 ACP server；真实 ACP 假 agent 全流程测试通过；App 新建表单支持选择/输入 ACP 命令 | 未用真实付费外部 ACP agent（如真实 `claude-code-acp`）跑过自然语言模型任务 |
| 2. 上下文跨不同 Harness 共享 | 完成（胶囊级） | 含「已证伪方案」的上下文胶囊、`context.preview`、`thread.switchDriver` 切换续跑（已测试） | 采用结构化胶囊摘要交接（各 Harness 原生会话格式不同，不直接共享原生 session 文件） |
| 3. 完整开发工作流，特别是 iOS / 安卓，含开发验证一体化 | **部分完成（主要剩余差距）** | 通用自主闭环（自实现→独立 shell 验收→防篡改→自修复→GitLab Draft MR RPC）；`device_leases` 设备租约与发现；`auto` 验收命令支持 Swift/Gradle 等；agent 可在 shell 中调用 `xcodebuild`/`adb`/`baguette` | **缺少内置移动端专用验证器与工作流节点**（自动租模拟器→build `.app`/`.apk`→install/launch→自动 UI 操作→截图/视图树证据落盘→失败证据回投自修）；MyGo App 无模拟器实时画面原生面板；`mode:"workflow"` 当前等价于 `autonomy` 循环，**没有独立的声明式多节点 DAG 工作流引擎** |
| 4. 远程能力（含设计） | 服务端完成 / 客户端部分 | WSS+TLS（真实加密链路测试）、DPoP（jkt/jti/iat）、IP 限速、最小 scope、TOTP step-up（端到端验证） | **MyGo App 的 RPC 客户端目前只连本地 UDS，尚未实现 App 连远程 `wss://` 的 WebSocket+TLS+DPoP 客户端与连接设置界面**（远程现在需用支持该协议的脚本/自定义客户端连） |
| 5. 参考 tern / paseo / t3code | 完成 | 已参考并采用前后端分离 UDS JSON-RPC、ACP stdio 桥与插件薄客户端方案 | — |
| 6. 参考 Super-agent 文章设计 | 完成 | 不信自报独立验收、假设账本（含证伪）、失败证据包回投、语义停滞熔断、防篡改还原、插话仲裁均已实现测试 | — |
| 7. omp 主力体验 + 结合 Tern | 完成并装机验证 | omp RPC v2 真二进制握手与本地命令闭环实测通过；Tern 薄插件 link 并 `ready`；`workstation-omp` 原生 ACP 聊天已实测流式收尾；支持新开 Tern 窗口 Cockpit / 3-pane Warroom / Omni | 完整自然语言付费任务在 Tern 原生聊天中的长链路体验待用户首次实跑验证 |
| 8. 分层、便于合并更新 Tern | 完成 | Luau 薄插件零改 Tern 源码，Rust 内核独立，App 独立 | — |
| 9. 快速迭代、易调试、高性能 | 完成 | `make verify` 全量约 35s；单静态二进制 Rust Server + 15MB Go App；进程内 native 内核零 sidecar | — |
| 10. 可扩展添加能力（看代码、GitLab diff 等） | 扩展机制完成 / 部分面板已做 | `repo.diff`（返回左右文本喂原生 `DiffView`）已接入 App Diff Tab；`gitlab.listMrs`/`getMrDiff`/`createDraftMr` RPC 已实现（patch 展开为左右文本）；插件有 MR 视图 | **MyGo App 里还没有 GitLab MR 列表/MR diff 面板与通用代码文件浏览器**；GitLab HTTP API 未对真实私有 GitLab 实例联调（需配置 `WORKSTATION_GITLAB_URL`/`WORKSTATION_GITLAB_TOKEN`） |


---

## 10. 第三轮收口：自行推进完成全部剩余开发（2026-12-30）

用户要求：「现在已经全部迁移 rust 和 go 了吗？架构合理吗？UI 足够美观吗？自行推进完成所有开发」。本轮已在不打扰用户桌面、不调用付费模型的前提下，将此前对照表中的所有功能缺口实现完毕并统一验证通过：

### 10.1 语言与架构核查结论
- **运行时语言分工**：
  - 后端 Server、Agent 驱动（omp RPC v2 / ACP v1）、Supervisor 闭环、DAG 工作流引擎、移动验证流水线、存储与锁、GitLab 客户端、远程安全内核、CLI 与桥接二进制：**100% Rust**。
  - 独立桌面 App（MyGo 原生 GPU UI）与远程 WSS+DPoP 客户端：**100% Go**。
  - **仓库中跟踪的 `.ts` / `.tsx` 文件为 0 个**，`pnpm`/`tsconfig`/TS `package` 编译链已物理移除。唯一非 Rust/Go 的宿主内运行代码是 `clients/tern-plugin` 的 Luau 薄插件——这是 **Tern 插件沙箱唯一支持的执行语言**（Tern 不加载 Go 或原生 Rust 插件），它只做界面和 RPC 转发，不含业务逻辑，这是合理保留而非未迁移债。其余脚本为 Bash/Python 构建测试脚本，历史静态 HTML 设计稿资产和 `evals/v0/fixtures` 评测数据中的 JS 属于离线文档/测试数据集。
- **架构合理性**：延续「Rust 常驻 `workstation-server` 单一事实源 + 事务提交后广播 + 读模型投影 + 进程内安全内核 + 薄客户端」；新增能力按模块边界落在独立文件（`mobile.rs`、`workflow.rs`、`gitops.rs`/`gitlab.rs` 扩展；App 侧 `store/mobile.go`、`mr.go`、`code.go`、`settings.go` 与 `rpc/wsclient.go`），没有把编排逻辑下沉进 UI，也没有继续膨胀单文件核心。新存储表采用纯增量 `CREATE TABLE IF NOT EXISTS` 侧表方式，不破坏老库结构。

### 10.2 本轮新增验证证据（全部通过）

1. **Rust 离线集成测试**（`tests/mobile_workflow_gitlab_test.rs` 新增 4 项全过；`workstation-server` 集成测试总数达 **23 个**）：
   - 移动假工具链全流程与设备选择保护、移动端失败进自修复闭环到 `done` + Android bounds 中心坐标点击、DAG 真并发启动差 <1.2s 与拓扑依赖与上游摘要注入与失败 Gate `skip_node` 恢复、真实本地 HTTP GitLab API 与 Token 0600 存储与沙箱路径测试。
2. **Go 远程客户端 E2E**（`internal/e2e/wss_e2e_test.go::TestWSSClientRealTLSWithDPoPAndStepUp`）：
   - 用 Go `crypto/x509` 生成非 CA 终端证书启动真实 TLS `workstation-server`，Go `WSClient` 经 `wss://` 完成 DPoP 登录、scope 校验、远程铸币拒绝、错误 TOTP 拒绝且会话不损坏、正确 RFC 6238 TOTP 原地提权 scope 生效；明文 WS 打 TLS 端口被拒。
3. **UI 离屏截图视觉审查（不开窗口）**：
   - 使用 `ui.Tester.Image()`（纯 CPU 软件光栅化）渲染 10 个界面到 `/tmp` PNG（命令：`WORKSTATION_UI_PREVIEW_DIR=/tmp/workstation-ui-shots go test ./apps/desktop/internal/e2e -run TestRenderOffscreenPreviews`）。
   - 逐张肉眼审查后修复：非激活按钮默认回退白底（改为显式暗色背景）、导航按钮文字居中（改为 `Justify(Start)` 左对齐）、`CodeChip`/`Badge`/按钮在 Column 中被拉伸（加 `AlignSelf(Start)`）、原生 `DiffView`/`editor.View` 因根 Box 未设 Fill 尺寸而空白（改为官方 `.Style(Width(Fill), Height(Fill))` 并调用 `Refresh()` 且设自定义深色 `EditorTheme`）。
   - 重渲染确认原生 Diff 行/词级高亮、代码语法高亮/行号/缩进线、驾驶舱步条与假设账本、移动截图框、侧栏与表单层级全部清晰美观；新 UI 上原 Go E2E 与 WSS E2E 全部通过。
4. **真机无头 iOS 与 Android 验证（`scripts/verify-live-mobile.sh`）**：
   - 本机真实编译 iOS `.app`（swiftc + codesign）与真实签名 Android `.apk`（aapt2/d8/apksigner），在完全无头设备上跑 `workstation-server` `mobile.verify`：iOS 7 步全过（含点击前后文本真实变化与截图，27.8s）、Android 7 步全过（10.4s）。结束后测试设备全部清理回收，用户原有的两台 Booted 模拟器完全未受影响，未打开 Simulator.app GUI 窗口，零模型调用。
5. **全量离线统一自验**：`bash scripts/verify.sh` 输出 `ALL_OFFLINE_VERIFICATION_PASSED`（约 52s，0 编译告警；Schema 导出 20 个类型；`.app --self-test` 新增返回本机模拟器数量 `mobileDevices`）。

### 10.3 更新后的目标完成度（最终诚实对照）

| 原始目标 | 状态 | 说明 |
|---|---|---|
| 1. 通过 ACP 调用不同 agent | **已完成** | 通用 ACP v1 客户端驱动 + 桌面表单可选 `acp-v1`/自定义命令 + `thread.switchDriver` + Tern `workstation-omp` ACP 服务 |
| 2. 上下文跨不同 Harness 共享 | **已完成** | 含已证伪方案的胶囊交接 + DAG 工作流上游摘要传递 + omp 会话 ID 恢复 |
| 3. 完整开发工作流，特别是 iOS / 安卓，开发验证一体化 | **已完成核心闭环** | 自主实现/验收/自修复闭环 + 内置移动构建装机、启动、UI 点击/输入/断言、截图取证与失败自修复流水线（已在真模拟器实测）+ 声明式多节点 DAG 工作流引擎。唯一可选增强是 App 内「MJPEG 实时视频流」连续画面（当前已支持任意多张验证截图原生查看与失败后自动取证） |
| 4. 远程能力与安全 | **已完成个人工作台形态** | 服务端 WSS+TLS、DPoP、防重放、TOTP 提权、最小 scope；App 端 WSS+DPoP 客户端、设置切换、一键本地签发绑定公钥 Token、TOTP 提权弹窗自动重试均实现并测通。仅企业多租户行级 ACL 与 WebAuthn 硬件密钥断言为明确边界外事项（已在安全文档声明） |
| 5–9. 参考竞品/Super-agent/omp 体验/可更新分层/高性能迭代 | **已完成** | 不改 Tern 源码的 Luau 薄插件 + `workstation-omp` 原生聊天；Rust 单二进制后台 + Go 15MB 原生 App；`make verify` 一键自验 |
| 10. 易扩展添加代码查看、GitLab diff 等能力 | **已完成基础套件** | 模块化 RPC 与读模型；原生代码浏览页（语法高亮/沙箱/目录树）、本地 Diff 页、GitLab MR 列表面板（搜索项目、状态筛选、原生 DiffView 看 MR 变更）、创建 Draft MR（零自动合并）、非密设置 KV |

**仅存的非代码阻塞验证项**（需要用户主观选择何时触发，不能由自动化无代价替代）：
- 真实付费模型长链路任务（会消耗用户自己 `omp` 或第三方 API 的 token 额度）：首次由用户在 App 或 Tern 点击「开始执行任务」发起即可验证真实端到端交付效果。
- 用户公司内部私有 GitLab 实例的真实凭证与网络可达性：在 App「连接与设置」填入实例地址与 Token，点「测试 GitLab 连接」即可立即验证（连接测试逻辑已实现并经真实 HTTP 测试验证）。


### 10.4 本机常驻安装原地升级验证（老库平滑升级）

在保留旧版 17 表数据库（含 1 个任务）的情况下，先通过 SQLite 在线 `backup` API 备份到 `~/.workstation/backups/workstation-server-pre-upgrade-*.db`，再运行 `bash scripts/install-local.sh` 升级至包含新模块的最新 release 二进制与新 UI `.app`：

- 老库自动增量新增 `task_specs` / `workflow_nodes` / `mobile_runs` 三张表，表总数达 **20 张**，**原有任务数据 100% 保留**（无 `ALTER TABLE`、无停机手工迁移）。
- launchd 重启后 `doctor` 通过；在 launchd 托管环境下 `mobile.devices` 正确返回 **7 台 iOS 模拟器 + 2 个 Android AVD**，证明 plist 注入的 `PATH` 与 `ANDROID_HOME` 生效。
- 已安装至 `~/Applications/Workstation.app` 的新 App 二进制 `--self-test` 通过默认 socket 连上升级后的常驻 Server，返回 `{"ok":true,"engine":"rust-workstation-server","tasks":1,"mobileDevices":7,"zeroWebView":true}`。
- 用**已安装的 release `~/.workstation/bin/workstation-server`** 作为测试后端跑全套 Go 测试（含闭环 E2E 与 WSS E2E）全部通过；工作区 git 干净。
