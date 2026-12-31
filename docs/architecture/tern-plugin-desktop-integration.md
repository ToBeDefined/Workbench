# 以 Tern 插件形式提供工作台能力：落地架构、边界与实测手册

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **日期与状态**：2026-12-29 实装并完成离线/非 GUI 端到端测试。  
> **背景问题**：桌面端究竟该做成什么形态？能否“以 Tern 插件形式提供整个能力并接入 Tern”？此前界面只把 Core 任务列表塞进了一个 Tab，与“发送一个任务 → 自我分析/设计/实现/验证/交付，尽量少人工参与”的目标差距很大。  
> **配套设计**：[`./ui-stack-and-tsp.md`](./ui-stack-and-tsp.md)、[`./workstation-architecture.md`](./workstation-architecture.md)、[`./workspace-and-tern-native-ui.md`](./workspace-and-tern-native-ui.md)。

---

## 1. 结论：采用“独立 Core 引擎 + Tern 插件统一入口 + ACP Facade 原生会话桥”

**对用户的呈现形态就是 Tern 里的一个 Workstation 插件（外加 Tern 原生聊天窗与原生 Pane）**；但后端领域逻辑**不**用 Luau 重写塞进 Tern 插件，也不 fork Tern 的 Rust 主程序，更不使用 Electron。

三条理由：

1. **Luau 沙箱不适合承载后端核心**
   - `ui.luau` 跑在受限 replica bundle：无进程、无网络、无路径权限，`require` 仅限 `plugin.toml` `modules` 白名单（≤32 个模块、源码总量 ≤1 MiB）。严禁直连 Core 的 WAL SQLite（`ui.cap.db` 遇 `-wal` 会拒读）。
   - `host.luau` 虽能 spawn 进程、发请求，但其生命周期跟随 Tern 插件 reload 与窗口挂载；把工作流状态机、重试定时器、SQLite 连接放在 Luau 里，会因为一次热重载或关闭窗口而中断任务。
2. **Core 里的大量引擎其实已经实现并接线，缺的是“统一发起与展示入口”**
   - 已存在于 `workstationd` 并通过 UDS 暴露的 70+ RPC 中，包含：
     - 编排工作流：`workflow.start / status / pause / resume / cancel / subscribe`（默认模板 `end-to-end`：`intake → spec → plan → plan_critic → provision → write → verify → review → repair → deliver`，`WorkflowManager` 在启动时已接好真实 `sessionService` agentRunner、`JobRunner` 命令执行器、`workspacePort`、`mobileVerifyPort` 与 `gatesService`）。
     - 托管会话与跨 harness 上下文：`thread.open / prompt / steer / cancel / switchDriver / fork / close / list / events` 与 `context.events / get / preview`（`SessionService` 已实现 `compileCapsule`、`decideSwitchStrategy`、`DeliveryMachine` 交付去重与胶囊交接）。
     - 权限审批：驱动权限请求经 `SessionService.onDriverRequest` → `handleDriverRequest` → `policyEngine` → `ApprovalBroker.openApproval` 打开 `kind = "permission"` 的 Gate（`workUnitKey = "thread:<threadId>"`，`choices` 为 `{ id, label, kind }`）。`gate.resolve` 即可经 `ApprovalBroker` 唤醒等待中的驱动请求并回传给 agent。
     - 多仓与互斥、验证与交付：`project.detect`、`pool.*`、`device.lease/release`、`verify.start/status`、`evidence.list`、`mr.*`。
   - 此前插件只调用了 `task.create`（只建一条 `ready` 空记录，**从不启动任何执行**），所以界面永远只有静态列表。
3. **omp 的最佳聊天体验在 Tern 原生渲染器里，不在自绘 UI 里重造**
   - Tern 的 `tern-acpchat` 原生 ACP 聊天界面（工具卡、流式消息、审批弹窗、composer、steer/打断快捷键）可以直接驱动任何标准 ACP agent。
   - 只要我们把生产版 **ACP Facade**（桥到 Core `SessionService` 与 `GatesService`）注册为 Tern 自定义 agent（`workstation-omp`），Core 托管的会话就能在 Tern 原生聊天窗里显示和交互，同时保留 Core 的策略审批 Gate、持久化事件与跨 harness 上下文胶囊。

### 分层职责矩阵

| 层 | 载体 / 进程 | 负责什么 | 不负责什么 |
| --- | --- | --- | --- |
| **L1 原生会话层** | Tern `tern-acpchat`（`tern acp workstation-omp`）、omp 直连 pane | 流式对话展示、工具卡、ACP 审批弹窗、composer 输入与 steer、中断 | 任务编排与跨会话状态 |
| **L2 Tern 插件控制面** | `clients/tern-plugin`（`window.luau` + `host.luau` + 受限 `ui.luau`） | 侧边栏/状态栏常驻摘要、Mission Control 标签页（`New Task` 发起台、`Overview` 任务列表、`Detail` 详情与运行记录、`Gates` 审批、`Evidence` 证据、`MR` 审阅）、一键拉起 `workstation-omp` 原生聊天窗、调用 Core RPC | 跑长任务、直接读写 SQLite、承载工作流状态机 |
| **L2b 重型原生 Pane** | `packages/tsp-panes`（TSX → TSP → `tern-surface`） | 宽表格/多 Tab 驾驶舱、目录池控制台（`pool-pane`） | 替代会话聊天 |
| **L3 Core 引擎进程** | `apps/workstationd`（独立常驻进程，UDS + 可选 WSS/Runner） | 任务与 `workflow.start` 执行、会话生命周期与跨 harness 胶囊、`pool`/工作区与互斥、iOS/Android 验证与证据、GitLab MR、审批 Gate 仲裁、持久化 SQLite | 画像素（不含 UI 框架依赖） |
| **桥接 ACP Facade** | `packages/acp-facade/src/uds-runtime.ts`（由 `workstation acp-facade` stdio 拉起） | 将 Core UDS 会话/事件/Gate 翻译成标准 ACP v1 JSON-RPC（`initialize` / `session/new|load|resume|list|close` / `session/prompt|cancel` / `session/update` / `session/request_permission`） | 重复实现策略评估或重复开 Gate（权限 Gate 由 Core 统一持有） |

### 数据流简图

```
用户在 Tern 插件「New Task」填写目标并点击「发起任务并执行」
  └─> host.luau / host-store ── UDS JSON-RPC ──> workstationd: workstation.launch
        ├─ mode = workflow : task.create(如需) → WorkflowManager.start(end-to-end) → omp-rpc 会话/JobRunner/mobileVerify
        └─ mode = session  : task.create(如需) → sessionService.openOrAttach → sessionService.prompt（投递即返回，后台跑 turn）
                           │
用户点击「在 Tern 原生聊天窗打开会话」
  └─> tern new tab -- tern acp workstation-omp [--resume <threadId>]
        └─> ws acp-facade (生产 uds-runtime, stdio ACP v1)
              ├─ thread.open / thread.prompt / thread.cancel / thread.steer ──> Core SessionService
              ├─ context.events 分页预热 + CoreUdsClient.subscribeEvents('thread.events') ──> ACP session/update
              └─ 轮询 gate.list(status=open, kind=permission) ──> ACP session/request_permission ──> gate.resolve ──> ApprovalBroker ──> 驱动
```

---

## 2. 本轮落地的代码与契约清单

1. **Core 统一发起入口 `workstation.launch`**
   - 契约：`packages/contracts/src/control/registry.ts` 中 `workstationLaunchSpec` / `workstationControlSpecs`（加入 `registry`，`LOCAL_CONTROL_SCOPE`，不进远程白名单 `REMOTE_ALLOWED_METHODS`，默认只允许本地 UDS 调用）。
   - 路由：`apps/workstationd/src/routes/workstation.ts`（自动路由加载 + `assertRouterRegistryParity` 校验通过）。
   - 行为：
     - 支持新建任务或复用已有 `taskId`；`autoStart: false` 只建任务不启动。
     - `mode: "workflow"` 调用 `m3Services.workflowManager.start({ template: 'end-to-end', task, taskId, cwd, driverKind, inputs, commands })` 返回 `workflowRunId`。
     - `mode: "session"` 调用 `sessionService.openOrAttach` 后投递 `sessionService.prompt`，返回 `threadId` / `bindingId`。
     - 幂等：同进程按 `principalId + idempotencyKey` 合并并发/重复请求；创建任务时派生确定性 `commandId`（`workstation_launch_<sha256>`）让 Kernel 跨重启去重；同键二次调用返回原结果并标 `reused: true`。
2. **生产 ACP Facade UDS runtime**
   - 文件：`packages/acp-facade/src/uds-runtime.ts`（已加入 `plan/package-exports-contract.json` 与包 `exports` `./uds-runtime`）。
   - `apps/workstation/src/commands/acp-facade.ts` 在未设置 `WORKSTATION_ACP_FACADE_RUNTIME_MODULE` 时**默认加载该内置 runtime**，不再需要外部注入模块。
   - 关键实现点：
     - 历史用 `context.events` 分页预热内存 mirror（供 `FacadeSessionsManager` 回放与 `PromptTurnEngine.resolveHeadSeq` 同步读取）；实时事件用 `CoreUdsClient.subscribeEvents`（带 `lastSeq` 去重、断线自动重订阅）提供 `AsyncIterable` 给 replay pump 与 prompt watcher（等 `session_settled` 结算 `session/prompt` 的 `stopReason`）。
     - `sessionId` 直接使用 Core `threadId`，因此 Tern 的 `--resume <threadId>` 会走 `session/load` 回放历史并接续会话（已由跨连接集成测试验证）。
     - 权限桥：定时轮询 `gate.list({ status: 'open' })`，筛选 `kind === 'permission'` 且 `workUnitKey` 对应本连接会话的 Gate，转成 ACP `session/request_permission` 发给 Tern；用户选择后经 `unwrapPermissionResponse` 映射并调用 `gate.resolve`（参数严格匹配 `core.ts` 的 schema）。若 Gate 已在别处处理（例如 Mission Control 里点了批准），通过 `stdioServer.server.cancelClientRequest` 撤回聊天窗里的待答弹窗。
3. **CLI 命令 `workstation launch`**
   - `apps/workstation/src/commands/launch.ts`（遵循 `command` 导出自动发现，不改 `bin.ts`）。
   - 支持 `--objective` 或位置参数目标、`--cwd/--repo`、`--mode workflow|session`、`--driver`、`--isolation auto|worktree|pool|in-place`、`--autonomy A0..A4`、`--model`、`--idempotency-key`、`--no-start`。
   - 原有 `workstation task run`（M0 `RunService` kernel + `prompt.submit` 语义）未改动，保持 M0 e2e 兼容。
4. **Tern 插件原生驾驶舱升级**
   - 新增 `views/launch.luau`（加入 `plugin.toml` `modules` 与 `verify.mjs` 的 `EXPECTED_UI_MODULES`）。
   - `ui.luau` 增加首个 Tab **`New Task`**：目标多行输入（`textarea`）、工程目录 `cwd`、driver（默认 `omp-rpc`）、执行模式（`workflow`/`session`）、隔离方式元数据（`auto`/`worktree`/`pool`/`in-place`）、自治级别（`A2`/`A3`/`A4`）、「发起任务并执行」与「清空输入」按钮，以及最近一次发起结果与快捷跳转按钮。
   - `Overview` 点击任务行现在会切到 `Detail` 并拉取该任务对应会话的最近事件摘要（`thread.list` + `context.events`）。
   - `Detail` 新增「运行会话与操作」区：展示 `taskId` / 状态 / `cwd`、最近会话事件摘要、「在 Tern 原生聊天窗打开会话 (workstation-omp)」按钮（带 `--resume <threadId>` 则恢复原会话，无会话则新开一个 `workstation-omp` 会话）。同时修正了 `detail.luau` 未读 `task.objective` 导致 Goal 显示为空的问题。
   - `host.luau` 补齐 `tern.on("message")` 钩子（处理 `wb.mission_summary`、`wb.core_rpc`、`wb.review_findings` 等）与 `tern.kv.get("localBridge")` 本地连接配置回退（解决 GUI 启动的 Tern 不继承 shell 环境变量的问题）。
5. **接入用户 Tern 的 `workstation-omp` 自定义 agent**
   - wrapper：`.workbench-local/bin/workstation-acp-workstation-omp`（`0700`），显式传入 `--core-socket` 与 `WORKSTATION_HOME`，全部指向项目内隔离实例，带 `--no-spawn`，不会误拉起或写入真实 `~/.workstation`。
   - `settings.json` `agents.custom` 中在 `kimi-code`、`cursor` 之外追加了 `workstation-omp`（名称 `Workstation omp (Facade)`），写前备份在 `.workbench-local/backups/`，原子写入。原有 agent 保持不变。

---

## 3. 实测排坑记录（后续维护必须知道）

1. **Tern 的 `cx` 与命名空间是 `mlua` UserData，不是 table**
   - 源码依据：`app/tern/src/plugins/cx/mod.rs` 的 `expiring()` 返回 `AnyUserData`，`scoped()` 本身也以 `AnyUserData` 传入 `cx`。
   - 因此 `type(cx) == "table"`、`type(cx.hosts) == "table"`、`type(cx.session) == "table"`、`type(awaitable) == "table"` 在真实 Tern 中**永远为 `false`**，会让快捷键回调、`sendToHost`、`cx:render()` 静默失效。守卫统一写成同时接受 `type(v) == "table" or type(v) == "userdata"`（或使用 `newproxy` 单测模拟回归）。
   - 相对而言，`BlockDef.init/event/model` 的 `state` 和 `ev`、`tern.on("message")` 的 `ev`（含 `ev:reply`）、`WindowEvent` 的 `ev` 都是 Luau table。
2. **受控输入框必须走 `ui.attr(key, "value", val)`**
   - 插件的 `shared.applyTree` diff 只回放 `el / text / attr / classes / bind`，不回放 `ui.field`。`overview-filter` 验证过的 `ui.el` + `ui.attr("value")` + `ui.bind(key, "input")` 对 `input` 和 `textarea` 都可靠。
3. **UI 事件链路**
   - `ui.luau` 的 `event` 先过 `viewModel.encodeUiEvent`，未命中时按 `(ev.key, ev.ev, ev.value)` 透传 `ui.send`，host 侧 `BlockDef.event` 收到 `{ key, ev, value }` 后交 `decodeIntent(key, name, value)`。新控件的 key 不要撞上 `task-row-`、`gate:`、`mr-` 等已被 `encodeUiEvent` 或 MR 分支消费的前缀。
4. **无头 `tern plugin test` 的虚拟时钟陷阱**
   - 无头场景的 `wait N` 推进的是虚拟时间（毫秒级真实时间就能跑完几千毫秒），真实 OS 子进程（Node `stdio-bridge.js`）启动与 UDS 往返在真实时间上尚未完成，响应往往在 `shot` 结算阶段才回到 host；此时再 `scheduleRender` 排的 50ms 节流定时器没有后续虚拟 `wait` 就不会触发，于是截图停在首帧空数据。
   - 结论：**无头 `shot` 适合断言首帧挂载、样式与纯逻辑；真实子进程 IPC 端到端验证应使用 vitest + 真实 Core UDS + PassThrough 管道（我们的 `workstation-launch.test.ts` 与 `acp-facade-uds-runtime.test.ts` 即是，单轮 0.2s 级完成且零模型费用）**。
5. **`gate.resolve` 有两份同名 spec，生效的是 `control/core.ts`**
   - `registry` 中 `coreControlSpecs` 在前，实际 `gate.resolve` schema 为 strict：`{ gateId, choice, note?, expectedRevision?, idempotencyKey?, actionDigest? }`；`gates.ts` 中的 `gateResolveRequestSchema`（含 `source` 等字段）**不是** UDS 路由入口所用的 schema，多传 `source`/`sourceEndpoint` 会报 `INVALID_PARAMS: invalid request params for gate.resolve`。
6. **注册表方法数断言**
   - `registry` 新增方法组后，`apps/workstationd/test/m1-routes.test.ts`、`m2-routes.test.ts`、`remote-routes.test.ts` 三处对 `registry.size` 的硬编码/求和断言需同步更新（`daemon-smoke` 等使用 `rt.router.methods() === registry.methods()` 的 parity 检查会自动兜底漏注册）。
7. **快捷键与命令面板**
   - `window.luau` 绑定的 `cmd+alt+shift+m` 在终端焦点或输入法候选态下可能被终端/系统拦截；通过 `⌘K` 打开 Tern 命令面板输入 `New Mission Control` 回车是最稳定的打开方式（无头 `palette "New Mission Control"` 场景同样 100% 复现）。

---

## 4. 运行与使用手册（当前隔离实例）

所有 Core 数据都在项目内 `.workbench-local/`，不触碰 `~/.workstation`：

- Core 数据目录：`.workbench-local/workstation-home`
- Core UDS socket：`.workbench-local/workstation.sock`
- 守护进程启动脚本：`.workbench-local/start-workstation.mjs`（写出 `.workbench-local/workstation.pid` 与 `.workbench-local/workstation-info.json`）
- `workstation-omp` wrapper：`.workbench-local/bin/workstation-acp-workstation-omp`
- 一键准备/恢复脚本（不含模拟点击，仅准备环境与打印指引）：`.workbench-local/open-native-desktop.sh`

常用操作：

```bash
# 1. 在 Tern 中打开驾驶舱
#    按 ⌘K 打开命令面板 → 输入 New Mission Control → 回车
#    在 New Task 标签填写目标、工程目录后点击「发起任务并执行」
#    任务详情（Detail）里可点击「在 Tern 原生聊天窗打开会话 (workstation-omp)」

# 2. 直接在 Tern 使用 Core 托管会话
#    在 Tern 的 Agent 选择器中选「Workstation omp (Facade)」，或 CLI：
tern acp workstation-omp
# 恢复指定 Core 会话：
tern acp workstation-omp --resume <threadId>

# 3. CLI 发起任务（连接本隔离实例，均带 --socket 与 --no-spawn）
SOCK=/Users/tbd/Git/Other/Workbench/.workbench-local/workstation.sock
node apps/workstation/dist/bin.js launch --objective "修复 xxx 并跑单测" --cwd /path/to/repo --socket "$SOCK" --no-spawn
# 只建任务不执行（不调用模型）：
node apps/workstation/dist/bin.js launch --objective "草稿任务" --no-start --socket "$SOCK" --no-spawn
# 查看任务列表与健康状态：
node apps/workstation/dist/bin.js task list --socket "$SOCK" --no-spawn
node apps/workstation/dist/bin.js doctor --json --socket "$SOCK" --no-spawn

# 4. 停止 / 重启 Core（优雅退出，数据保留在隔离 SQLite）
kill "$(cat .workbench-local/workstation.pid)"
nohup node .workbench-local/start-workstation.mjs > .workbench-local/daemon.log 2>&1 &

# 5. 如需卸载 Tern 集成（不影响其他插件）
tern plugin unlink workstation
# 并从 ~/Library/Application Support/Tern/settings.json 的 agents.custom 移除 id == "workstation-omp"（备份在 .workbench-local/backups/）
```

**费用说明**：在 `New Task` 点击「发起任务并执行」（`autoStart: true`）或在 `workstation-omp` 聊天窗发送消息，都会启动真实 `omp` 会话并产生模型调用费用。纯浏览界面、`--no-start`、Mission Control 任务列表/审批查看不会调用模型。

---

## 5. 与原定目标的差距收敛与后续 Backlog

### 本轮已收敛的断层
- 从“只能看静态任务表”升级为“插件内原生发起 → Core 真正跑工作流或会话 → 详情页看状态/事件 → 一键进 Tern 原生 ACP 聊天继续 steer/审批”。
- ACP Facade 从“只有测试桩 runtime”补齐为可独立运行的生产 UDS 桥，并通过 `workstation-omp` 进入 Tern 原生聊天窗。
- 跨 harness 上下文胶囊底层（`SessionService` 的 `thread.switchDriver` / `context.preview`）与目录池/验证/MR 能力在 Core 侧已存在，桌面桥已有统一发起与 ACP 会话入口。

### 后续第三轮已完成的收敛（详见本文 §8）
- **P0 跨 harness 切换入口已落地**：`Detail` 驾驶舱已加「切换 Harness (胶囊)」按钮（`winact:switch_harness:<taskId>:<threadId>`），走 `cx:pick` 选择目标驱动 → `context.preview` 预览胶囊 token/省略统计 → `cx:prompt` 输入 `YES` 二次确认 → `thread.switchDriver` 执行切换，成功/失败均 toast 提示。
- **P0 执行引擎与账本可见性已收敛**：`workstation.launch` 默认 `mode = autonomy` 进入 `RunService` + `AutonomySupervisor`；Core 新增 `workstation.overview` / `workstation.mission` / `workstation.resources` 聚合读模型 RPC，插件新增「待你处理（Attention）」收件箱与「工作区与池」视图，详情驾驶舱展示假设账本（proposed/supported/rejected）、决策记录、工作单元、Core 独立验收记录与 `prompt.submit` 插话仲裁框（`auto/steer/interrupt`）。
- **Evidence 报告打开动作已补齐**：`evidence-open-<id>` 在 `host-store` 中处理，优先 `cx:open(reportPath)` 本地打开报告文件，否则 toast 展示证据摘要。

### 尚未完成、建议按序推进的后续项（诚实清单）
1. **P0 — 工作流（M3 `mode = workflow` 显式备选）阶段节点树呈现**
   - `Detail` 当前聚焦 `autonomy` 模式的事件摘要与 Super-agent 账本；仅当用户显式选 `mode = workflow` 时走 M3 DAG，后续如需强化该备选模式，可订阅 `workflow.subscribe` / `workflow.status` 渲染节点重试轮次与暂停/恢复/取消。
3. **P1 — 工作区隔离策略与工作流 `provision` 的真实闭环**
   - 本轮 `isolationMode` 已写入任务 `spec.labels/metadata` 与 `workflow.inputs`，但 `workspacePort`（`createWorkspaceStepPort`）目前如何按 `auto/worktree/pool/in-place` 选择隔离执行策略需要按 `directory-pool-and-parallel-mutex.md` 与 `workspace-and-tern-native-ui.md` 做针对性对齐和验证（单仓 worktree、多仓 WorkspaceSet、`FutuClient1..N` 目录池槽位锁与原地互斥锁）。发起前建议接入 `project.detect` 自动识别多仓工程并推荐隔离模式。
4. **P1 — iOS/Android 验证命令默认配置与证据回显**
   - 工作流 `verify` 节点支持通过 `commands`（`Record<string, string[]>`）注入构建/测试命令；发起台后续可基于 `project.detect` 预填 xcodebuild / gradle / baguette 验证命令，并在 `Evidence` Tab 自动按任务 `taskId` 拉 `evidence.list`（目前 `Evidence` 数据刷新可在 `host-store` 里由 `taskId` 触发拉取）。
5. **P2 — 交付到 GitLab Draft MR + CI 绿的一体化收口**
   - `mr.createDraft`、`mr.listDiff`、`mr.discussions` 与 workflow 的 GitLab delivery 策略已有模块；需把 `deliver-gitlab` 模板或工作流交付开关与 `MR` Tab 的真实数据刷新、`open native review` 串起来，确保终点为「Draft MR + 当前 headSha CI 绿，等待人工 Merge，绝不自动合并」。
6. **P2 — 远程桌面与 Runner 接入**
   - 远程安全架构（DPoP、Passkey step-up、BOLA ACL）已在 Core `remoteSubsystem` 中实现，目前本实例按本地回环模式启动（`wssEnabled: false`）。远程场景应在安全网关/Tailscale 配置下开启 WSS，并由远端 Tern 通过 `tern remote` 连接本机会话 daemon（TSP/Luau UI 天然随 pane 远程渲染），而非暴露裸 Web 页。

---

## 6. 自动化验证记录（本轮新增/执行）

全部为非 GUI、零付费模型调用：

- `apps/workstationd/test/workstation-launch.test.ts`：真实 Core UDS + 注入 `StubDriver`，验证 `workstation.launch` 的 session 模式真实投递与 `session_settled` 事件、幂等键去重（同 `taskId`/`threadId` 且不重复 prompt）、`autoStart:false`、复用 `taskId`、workflow 模式参数路由。
- `apps/workstationd/test/acp-facade-uds-runtime.test.ts`：
  1. 内存 PassThrough ACP stdio ↔ `uds-runtime` ↔ 真实 Core UDS + 真实 `ApprovalBroker/GatesService`（注入 `PermStubDriver`）：验证 `initialize`、`session/new`、普通 `session/prompt` 消息映射与 `end_turn` 结算、权限请求走通策略 `ask_user` → `gate.open` → ACP `session/request_permission` → `gate.resolve` → 驱动收到 `allow_once` → `end_turn` 且无残留 open permission Gate；第二个 Facade 连接通过 `session/load` 回放同一 Core 会话历史；清理后无残留。
  2. 直接 spawn `apps/workstation/dist/bin.js acp-facade`（不设 `WORKSTATION_ACP_FACADE_RUNTIME_MODULE`）验证默认加载内置 runtime，`initialize` 成功且 stdin EOF 后子进程退出码为 0。
- `apps/workstation/test/launch.test.ts`：`workstation launch` 自动发现、参数映射、`--no-start`、非法参数退出码 2。
- 回归与静态检查：`m1-routes`、`m2-routes`、`daemon-smoke`、`remote-routes`、CLI `cli-basic` / `commands-m1`、`tsp-panes` 全量测试通过；插件 5 个 Luau 单测套件（含新增 `launch` 意图与 `launch_submit` 测试、`newproxy` userdata 桥测试）、`verify.mjs --mode smoke`、`luau-lsp` typecheck 全绿。


---

## 7. 原生 UI 视觉重设计（2026-12-29 第二轮）

### 问题根因
此前 Luau 视图只写了 `ws-*` class 名，却在 `plugin.toml` 中**没有声明任何样式表**，所有控件退化为默认裸 HTML 样式；同时 `ui.luau` 的外壳 chrome 与各 Tab 根节点是并列的多个 `parent=""` 根，缺少统一撑满高度的工作台容器与滚动区。

### 设计与实现
- **样式表挂载**：新增 `clients/tern-plugin/styles.css` 并在 `plugin.toml` 的 `[ui.main]` 下声明 `styles = ["styles.css"]`。
- **严格作用域纪律**：Tern 插件样式表是**全局注入、不自动加前缀**的（见 Tern `docs/src/styles/index.md` “Plugin sheets are global”）。因此本文件全部规则使用 CSS Nesting 包在 `.workstation-mission-root.workstation-shell { ... }`、`.workstation-sidebar-root { ... }`、`.workstation-statusbar-widget { ... }` 三个根块内，绝不污染 Tern 主界面或终端 pane。
- **主题 token 纪律**：全部颜色、圆角、字体读取 Tern 主题 token（`--bg-2..4`、`--t1..3`、`--l1..3`、`--fill-1..3`、`--accent-ink / --accent-fill(-hover) / --accent-tint / --accent-border`、`--ok-* / --warn-* / --bad-* / --live-*`、`--sel-bg`、`--r-ctl / --r-card / --r-chip`、`--sans / --mono`），零硬编码 hex 背景。亮/暗/自定义主题（如 Dracula）自动适配。
  - 文字色相色用 `--H-ink`，实底按钮用 `--H-fill`（配白字对比度达标），浅底胶囊用 `--H-tint` + `--H-ink`。
- **单根外壳布局**：`ui.luau` 在 block 模式下统一绘制 `workstation-root`（保留 `workstation-mission-root` class 与节点 key）→ 顶部连接栏 `workstation-topbar`（品牌标 + Core 连接状态胶囊 + 刷新按钮）+ `workstation-body`（左 152px 导航 rail + 右 `workstation-main` 滚动内容区）。通过 `makeViewUi` 代理把子视图的顶层 `parent == ""` 统一映射到 `workstation-main`，因此各 Tab 切换只替换 `workstation-main` 内的子树，外壳不闪动，且直调视图函数的单测保持 `parent == ""` 行为不变。
- **信息层级与自适应**：
  - 不堆叠四宫格营销卡片，Overview 用一条扁平 hairline 遥测条 + 细线圆角任务行（左侧状态色条、中文状态胶囊、目标摘要）。
  - `New Task` 发起台采用左「目标描述」+ 右「执行契约」（分段 pill 选择器 + 实时中文说明）双栏；`Detail` 采用工作流阶段脊柱 stepper + 双栏信息卡。
  - **窄分屏自适应**：所有多列网格（发起台、详情、双列字段）改为 `flex-direction: row; flex-wrap: wrap` 配合 `flex-basis`（如 `380px` / `230px`），容器足够宽时两列并排、窄于阈值时自动上下全宽展开；卡片头允许折行但标题 `.workstation-card-title` 强制 `white-space: nowrap`。
- **控件细节**：不使用 `disabled="false"`（`stencil-css` 的 `:disabled` 仅按属性是否存在判断），改用 `.is-disabled` class + host 侧 `launchBusy` 守卫。导航按钮 key 复用 `tab-<name>`（走既有 `encodeUiEvent` → `select_tab` 通道）和 `workstation-refresh`（走既有 `refresh` 通道），零新增后端事件分支。

### 离屏视觉自验工作流（不干扰桌面）
视觉迭代使用官方无头 `tern plugin test` 在临时 `TERN_CONFIG_DIR`/`HOME` 下离屏渲染 PNG（不弹窗、不抢焦点、不连运行中的 Tern）：
- 本地脚本：`.workbench-local/preview-ui.mjs`（已 gitignore）。
- 原理：在临时复制的插件 `host.luau` 末尾包装 `def.model`，当 `WORKSTATION_UI_PREVIEW=1` 时返回一份包含多状态任务、不同风险 Gate、阶段/活动/证据数据的预览 model，按 `WORKSTATION_UI_PREVIEW_TAB` 切换 Tab 分别执行 `shot`，一次输出 light 与 dark 两张 PNG 供逐像素 review。

---

## 8. Super-agent 主入口插件实装架构（Phase 0–4，2026-12-29）

> 对应计划文档：[`../plan/tern-superagent-entry-plugin-plan.md`](../plan/tern-superagent-entry-plugin-plan.md)（§13 含完整实施清单与实测证据）。本插件现已成为 Workstation 在 Tern 内的统一主入口（原生 Luau UI + 原生窗格编排 + Super-agent 自主闭环）。

### 8.1 分层与依赖方向（逻辑 / 数据 / UI 分离）

```
┌─ Tern 原生层（Rust / stencil-ui / Session 窗口管理）────────────────────────┐
│  [[blocks]] mission → [ui.main] ui.luau（replica VM，只持 model→DOM 纯映射）│
│  tern.ui.mount(overlay.modal) → omni.luau（replica VM，Omni 浮层）          │
│  window.luau（窗口 VM，唯一持有 cx:new_block / layout:tab / pick / prompt）  │
└────────────▲──────────────────────────────▲─────────────────────────────────┘
             │ def.model(state) / def.event │ tern.ui event(ev, cx)
┌────────────┴──────────────────────────────┴─────────────────────────────────┐
│ 插件 Host / Window 逻辑层（宿主 VM Luau）                                  │
│  host.luau        组装依赖、桥接生命周期、按 pane 分实例                     │
│  src/host-store.luau  实例状态机、50ms 合并渲染、RPC 派发、账本/资源拉取、    │
│                       route_action → buildRouteUrl → cx:open               │
│  window/launcher.luau      白名单 argv / Launch / TabSpec 构造 + 窗口动作执行 │
│  window/omni-controller.luau  Omni reducer + workstation.launch 调用         │
│  window/context-collect.luau  cwd / 选区 / 目录上下文芯片采集               │
│  src/url-route.luau        tern-workstation:action/* 编解码与 action 白名单   │
└────────────▲───────────────────────────────────────────────────────────────┘
             │ 纯函数注入：decodeIntent / applyEvent / buildRouteUrl / bridge
┌────────────┴───────────────────────────────────────────────────────────────┐
│ 纯视图与纯模型层（零网络/零进程副作用）                                     │
│  views/{attention,overview,launch,detail,pool,gates,evidence}.luau + mr/*    │
│  src/view-model.luau   encodeUiEvent / decodeIntent / applyEvent / VALID_TABS│
│  views/shared.luau     beginTree / applyTree（安全 keyed reconciler）+ 格式化│
└────────────────────────────────────────────────────────────────────────────┘
```

关键约束：
- `views/*.luau` 自身不做 `require`（保持 `deps.shared` 注入），方便单测直接调用并在 Tern UI bundle 中按 manifest stem 打包。
- `ui.luau` / `omni.luau` 的 `draw` 只通过 `shared.beginTree()` 的录制器 `rec` 构造树，最后一次性 `shared.applyTree(ui, prevState, ctx)`；不在绘制中混调裸 `ui`。
- `applyTree` 严格保证 Tern `Scene`/`Document` 不变量（拓扑父先子后、全量 `gone` 子树深先删除、有子节点容器不写 `text`、先建更后 `insert` 校兄弟序），杜绝 `Scene` 非原子批次失败后的永久脱节。

### 8.2 Core 控制与读模型契约（本轮使用）

| RPC | 参数要点 | 返回要点 | 插件消费位置 |
| --- | --- | --- | --- |
| `workstation.launch` | `goal`、`mode?`（默认 `autonomy`；`workflow`/`session` 显式选）、`cwd?`、`driverKind?`、`isolationMode?`、`autonomyProfile?`、`verifyCommands?`、`protectedPaths?`、`acceptanceContract?`、`autoStart?`（默认 `true`）、`idempotencyKey?` | `{ taskId, mode, status, runId?/threadId?/workflowRunId?, reused }` | 发起台 `launch_submit`、Omni 浮层提交 |
| `workstation.overview` | `{ limit? }` | `{ attention: { total, items }, missions, ... }` | `attention` / `overview` 切页与刷新、门禁 `actionDigest` 合并 |
| `workstation.mission` | `{ taskId }` | `{ task, mode, phaseText, openGates, recentRuns, verifications, workUnits, hypotheses, decisions, budget, bindings, steerQueue, ... }` | `detail` 驾驶舱账本与插话状态 |
| `workstation.resources` | `{}` | `{ poolSlots: [...], devices: [...] }` | `pool` 目录池与设备租约视图 |
| `prompt.submit` | `{ taskId, text, mode: "auto"\|"steer"\|"interrupt" }` | `{ localPromptId, status, ... }` | 驾驶舱插话仲裁框（走 Core 插话仲裁，不抢 writer） |
| `gate.resolve` | `{ gateId, choice, expectedRevision?, actionDigest?, note?, idempotencyKey }` | `{ gateId, status, resolution? }` | Attention / Gates 批准拒绝（choice 已映射真实 optionId） |
| `context.preview` / `thread.switchDriver` | `{ threadId, targetDriverKind }` | 胶囊预览 / `{ ok, newBindingId, ... }` | Harness 胶囊切换（预览 → `YES` 确认 → 执行） |

### 8.3 窗口动作与 Tern 原生能力映射

窗口动作既可由命令面板直接触发，也可由 Block 按钮通过 `winact:` intent → `tern-workstation:action/<name>?...` → `cx:open` → `tern.route.link` → `launcher.executeWindowAction` 作用于**发送该事件的当前窗口**：

| 动作 `action` | 实现方式 | 状态 / 验证情况 |
| --- | --- | --- |
| `open_cockpit` | `cx:new_block("workstation.mission", args, how)`（默认 `tab`） | 单测 + smoke 已验 |
| `open_split` | `cx:new_block(..., "beside", { target, dir, ratio, focus = true })`（`dir` 支持 `left/right/up/down`） | 真实无头 replica 点击验证：同 Tab 左右/上下分屏且两 pane 各自独立 Tab |
| `open_warroom` | `cx.layout:tab({ split="right", ratio=0.4, [1]=Cockpit, [2]={ split="down", [1]=workstation-omp 聊天, [2]=shell } }, { focus=true })` | `openChat=false` 离屏截图验证三叶布局；默认聊天叶跑 `tern acp workstation-omp`（未在测试拉起） |
| `open_float` / 下方分屏按钮 | `cx:new_block(..., "beside", { dir="down", ratio=0.42 })` | 真实无头点击验证三窗格布局（避免 PiP/glimpse 对复杂面板定位不稳定） |
| `open_new_window` | 写 `tern.kv.workstationPendingNewWindowLaunch`（20s TTL）→ `cx:command("new_window")` → 新窗口 `window_start` 消费后 `new_block` | 逻辑实现 + 单测；跨 OS 窗口生命周期待用户桌面点验 |
| `open_chat` | 优先离散 argv `tern new tab/split ... -- <ternExe> acp workstation-omp [--resume threadId]`（`tern.process.run`） | argv 白名单与单引号转义单测已验 |
| `switch_harness` | `cx:pick` → `context.preview` → `cx:prompt`（输入 `YES`）→ `thread.switchDriver` | 代码路径与 RPC 参数核对；真实模型会话未触发 |

其它入口：
- 命令 `open_mission`（`Workstation: Open Mission Control`，快捷键 `cmd+alt+shift+m`）：整页 Tab 打开主入口（默认首页「待你处理」）。
- 命令 `open_omni`（`Workstation: Open Omni Composer`，快捷键 `ctrl+alt+space`）：呼出居中 Omni 浮层，自动附带当前目录/选区等上下文芯片，默认 `autonomy` 提交并可勾选「执行并开作战室」。
- 命令 `open_attention`、`open_warroom_tab`、`open_cockpit_new_window` 同步注册。
- `tern.chrome.widget("workstation-superagent")`：进行中任务数 / 待审批数角标与展开卡片。
- `tern.git.line_item` / `tern.git.file_item`：diff 选中行或文件右键「交给 Workstation 处理…」→ 预填目标与文件/行号上下文芯片打开 Omni。

### 8.4 用户在自己 Tern 桌面中的启用与连接（由用户手动执行，工具不代操作屏幕）

当前环境已经就绪的事实（本轮已核实）：
- 插件以 `tern plugin link` 方式直接链接到本仓库 `clients/tern-plugin`，Tern 会读取链接目录的最新源码与样式。
- 插件配置文件 `~/Library/Application Support/Tern/plugin-data/workstation/kv.json` 已包含 `localBridge`，且 `socketPath` 正指向本轮重启并验证过的隔离 Core socket：`/Users/tbd/Git/Other/Workbench/.workbench-local/workstation.sock`（`bridgePath` 指向 `packages/protocol/dist/stdio-bridge.js`，`nodePath` 已配置）。该隔离 Core 已在最新 `dist` 上运行并通过在线 UDS 验证。

用户只需在 Tern 中执行（或由用户在终端运行）：
```bash
tern plugin reload workstation
```
（若环境需要重新准备 `localBridge`、`workstation-omp` 自定义 agent 或重新 link，可手动运行 `.workbench-local/open-native-desktop.sh`，它会备份 `settings.json` 后写入配置并 reload 插件。）

也可以用环境变量覆盖 socket（优先级高于 `kv.json`）：启动 Tern 前导出 `WORKSTATION_CORE_SOCKET=<你的Core ws.sock路径>` 或 `WORKSTATION_CORE_SOCKET=...`。注意 `tern.kv` 是按插件命名空间隔离的，在其他插件 VM 里调用 `tern.kv.set` 不会写入 `workstation` 插件的 kv。

日常使用入口：
- `⌘K` 搜 `Workstation: Open Mission Control`（或按 `cmd+alt+shift+m`）整页打开主工作台；左侧导航在「待你处理 / 任务矩阵 / 新建任务 / 单任务驾驶舱 / 工作区与池 / 门禁列表 / 验证证据 / 合并请求」间切换。
- `ctrl+alt+space`（或命令面板 `Workstation: Open Omni Composer`）随时呼出居中 Omni 浮层下达目标（默认 `autonomy` 自主验收+自修复闭环，自动附带当前目录/选区等上下文芯片）。
- 任务矩阵行内按钮可一键「作战室 / 分屏 / 新窗口 / 原生会话」；详情页可切 Harness（胶囊交接）、看假设与验收账本、运行中插话；Git diff 行/文件右键可把选中代码交给 Workstation 处理。
