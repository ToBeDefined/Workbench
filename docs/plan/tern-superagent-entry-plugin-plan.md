# Workstation Tern 主入口插件重设计计划（Super-Agent 驱动）

> **【架构替代说明 · 2026-12-30】** 本计划属于历史演进记录。当前已改为直接以纯 Rust `workstation-server` + MyGo 原生桌面 App 实现（TS 旧代码已移除，`plan/` 历史任务 DAG 基线作为只读档案保留）。现行实施记录见 [`./rust-mygo-direct-replacement-plan.md`](./rust-mygo-direct-replacement-plan.md)，架构总纲见 [`../architecture/rust-server-mygo-native-architecture.md`](../architecture/rust-server-mygo-native-architecture.md)。

> **版本 / 日期**：v1.1（Phase 0–4 已实施并完成离线自验），2026-12-29  
> **定位**：将现有 `clients/tern-plugin` 从“一个展示任务列表与简单发起表单的插件”彻底重设计为 **Workstation 在 Tern 中的主入口插件（Super-Agent Cockpit & Native Orchestrator）**。  
> **阅读约定**：本文所有 Tern 接口签名均已对照本机 Tern 源码类型声明（`app/tern-plugins/types/tern.d.luau`）与 CLI 帮助核实；Super-agent 机制与数据模型均对照 [`../architecture/super-agent-autonomy-design.md`](../architecture/super-agent-autonomy-design.md)、`apps/workstationd/src/services/run-service.ts`、`apps/workstationd/src/autonomy/supervisor.ts` 和 `packages/kernel/src/state.ts` 核实，不凭概念臆造。  
> **范围纪律**：本计划是独立的新插件演进计划，**不修改已完成的历史 154 任务 DAG 基线**（`plan/tasks/M*.json` / `.plan-state.json`），**不修改任何已应用 SQLite 迁移文件字节**；优先零新表，直接复用 Kernel 事件溯源投影与现有表。后续若需并入正式任务 DAG，通过统一的计划生成脚本一次性变更并校验。

---

## 1. 现状诊断：为什么现在的插件既不是“Tern 主入口”，也不像“Super-agent”

### 1.1 执行引擎三分裂，真正的 Super-agent 闭环被绕开（最关键问题）

当前 Core 并存三条执行路径，语义完全不同：

| 执行路径 | 入口 RPC | 底层驱动 | 是否带 Super-agent 自主闭环（独立验收/防作弊/假设账本/自修复） |
| --- | --- | --- | --- |
| **M0 `RunService` + `AutonomySupervisor`** | `task.create` → `prompt.submit`（或 `run.start`） | `RunService.localSessionHost`（omp driver）+ 任务隔离 worktree | **完整具备**。settle 后进入 `autonomySupervisor.startSupervision`（`run-service.ts:1995`）：交叉核对自报交账与 `git diff`、防篡改扫描与保护路径还原、Core 独立 JobRunner 验收并产出绑定 treeHash 的证据、失败分诊（`infra_env`/`product_code`）、写 `hypothesis_recorded` 失败账本、`detectStagnation` 停滞检测与最佳检查点回滚、≤4 KiB 修复证据包回投同会话、插话仲裁（`steer`/`queuedPrompts`/`interrupt`）与预算上限。 |
| **M3 `WorkflowManager` 固定 DAG** | `workflow.start`（`template: 'end-to-end'`） | `sessionService` agentRunner（多角色 profile）+ JobRunner | 按固定 IR 节点推进（`intake/spec/plan/plan_critic/provision/write/verify/review`）与 `workstation_outcome_report` 交账；不走 `RunService.kernelState` 的假设账本与 M0 `AutonomySupervisor` 循环。 |
| **M1 `SessionService` 交互会话** | `thread.open` + `thread.prompt`（及 ACP Facade `workstation-omp`） | 托管 driver 会话 + 跨 harness 上下文胶囊 | **无独立验收监督循环**。它是交互式多轮对话、steer、跨 harness `switchDriver` 胶囊交接和 ACP 桥的基础通道。 |

**前一轮的偏差**：新加的 `workstation.launch` 中 `session` 模式直接调了 `SessionService.prompt`（裸会话直跑，**绕过独立验收与自修复**），`workflow` 模式走了 M3 DAG，导致用户在插件里点「开始执行任务」启动的并不是我们设计的 Super-agent 自主闭环。这是“看起来不像 Super-agent”的根本结构性原因。

### 1.2 Super-agent 账本已在 Core 内，但客户端完全读不到

`RunService.kernelState`（`packages/kernel/src/state.ts`）通过 Kernel 命令事件溯源维护并重启重放恢复：

- `state.workUnits`（`WorkUnitRecord` 集合，含依赖、状态、写冲突串行）
- `state.hypotheses`（`HypothesisRecord` Map，含 `rejected` 已证伪方案）
- `state.decisions`（`DecisionRecord` Map，决策账本）
- `state.plans`（`Map<taskId, TaskPlanRecord>`，含计划版本号 / CAS）
- `state.gates`（含 **`actionDigest`**，`kernel/src/state.ts:108`，用于防 TOCTOU“批 A 执行 B”）

但现有 RPC 中：

- `task.list` 只读 SQLite `tasks` 表；
- `task.get` 只返回 `{ task, recentRuns, openGates }`；
- `events.subscribe` / `context.events` 是原始事件流，要求 Luau 客户端自己分页拉几百上千条事件再折叠出账本——在 50ms 窗口预算和慢速流式下既慢又不稳。

### 1.3 审批 `actionDigest` 链路不完整（安全缺口）

`AutonomySupervisor` 为人工验收项打开绑定了 `actionDigest` 的 Gate（`supervisor.ts:399-405`），`core.ts` 的 `gate.resolve` 支持可选 `actionDigest` 并核对一致性。但目前插件 `Gates` 视图与 ACP Facade 权限桥都只传 `gateId + choice`，**没有从 `kernelState.gates` 读取并回传 `actionDigest`**，也没有在界面上向用户展示“你批准的究竟是不是这份代码/这个动作指纹”。重设计必须把 digest 核对作为一等公民。

### 1.4 缺 Tern 原生窗口编排能力，入口被动

- 目前打开会话只是拼 `tern new tab -- ... tern acp workstation-omp` 子进程命令，没有使用 `WindowCx` 原生接口：
  - 不能在**新独立 Tern 窗口**打开驾驶舱；
  - 不能在指定 pane 的 `right/down/left/up` 方向按比例 split，或做浮动块（`float`）、停靠停放（`park`/`unpark`）；
  - 不能一键创建多叶布局的“作战室 Tab”（左控制面板 + 右上会话 + 右下验证终端）；
  - 没有全局任意位置的 **`overlay.modal` 快速发起浮层（Omni）**，不能自动把当前文件、选中文本、当前 diff 或正在跑的 agent 会话作为任务上下文；
  - 没用上 Tern 原生的 `cx:pick` 选择器、`cx:prompt` 输入框、系统通知点击回跳、widget bar 组件和 git diff 右键菜单。

---

## 2. 产品定位与目标形态

### 2.1 一句话定位

**让 Tern 成为 Workstation Super-agent 的桌面身体：用户在任何位置按一下快捷键就能下达目标（自动带上当前工程/文件/选区上下文），后台 Super-agent 按完整自主闭环自行分析、设计、实现、独立验收、分诊自修复，平时不打扰人；只有需要人裁决、或用户主动想看时，一键在当前分屏、多叶作战室 Tab、浮动窗或独立 Tern 窗口展开实时账本与原生会话。**

### 2.2 四条核心产品原则

1. **闭环为默认，诚实区分模式**
   - 默认执行引擎是 `RunService` + `AutonomySupervisor` 的 **Super-agent 自主闭环**（`task.create` + `prompt.submit`），确保每一次“开始执行任务”都走独立验收、假设账本和自修复。
   - 界面显式区分三种执行模式：`自主闭环（推荐）`、`阶段流水线（Workflow DAG）`、`交互直跑（裸会话，无独立验收）`——绝不把裸会话标成自主任务去骗用户。
2. **注意力优先（Attention-first）**
   - 主入口首屏不是平铺所有任务，而是 **“待你处理（Needs You）”收件箱**：聚合待审批 Gate（标风险、digest、超时策略）、防篡改拦截、基础设施失败暂停、预算耗尽、语义停滞待裁决、验收通过可交付 MR 等真正需要人做决策的事项。
   - 系统自动分诊、自动重试、正常推进的过程默认折叠为进度信号，不轰炸用户。
3. **处处原生，随点随开（Native Everywhere）**
   - 窗口、分屏、浮动块、多叶 Tab、原生 diff Review、行内批注、文件跳转、内嵌浏览器、原生 picker/prompt、系统通知、widget bar 全部直接走 Tern `WindowCx` / `tern.*` 原生接口，而不是用 HTML/裸按钮去模拟。
4. **逻辑、数据、UI 严格分离**
   - UI（受限 `ui.luau` 树）只做纯渲染；数据聚合与领域判断在 Core RPC 与插件 host 纯 TS/纯 Luau 逻辑层完成；Tern 窗口动作封装在单一 `window/launcher` 模块中，纯参数构造可单测。

---

## 3. Super-agent 能力 → 插件视图 → Tern 原生能力映射矩阵

| Super-agent 能力（来源） | Core 数据 / RPC 现状 | 插件呈现与交互 | 调用的 Tern 原生能力 |
| --- | --- | --- | --- |
| **目标契约与预算**（`TaskSpec.objective / acceptanceContract / protectedPaths / autonomyProfile / budget`） | `task.create` 支持完整 `TaskSpec` | Omni 浮层 / 新建任务表单：目标、验收命令或标准、保护路径、自治级别、预算上限；自动带上当前 cwd 上下文 | `overlay.modal` 浮层；`cx.session:selection`（选中文本）、`cx.session:focused`（当前 pane）、`cx.layout` |
| **计划与工作单元 DAG**（`state.plans[taskId]`、`state.workUnits`、`plan_activated`/`plan_patched`、`hotspotFiles` 自动串行） | 在 `kernelState` 中，需聚合 RPC 暴露 | 计划版本号徽标、Work Unit 状态列表（依赖、热点文件串行标记、状态胶囊） | `ui` 列表树原生渲染；点击工作单元打开对应文件块 |
| **假设账本**（`state.hypotheses`，失败时写 `rejected` 防重走死路） | `kernelState.hypotheses`（事件 `hypothesis_recorded` / `hypothesis_updated`） | 假设账本卡片：假设文本、状态（提议/已证实/已证伪）、关联证据与轮次；已证伪项淡色删除线并标“已排除” | 原生文本树 + 状态 badge（样式表作用域 `.ws-*`） |
| **决策账本**（`state.decisions`，`decision_recorded`） | `kernelState.decisions` | 决策日志折叠区：时间、决策摘要、理由 | 原生折叠列表（`collapsed` / 展开状态 reducer） |
| **独立 Oracle 验收与防作弊**（`verification_started` / `verification_completed`：`status` ∈ `passed`/`failed`/`infrastructure_error`/`anti_cheat_rejected` 等，`triageCategory`，`protectedViolations`，`criteriaResults`，`treeHash`） | 持久化于 `events` 表与 run 状态；聚合 RPC 读最近验收摘要 | 验收证据矩阵：按 criterion 显示 pass/fail、绑定 treeHash 与当前 treeHash 是否一致（fresh/stale）、`anti_cheat_rejected` 红色拦截横幅、基础设施错误标记“代码 0 改动” | 证据矩阵卡片；点击打开测试日志终端块或报告文件 |
| **自修复阶梯与检查点回滚**（`maxRepairRounds`、`checkpoint_created`/`checkpoint_restored`、`detectStagnation` 空转/同签名/乒乓/退化） | `kernelState` run / checkpoint 记录 + 事件 | 修复进度（第 k / maxRepairRounds 轮）、回滚轨迹条（回滚到最佳 checkpoint 时明显标出）、停滞干预状态 | 阶段脊柱 + 轮次胶囊 |
| **插话仲裁（Steer / Queue / Interrupt）**（`RunService.submitPrompt`：`mode: auto\|steer\|interrupt`、`queuedPrompts` 合并、settle 抑制） | `prompt.submit` RPC **已实现**（支持 `taskId`/`runId`/`threadId` 与 `mode`） | 单任务驾驶舱内建原生插话框：输入文本 + 三档模式选择（自动排队 / 立即插话 steer / 打断重来 interrupt）；显示当前回合是否进行中与已排队条数 | 内建输入框或 `cx:prompt` 快捷弹窗；插话结果 toast 显示 `queued` / `steered` / `accepted` |
| **审批门禁与 TOCTOU 防护**（`GatesService` / `kernelState.gates`、超时策略、`actionDigest`） | `gate.list` / `gate.resolve`；`actionDigest` 需补暴露与透传 | Attention 收件箱与 Gates 视图：策略理由、风险、影响命令/文件摘要、`actionDigest` 短指纹核对、备注；审批支持批量低风险处理 | 状态栏 `statusbar.popover` 快捷审批浮层；Tern 原生聊天窗 `session/request_permission`（`workstation-omp`）双端同步 |
| **跨 Harness 只读会诊**（`AdvisoryConsultPort`：`critic` 只读角色、`rejectedHypotheses` 禁重复、预算硬顶） | `AutonomySupervisor` 预留注入点；Core 已有 `sessionService` 多 driver | 单任务「请求第二意见会诊」入口：显示会诊状态与返回的 `rootCauseHypothesis / suggestedApproach / confidence` | 打开只读会诊结果 block / Markdown 视图 |
| **跨 Harness 写者切换与胶囊交接**（`SessionService.switchDriver` + `compileCapsule`） | `thread.switchDriver` 与 `context.preview` RPC **已实现** | 「切换 Harness」：先 `cx:pick` 选目标驱动（omp / 其他已配置驱动），弹出胶囊预览（估算 token、压缩丢弃条数 `omittedCount`），确认后执行 `thread.switchDriver` | **`cx:pick`** 原生搜索选择器（分组、图标、模糊搜索） |
| **多工作区隔离与目录池互斥**（`pool.*` 目录池、worktree、四层锁顺序：writer lease → 目录槽位 → 设备租约 → 编译 lane） | `pool.list/import/inspect/admit/drain/disable/reconcile`、`project.detect` RPC **已实现** | 「工作区与资源」页：每个工程目录/池槽位的状态（空闲/租用/排空中/隔离）、持有者 taskId、锁等待（`queued_resource`）解释；支持手动导入与槽位回收 | 在池中槽位目录打开代码文件块或终端块 |
| **iOS / Android 设备池与验证**（一任务一模拟器 clone、L1/L2/L3 分级清理、`device.lease`） | `device.list/lease/release`、`verify.start/status`、`evidence.list` RPC **已实现** | 设备租约视图（iOS UDID / Android AVD、租约归属任务、回收状态）；对当前任务手动触发重跑验证按钮 | 打开终端块显示实时构建/验证日志（`cx.layout`） |
| **GitLab Draft MR + CI 绿与 Review**（`mr.*`、headSha 精确 CI 绑定、review findings、人工 Merge 终点） | `mr.createDraft/get/listDiff/getFileDiff/discussions/reply/listPipelines` RPC **已实现** | ChangeSet 矩阵（各仓 MR、hasChanges 过滤、headSha 与 CI 状态、链接矩阵）+ findings 列表（采纳派修/忽略/回复） | **Tern 原生 Review diff** + `cx.git:annotate` 行内批注 + `tern.git.file_item` / `tern.git.line_item` 右键菜单「派修选中行」；`cx:open` 在内嵌浏览器打开 MR 网页 |
| **Runbook 两段自学习**（verified-pass 且 CI 绿后提炼候选 → 试跑晋升 active） | 设计在 §11.4，属后续增强 | 任务完成后若提炼出 Runbook 候选，显示“运行经验候选（待验证）”标识 | 列表徽标 |

---

## 4. 执行引擎收口设计（Core 内部收敛，对 UI 统一）

### 4.1 统一 `Mission` 读模型，对插件屏蔽三套内部存储

插件**绝不**自己分别调 `task.list`、`workflow.status`、`thread.list` 再手工 merge。在 Core 新增 3 个聚合只读 RPC，把三种来源映射成一致的 `MissionSummary` / `MissionDetail`（Luau 端只读视图模型）：

- **`workstation.overview`**（`LOCAL_READ_SCOPE`）→ 一次 UDS 往返返回驾驶舱首屏全部数据：
  ```
  {
    generatedAt: number,
    attention: {                        // 注意力收件箱：需人介入事项聚合（已排序）
      total: number,
      items: Array<{
        id, kind: 'gate' | 'anti_cheat' | 'infra_paused' | 'budget' | 'stagnation' | 'mr_ready',
        severity: 'critical' | 'high' | 'medium' | 'low',
        taskId?, gateId?, runId?, title, summary,
        riskClass?, actionDigest?, timeoutPolicy?, openedAt?
      }>
    },
    missions: Array<MissionSummary>,    // 每个任务含 mode('autonomy'|'workflow'|'session'), status, phaseText,
                                        // activeRunId?, threadIds, openGateCount, repairRound, maxRepairRounds?,
                                        // acceptanceVerdict?, treeHash?, workspaceMode?, cwd?, costUsd?, updatedAt
    poolSummary: { totalSlots, leasedSlots, idleSlots, quarantinedSlots },  // 目录池摘要（读 poolRuntime/pool SQL）
    supervisor: { activeSupervisions, activeVerificationJobs }             // 读 runService.autonomySupervisorStats
  }
  ```
- **`workstation.mission`** `{ taskId }`（`LOCAL_READ_SCOPE`）→ 单任务完整账本快照（直接读内存 `runService.kernelState` Map 与 SQLite 轻量查询，毫秒级返回）：
  ```
  {
    task, runs, openGates: [..., actionDigest?],
    plan: kernelState.plans.get(taskId) ?? null,        // 含版本号
    workUnits: WorkUnitRecord[]（本任务）,
    hypotheses: HypothesisRecord[]（本任务，含 rejected）,
    decisions: DecisionRecord[]（本任务）,
    verifications: [最近 N 条 verification_completed 事件 payload 摘要（含 treeHash/criteriaResults/antiCheatFindings）],
    checkpoints: [checkpoint 摘要（commit/treeHash/round/label）],
    steerQueue: { queuedCount, turnInFlight },         // 直接读 runService 的队列状态
    threads: [相关 threadId / bindingId / driverKind / status],
    workflowRun: workflow 模式下附带 { runId, status, nodesSummary? }
  }
  ```
- **`workstation.resources`**（`LOCAL_READ_SCOPE`）→ 聚合目录池槽位（`pool.list` / `pool.inspect`）、设备租约（`device.list`）与活跃 worktree 绑定关系，供「工作区与资源」页一次加载。

> **实现位置**：写在 Core 新文件 `apps/workstationd/src/services/mission-read-model.ts`（纯聚合函数，接收 `runService` / `gatesService` / `db` / `poolRuntime` 依赖，纯输入输出，可用 vitest 直接单测）。`kernelState` 当前在 `RunService` 上是 `private readonly kernelState`，需为 `RunService` 增加**只读快照访问方法**（例如 `getAutonomyLedgerForTask(taskId)` / `getAttentionSources()`），禁止插件或路由直接改 `kernelState`。

### 4.2 统一发起入口 `workstation.launch` 修正（对齐真实执行语义）

更新 `workstation.launch` 请求 `mode` 枚举与默认行为（保留向后兼容映射）：

- `mode` 支持：
  - **`'autonomy'`（新默认值，Super-agent 自主闭环）**：
    1. `rs.createTask({ spec })`，其中 `spec` 携带 `objective`、`autonomyProfile`、`cwd`、`acceptanceContract`（由请求显式传入，或根据工程类型/命令映射自动生成默认验收 criteria 与 `protectedPaths`）、预算 `budget`；
    2. 调 **`rs.submitPrompt({ taskId, text: goal })`**（走 `RunService` → Kernel `run.start` → outbox 投递 → settle 后进入 `AutonomySupervisor` 完整监督循环）。
    3. 返回 `{ taskId, mode: 'autonomy', runId, status }`。
  - `'workflow'`：走现有 M3 `workflowManager.start`（界面标注为「阶段流水线」，适用于明确的多角色 DAG 流程）。
  - `'session'`：走 `SessionService`（界面明确标注「交互直跑（仅对话执行，不自动独立验收）」，不再默认推荐）。
  - 旧值 `'autonomy'` 兼容旧调用（原默认 `workflow` 在插件 UI 层改为默认 `autonomy`；若保留旧客户端兼容可将 RPC `mode` 缺省值设为 `autonomy` 并记录迁移说明）。

### 4.3 监督运行中会话如何与 Tern 原生聊天窗协同（重要接缝）

`AutonomySupervisor` 监督的会话由 `RunService.localSessionHost` 持有 writer lease。如果在 Tern 里用 `workstation-omp`（ACP Facade → `SessionService`）直接对**同一个正在监督执行的会话**发送 prompt，会发生写者冲突或绕过 `queuedPrompts` 仲裁（这正是 `SessionService` 里 `WORKTREE_BUSY: already has an active writer` 检查存在的意义）。

因此采用**分权清晰的双通道策略**：

1. **监督执行期的标准控制通道 = `prompt.submit`（Core 插话仲裁）**
   - 插件 Mission Cockpit 内建插话输入框，调 `prompt.submit({ taskId, text, mode: 'auto' | 'steer' | 'interrupt' })`。
   - 100% 尊重监督循环：`interrupt` 会设置 `suppressNextSettle` 避免误判验收；回合进行中 `auto` 入队并在 settle 前合并 flush，绝不提前判 `done`。
   - 同时在 Mission Cockpit 中提供实时事件/消息流只读镜像（从 `workstation.mission` 的最近事件 + `events.subscribe` 推送）。
2. **Tern 原生 ACP 聊天窗（`workstation-omp`）用于两类场景**
   - 独立交互会话（用户直接跟 Core 托管会话对话，不经 `RunService` 监督）。
   - **监督任务的只读观察 / 非并发接管**：在插件上提供「打开关联会话视图」。对监督中的会话，默认用只读事件流 pane（不抢 writer）；若用户明确要在 Tern 原生聊天窗中接管对话，插件先显式 `run.cancel`（暂停监督循环并释放 writer）或提示确认后切换为会话模式再继续，**绝不静默抢写者锁**。
   - 同时在 `uds-runtime.ts`（ACP Facade）补 **只读模式 / `session/load` 只读订阅**能力的明确文档说明，并在权限桥 `gate.resolve` 中对携带 `actionDigest` 的 Gate **自动带上 `gate.meta`/`kernelState` 对应的 digest**（P0 安全修复，见 §7）。

---

## 5. Tern 主入口插件的信息架构与界面设计

### 5.1 五层原生入口（组成“Tern 主入口”）

```
                         ┌──────────────────────────────────────────┐
   任意 Tern 位置         │  ① Omni 呼出浮层 (overlay.modal)          │  默认快捷键：Ctrl+Alt+Space（可改）
   (代码/终端/Diff/会话) ─▶│  输入目标 + 上下文 chips + 执行模式选择     │  Esc / 点击外部自动关闭
                         └─────────────────┬────────────────────────┘
                                           │ workstation.launch(mode='autonomy')
                                           ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│  ② 主驾驶舱块 workstation.mission（全 Tab 形态） + ③ 常驻侧边栏 / 状态栏入口      │
│   - 待你处理 (Attention Inbox)   - 任务矩阵 (Missions)   - 工作区与池 (Pool)    │
│   - 交付与 MR (Delivery)         - 上下文与设备 (Context)                       │
└──────────────────────────────────┬───────────────────────────────────────────┘
                                   │ 用户点击「作战室」/「分屏」/「新窗口」/「浮动窗」
                                   ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│  ④ 多形态原生作战视图（全部基于 cx.layout / cx:new_block / cx:command 原生开启） │
│   - 三叶作战室 Tab：左 Mission Cockpit │ 右上会话/只读流 │ 右下验证终端/日志      │
│   - 任意方向分屏 (right/down/left/up + ratio) │ 浮动块 (float) │ 停放 (park)     │
│   - 独立新 Tern 窗口 (cx:command("new_window") + 按 window_key 定向打开驾驶舱)   │
└──────────────────────────────────────────────────────────────────────────────┘
                                   ▲
                                   │ 后台关键节点到达（需审批 / 防篡改拦截 / 预算耗尽 / 验收全绿可交付）
┌──────────────────────────────────┴───────────────────────────────────────────┐
│  ⑤ 被动触达通道：系统通知 (cx:notify，点击回跳聚焦任务 pane) + widget bar 原生组件 │
│     (tern.chrome.widget，hover card 显示待审批摘要，点击呼出待你处理视图)         │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 界面线框设计

#### A. Omni 快速发起浮层（`overlay.modal`，独立 `[ui.omni]` bundle）

```
┌────────────────────────────────────────────────────────────────────────────┐
│ ✦ 向 Workstation 下达任务                                         Core ● 在线 │
├────────────────────────────────────────────────────────────────────────────┤
│ 上下文已附带（可点 × 移除）：                                                 │
│ [📁 FutuClient1 (git repo)] [📄 DiscountCalculator.swift:42] [✂ 选中 12 行]  │
├────────────────────────────────────────────────────────────────────────────┤
│ ┌────────────────────────────────────────────────────────────────────────┐ │
│ │ 要达成什么目标？例如：修复这个优惠券计算边界并跑 iOS 结算回归…              │ │
│ │                                                                        │ │
│ └────────────────────────────────────────────────────────────────────────┘ │
│                                                                            │
│ 执行：[自主闭环 (独立验收+自修复)]  [阶段流水线]  [交互直跑]                    │
│ 隔离：[worktree] [目录池] [原地互斥]        自治：[A2] [A3] [A4]             │
│ 验收：默认工程测试命令（可编辑）…                                             │
├────────────────────────────────────────────────────────────────────────────┤
│ Enter 下达任务（⌘Enter 下达并打开作战室 Tab）           Esc 取消   [开始执行] │
└────────────────────────────────────────────────────────────────────────────┘
```

- 上下文来源（在 window 侧 `openOmni` 时同步采集，纯本地 <50ms）：
  - 当前焦点 pane 的 `cwd`（`cx.session:focused` / `PaneInfo`）与 repo root；
  - 用户在任意代码块/diff 里选中的文本（`cx.session:selection(nil, { max_chars: 4000 })`）；
  - 用户在文件块中当前文件路径（`PaneInfo` 的标题/cwd 解析，或通过 `cx.session:read` 轻量摘要）；
  - 若当前焦点是一个 Agent 块（`cx.agents.list()` 匹配 pane），可勾选「基于当前会话继续」。
- 快捷键约定：`⌘Enter`（提交并在当前窗口右侧 split 打开 Mission Cockpit）与 `Enter`（提交并 toast 提示已受理，留在当前工作上下文）——由于受限 bundle 键盘事件支持 `keydown`，在 `event` 中处理并返回。

#### B. 主驾驶舱块（`workstation.mission`，四种主 Tab）

```
┌───────────────────────────────────────────────────────────────────────────────────┐
│ ✦ Workstation Command Center                         ● Core 已连接   监督 2 · 验证 1  ⟳ │
├──────────────┬────────────────────────────────────────────────────────────────────┤
│ ▸ 待你处理 (3)│  待你处理                                            [全部按策略处理] │
│   任务矩阵   │  ┌──────────────────────────────────────────────────────────────┐ │
│   工作区与池 │  │ ⚠ 高风险权限门禁                        待裁决 2m · A4 · #a91f…  │ │
│   交付与 MR  │  │ 允许 git push --force-with-lease 到 workstation/task-8a10b3             │ │
│   上下文设备 │  │ 影响：远端分支 workstation/task-8a10b3 将被覆盖   [备注…        ] [批准] [拒绝] │ │
│              │  └──────────────────────────────────────────────────────────────┘ │
│              │  ┌──────────────────────────────────────────────────────────────┐ │
│              │  │ ⛔ 防篡改拦截（已自动暂停）                  task_8a10b3 · 不自动重试 │ │
│              │  │ 受保护测试文件 tests/checkout.spec.ts 在运行中被修改，已还原基线字节。 │ │
│              │  │ [查看 Diff] [查看现场 worktree] [人工确认恢复任务]                 │ │
│              │  └──────────────────────────────────────────────────────────────┘ │
│ 任务统计     │  ── 验收通过 · 等待交付（Draft MR + CI 绿，不自动合并）──               │
│ 运行中   4   │  [打开作战室] [新窗口盯盘] [分屏查看] [浮动窗]                          │
│ 监督中   2   │                                                                    │
└──────────────┴────────────────────────────────────────────────────────────────────┘
```

- `任务矩阵`：所有 Mission（含三种 mode 标识），每行右侧内嵌 4 个快捷布局动作：`详情`、`作战室`、`分屏`、`新窗口`。
- `工作区与池`：目录池槽位卡片（`FutuClient1..N` 各自状态、当前持有者任务、租约时长）+ 隔离互斥锁表 + 设备租约列表；提供「导入本地目录到池」「回收空闲/排空槽位」操作（走 `pool.import` / `pool.drain` 等现有 RPC）。
- `交付与 MR`：跨仓 ChangeSet 链接矩阵、按 `hasChanges` 过滤说明、每个 MR 的 `headSha`、CI 状态（只认当前 headSha）、“打开原生 Diff 批注”与“在 Tern 浏览器打开 MR”两个按钮。
- `上下文与设备`：会话列表、胶囊预览查看（`context.preview` 渲染 Markdown）、设备租约占用。

#### C. 单任务 Mission Cockpit（在 `workstation.mission` 传入 `args = { taskId }` 时渲染的单任务深度视图）

```
┌───────────────────────────────────────────────────────────────────────────────────┐
│ ← 返回矩阵   结算页优惠券重复抵扣修复        [自主闭环·监督中]   [⏸ 暂停] [✖ 取消]      │
├───────────────────────────────────────────────────────────────────────────────────┤
│ 目标契约：修复优惠券并发抵扣…  验收：3 criteria（2 绿 1 待跑） · 保护路径 2 项 · A2   │
│ 理解 ─── 规格 ─── 计划(v3) ─── 实现 ─── ●验证(第 2/3 轮) ─── 交付                       │
├───────────────────────────────────────┬───────────────────────────────────────────┤
│ ▸ 计划与工作单元（版本 3）              │ ▸ 假设账本（3）                           │
│  ✔ W1 定位计算入口        done        │  ✖ 假设1：并发锁未加（已证伪 · 第1轮失败）  │
│  ▶ W2 修复幂等扣减        running     │  ✔ 假设2：缓存 key 未含 skuId（当前采纳）    │
│  ○ W3 iOS 结算回归        pending     │  ○ 假设3：浮点精度舍入（备选未试）          │
│ ▸ 验收证据（绑定 treeHash 31ab…）       │ ▸ 决策记录（2）                            │
│  ✔ 单测 jest              fresh      │  · 拒绝改 public API，改内部幂等表          │
│  ▶ iOS 模拟器冒烟         running     │                                           │
│  ⏸ Android 回归           queued_res │                                           │
├───────────────────────────────────────┴───────────────────────────────────────────┤
│ 实时插话（监督仲裁保护，不会提前判完成）：                                             │
│ (●) 自动排队/auto   ( ) 立即插话 steer   ( ) 打断重来 interrupt                        │
│ [ 输入补充指令或纠正方向…                                      ] [发送插话]            │
│ 当前回合：进行中 · 已排队补充指令：1 条（settle 前自动合并投递）                        │
│ [打开关联会话视图（只读）]   [请求跨 Harness 会诊]   [切换 Harness (胶囊交接)]          │
└───────────────────────────────────────────────────────────────────────────────────┘
```

---

## 6. Tern 原生窗口与能力集成规格（`window/launcher.luau`）

### 6.1 原则

1. **所有打开窗口/pane/分屏/块的动作集中在一个模块 `window/launcher.luau`**，拆成两层：
   - **纯构造函数**（无 Tern 依赖，输入 options 返回 `cx` 方法调用计划或离散 `argv`，可用 Luau 单元测试 100% 覆盖参数顺序、方向枚举、`ratio` 范围与 shell 安全）；
   - **薄执行器**（接收真实 `cx` 调用 `cx.layout` / `cx:new_block` / `cx:command` 或 `tern.process.run`）。
2. **防 shell 注入红线**：
   - `Launch.command` 类型是 **shell 命令行字符串**（`string?`），因此**绝不能**把用户输入的目标文本、备注、文件路径未转义地拼进 `Launch.command`。
   - 打开插件 block 用结构化 `Launch = { block = "workstation.mission", args = { taskId }, cwd = cwd }`（无 shell 拼接）。
   - 打开外部程序（如 `tern acp workstation-omp`、`omp`、日志 `tail`）优先用 **`tern.process.run` 离散 `argv`** 调 `tern new tab --cwd <cwd> --keep-open -- <prog> <args...>`（`--` 后全是离散参数，不经 shell；前面 `launcher.ts` / `pane.ts` 已按 Tern `cli.rs` 语法验证）。
   - 只有固定可信的内置命令（由开发者写死、不插用户文本）才考虑 `Launch.command`。
3. **Window 50ms 预算纪律**：
   - `cx.layout:new_tab` / `split` / `float` / `park` / `focus` / `cx:new_block` / `cx:command("new_window")` 都是本地窗口同步操作，可在事件处理函数内直接调用。
   - 任何 Core RPC（`workstation.mission` / `prompt.submit` / `gate.resolve` 等）**绝不**在 window 主 handler 里同步等待：走 `windowBridge.sendToHost`（基于 `cx.hosts:send`）异步回调；本地 `window` 侧保留最近缓存模型用于即时渲染。
4. **`mlua` UserData 守卫**：`cx` / `cx.layout` / `cx.session` / `cx.git` / `Awaitable` 均为 userdata，统一使用 `isObj(v)`（接受 `table` 或 `userdata`）；`ev` 与模型数据为 table。
5. **浮层样式约束**：`UiMounts.mount` 文档明确写 *"The floating slots (popover, modal, menu) give a layer only: the entry's `styles` place and dress the mount"*——`overlay.modal` 不会自带背景卡片样式，所以 `omni` bundle 根节点必须自己带背景（`var(--bg-6)` 或 `var(--modal-fill)`）、`border: 1px solid var(--l3)`、`border-radius: var(--r-panel)`、`box-shadow` 与固定最大宽度；同时 Tern 会把 modal layer 放在背景遮罩之上，`closed(reason="dismissed")` 回调必须清理 window 侧缓存与状态。

### 6.2 动作目录与精确 API 签名对照（全部已核实）

| 用户/Agent 动作 | 插件 API 封装（`launcher` 方法） | 底层已核实的 Tern 原生接口 | 关键参数与行为 |
| --- | --- | --- | --- |
| **在当前位置打开任务驾驶舱** | `open_cockpit_tab(cx, { taskId?, placement })` | `cx:new_block("workstation.mission", args?, how?, opts?)`（`How` 支持 `"tab"/"beside"/"below"/"split"/"over"/"preview"/"glimpse"`；`BlockOpts = { focus?, target?, dir?, ratio? }`） | 传 `how="beside"` 时在右侧 split，`opts = { target, dir = "right", ratio = 0.45 }` 精确控制切分比例 |
| **按任意方向分屏打开** | `open_split(cx, { taskId?, target?, dir, ratio? })` | `cx.layout:split(target, dir, { block = "workstation.mission", args, cwd }, { focus })` 或 `cx:new_block(..., "beside", { target, dir, ratio })` | `dir ∈ right / down / left / up`；target 默认 `cx.session:focused()` |
| **新建独立 Tern 窗口并打开驾驶舱** | `open_window_cockpit(cx, { taskId?, mode })` | `cx:command("new_window")`（官方 built-in command id）+ `cx.window_key()` 定向；或对已存在窗口用 `tern` CLI `--window <key>` | 注意：`new_window` 打开新窗口后需把驾驶舱开在正确窗口：优先通过 `window` 侧监听 `window_start` / `focus` 检测新窗口并 `new_block`，或 `tern new tab --window <newKey>`（用 `tern inspect` / `window_key` 匹配最近新窗口 key）。实现时以无头/隔离控制端实测为准，计划中作为显式测试验收项 |
| **一键三叶「作战室 Tab」** | `open_warroom_tab(cx, { taskId, cwd, sessionTarget })` | `cx.layout:tab(TabSpec, reveal?)`（`TabSpec` 支持嵌套 `[1]`、`[2]`、`split` 方向、`ratio` 与叶子 `launch`） | 结构：`{ name = "任务·短标题", cwd, split = "right", ratio = 0.38, [1] = { launch = { block = "workstation.mission", args = { taskId }, cwd } }, [2] = { split = "down", ratio = 0.65, [1] = { launch = 会话/只读流 Launch }, [2] = { launch = 验证终端 Launch } } }` |
| **浮动盯盘小窗** | `open_float_window(cx, { taskId, corner? })` | `cx:new_block` 得 `pane` → `cx.layout:float(pane, over?, corner?, { size = {0.38, 0.46}, focus })` | `size` 各值 ≤1 表示占 frame 比例（文档 `FloatOpts`） |
| **停放/取回/均分/比例** | `park` / `unpark` / `even` / `set_ratio` | `cx.layout:park(pane)` / `unpark(pane)` / `even(tab)` / `set_ratio(tab, split, ratio)` | 停放后程序继续运行，适合后台盯多个任务 |
| **给任务 Tab 命名与染色** | `decorate_tab(cx, { taskId, state })` | `cx.layout:name_tab(tab, name)` / `cx.layout:color_tab(tab, color)` | 例如 Gate 待审批时 Tab 染警示色；`tab` 可通过 `cx.session:tab_of(pane)` 求得 |
| **原生 ACP 聊天窗（`workstation-omp`）** | `open_acp_chat_pane(cx, { threadId?, cwd, dir })` | `tern new tab` / `tern split <target> <dir> ... -- /Applications/Tern.app/Contents/MacOS/tern acp workstation-omp [--resume <threadId>]`（离散 argv） | `tern acp` 用法已实测：`tern acp <agent> [--resume <session>]`；`sessionId` 即 Core `threadId` |
| **直接拉起 Tern 原生 Agent 会话（非 Core 托管）** | `open_native_agent(cx, { agentCommand, prompt, cwd, how })` | `cx.agents:start({ prompt, cwd, command?, how: "split"|"tab"|"replace_if_alone" }) -> number` | `cx.agents:ask(agent, text)` 追加提问、`try_ask` 检查占用、`wait` 等空闲、`interrupt` 打断、`stop` 关闭；适合把 Tern 里现成的 omp 会话拉进协同 |
| **打开代码文件到行** | `open_file(cx, { path, line?, col? })` | `cx:open(path, how?)` 或离散 argv `tern open --cwd ...` / `tern <file>:<line>:<col>`（Tern CLI 支持 `FILE[:LINE[:COL]]`） | 打开 `.diff` / 日志 / 报告文件块 |
| **打开 GitLab MR / CI 网页（留在 Tern 内）** | `open_mr_page(cx, { url, external? })` | `cx:open(url, "tab")`（或内嵌 browser block 命令） | `How` 可选 `"over"`（覆盖当前 pane 槽位，关闭后原块自动放回，非常适合临时查看网页！） |
| **临时看一眼（看完自动还原）** | `glimpse_cockpit(cx, { taskId })` | `cx:new_block("workstation.mission", args, "glimpse")` 或 `"over"` | `"glimpse"` 覆盖整 Tab 直到外部点击，`"over"` 关闭后恢复原 pane——Tern 特有高效交互 |
| **原生快速搜索选择器** | `pick_item(cx, { title, items })` | `cx:pick({ items = { { label, detail?, group?, icon?, current? } }, ... }) -> Awaitable` | 用于「选择要恢复的会话」「选择切换的目标 Harness」「选择要派修的 Finding」 |
| **原生单行输入框** | `prompt_input(cx, { title, placeholder, initial })` | `cx:prompt(opts) -> Awaitable<string?>` | 用于快速输入插话指令、审批备注、过滤关键词，零 DOM 表单代码 |
| **系统通知与点击回跳** | `notify_task(cx, { taskId, pane, title, body })` / `remove_notification` | `cx:notify({ id = "workstation-task-"..taskId, title, body, pane, sound })`；`tern.on("notification_action", fn)`；`cx:remove_notification(id)` | 仅在 **Tern 非前台活跃时**发送系统通知（文档明确前台返回 `false`）；前台时改用 `cx:toast` 和 Tab 染色。用户点击通知把 Tern 带到前台并聚焦 `pane` 且触发 `notification_action`，插件在其中打开任务详情 |
| **状态栏弹出审批面板** | `toggle_status_popover(cx, model)` | `tern.ui.mount(id, { ui = "main", slot = "statusbar.popover", model, event, closed })` / `tern.ui.update` / `tern.ui.unmount` | 点击状态栏 widget 弹出，在 `overlay/panel` 层渲染 mini 待审批卡并直接处理，无需切 Tab；Esc/点外部 dismiss |
| **Widget bar 原生组件与悬停卡** | `register_widget()` | `tern.chrome.widget("workstation", { name, icon, styles, render })`、`render` 返回 `WidgetView { text, tone, command = "plugin.workstation.open_attention", card = { ... } }`、`tern.chrome.refresh()` | `render` 必须 **4ms 内纯函数返回**；`WidgetCardRow` 支持按钮行（点击触发 `widget_action` host/window 事件） |
| **Git / Diff 右键菜单深度集成** | `register_git_menus()` | `tern.git.file_item(def)` / `tern.git.line_item(def)` / `tern.files.button(def)`（`tern.d.luau` `tern.git` 命名空间已核实） | 在 git block、Review diff 和 Files › Changes 的文件/选中行右键菜单添加：「交给 Workstation 修复选中问题」「将选中行上下文加入当前任务目标」，把行号范围（`GitLinesInfo`）与文件路径自动带回 Omni 或 `prompt.submit` |
| **行内 diff 批注** | 已有 `annotate.luau` / `cx.git` | `cx.git:review(pane)`、`cx.session:annotate(pane, note)`（TSP 高亮标注）及现有 Review `cx.git:annotate` 路径 | AI Review findings 直接画在原生 diff 行上，点击批注可派修回 `prompt.submit` |
| **远程 Tern 窗口/主机** | `hosts` 感知 | `cx.hosts:send(host, data)`、`cx.hosts:list()`、TSP 带内渲染 | TSP 与 Luau pane bundle 天然跨 SSH / `tern remote` 渲染；Core RPC 仍走 UDS（本地）或经 Tern 会话 daemon 转发，未来远程 Core 走 WSS 安全网关 |

---

## 7. Core 侧配套变更清单（全部有明确文件归属）

### 7.1 只读快照访问与聚合 RPC（零新表）

1. **`RunService` 只读访问器**（`apps/workstationd/src/services/run-service.ts`，小范围增量）：
   - 新增 `getLedgerSnapshotForTask(taskId)`：返回 `{ plan, workUnits, hypotheses, decisions, gatesWithDigest, steerQueue: { queuedCount, turnInFlight }, activeRuns, checkpoints }` 的不可变拷贝（从 `this.kernelState` 与 `this.queuedPrompts` 派生，不让外部引用内部 Map）。
   - 新增 `getSupervisionSummary()`：返回 `activeSupervisions` / `activeVerificationJobs`（复用已有 `autonomySupervisorStats` getter）。
2. **新增 `mission-read-model.ts`**（`apps/workstationd/src/services/mission-read-model.ts`，纯聚合逻辑 + 单测）：
   - 输入 `RunService` 只读接口、`gatesService.listGatesSync`、SQLite `tasks`/`events` 轻量查询、`poolRuntime` 状态，输出 §4.1 定义的 `workstation.overview` / `workstation.mission` / `workstation.resources` 响应对象。
   - `verifications` 摘要从 `events` 表按 `type = 'verification_completed'` 与 `task_id` 索引取最近 20 条（`idx` 已有或走 `(type, rowid DESC)` 限 20 行，避免全表扫；如需复合索引且属新迁移，严格遵守迁移版本 ≥7 或预留文件规则，优先用带 LIMIT 的查询实测计划确认不扫大表）。
3. **契约与路由**：
   - 在 `packages/contracts/src/control/`（如 `registry.ts` 或新建 `workstation.ts` 并加入 `registry` compose）声明 3 个 `query` 类型 spec，使用 `.strict()` 请求 schema（`workstation.mission` 要求 `{ taskId: string.min(1) }`）与结构化响应 schema。
   - 路由挂在现有 `apps/workstationd/src/routes/workstation.ts`（沿用 `workstation.launch` 同一文件，避免碎片）。
   - **同步更新 3 处 registry 计数断言**：`m1-routes.test.ts`、`m2-routes.test.ts`、`remote-routes.test.ts`（`registry.size`）。
   - 远程安全默认：`workstation.overview` / `workstation.mission` 默认不进远程白名单（只本地 UDS），后续若要支持手机远程看 Super-agent 账本，再按 `remote-security-architecture.md` 评估加入只读白名单并配 `resourceAcl` 过滤。

### 7.2 `workstation.launch` 对接 Super-agent 闭环与验收契约

- 更新请求 `mode` 枚举为 `'autonomy' | 'workflow' | 'session'`（默认 `'autonomy'`），响应增加 `runId` 可选字段（保持 `.passthrough()` 兼容）。
- `'autonomy'` 分支：
  - 构造 `TaskSpec`（`title`、`objective: goal`、`autonomyProfile`、`budget`、`acceptanceContract?`、`cwd?`、`labels`、`metadata`）。
  - `acceptanceContract` 生成规则（放纯函数 `packages/workflow` 或 `apps/workstationd/src/autonomy/default-contract.ts`，可单测）：
    - 若调用方显式传了 `commands` 或 `acceptanceContract` 优先使用；
    - 否则根据目标 `cwd` 工程特征轻量探测（存在 `package.json` → 建议 `pnpm test` 或项目 test script；Xcode 工程 → 允许显式指定，不盲目自动拼超长 xcodebuild；无明确 oracle 时不伪造绿，交由 `AutonomySupervisor` 的 `skipped_no_oracle` 或人工验收分支诚实处理）。
  - 调 `rs.createTask({ commandId?, spec })` → `await rs.submitPrompt({ taskId, text: goal, commandId: ... })` → 返回 `{ taskId, runId, mode: 'autonomy', status }`。
- 修复并测试幂等：同一 `idempotencyKey` 重试返回同一 `taskId` 与 `runId`，不重复投递 prompt。

### 7.3 `actionDigest` 端到端透传（P0 安全项）

1. 读侧：`workstation.overview` 与 `workstation.mission` 中的每个 Gate 附带 `actionDigest`（来自 `kernelState.gates.get(id).actionDigest`，对 M2 `GatesService` 管理的 Gate 若 `meta` 带 digest 也一并读出）。
2. 写侧：
   - Luau `host-store` 在调 `gate.resolve` 时若该 Gate 带 `actionDigest` 则自动附带 `actionDigest` 字段（`core.ts` `gateResolveSpec` 已支持该字段，`RunService.resolveGate` 会校验）。
   - UI 卡片展示 digest 短指纹（前 10 位），明确提示「批准将绑定此代码/动作快照」。
   - ACP Facade `uds-runtime.ts`：轮询权限 Gate 时若 Gate 带 `actionDigest`，在响应回传 `gate.resolve` 时也带上对应 digest（按 `gateId` 建 map 存 digest，防止审批期间代码变了导致批 A 执行 B——若校验失败，Core 保持 Gate open 并在 UI 报错提示“目标已变更，请重新审批最新快照”，这正是防 TOCTOU 的设计意图！）。

### 7.4 Tern 插件通信桥升级

现有 `host.luau` `message` 钩子只认 `wb.mission_summary` 和 `wb.core_rpc`。扩展为统一的 `ws.rpc`（带请求 `op = "ws.rpc"`、`method` 白名单或前缀白名单 `workstation.* / pool.* / project.* / context.* / thread.* / verify.* / evidence.* / mr.* / device.*`，沿用 `stdio-bridge` 转发并回传 JSON）：

- 仍然禁止 `bridge.*` 内部协议方法被 window 直接调用；
- `window` 侧封装一个轻量 `src/rpc-cache.luau`（纯 Lua 模块，window 上下文可 require）保存最近一次 `overview` / `mission` 响应与 `receivedAt`，UI 渲染只读缓存立即出帧，后台收到响应再 `tern.ui.update` 推送新 model，确保窗口交互 0 阻塞。

---

## 8. 新插件目录与模块结构（彻底分层）

保留插件 id `"workstation"`，目录重新组织为 `core-pure`（纯状态/意图/格式化，零 Tern 依赖）与 `bridge`（通信）分层：

```
clients/tern-plugin/            # 保留插件根位置（已 link 到 Tern，配置与路径零迁移）
├── plugin.toml                 # schema=1, id="workstation", host/window 入口
│                               # [[blocks]] id="mission" (ui="main")，palette=true
│                               # [ui.main]  entry="ui.luau", styles=["styles.css"], modules=[...]
│                               # [ui.omni]  entry="omni.luau", styles=["omni.css"], modules=[...]
├── styles.css                  # 主样式系统（所有规则嵌套在 .workstation-mission-root / .workstation-sidebar-root 等作用域根下）
├── omni.css                    # 浮层专用样式（根选择器 .workstation-omni-root；自带 modal 背景/圆角/阴影）
├── ui.luau                     # [ui.main] 受限 bundle 入口：按显式 model.mountKind 分发 block/sidebar/statusbar
├── omni.luau                   # [ui.omni] 受限 bundle 入口：渲染 Omni 模态浮层
├── views/
│   ├── components.luau         # 纯 el 封装（card/badge/pillBtn/kvRow/emptyBox/stageSpine），stem 全局唯一
│   ├── attention.luau          # 待你处理（收件箱式卡片流）
│   ├── missions.luau           # 任务矩阵
│   ├── cockpit.luau            # 单任务驾驶舱（契约、阶段脊柱、插话框）
│   ├── hypothesis.luau         # 假设账本与决策记录子组件
│   ├── evidence.luau           # 验收证据矩阵与防篡改告警（替换/整合旧 evidence.luau）
│   ├── pool.luau               # 工作区/目录池/设备租约视图
│   ├── delivery.luau           # ChangeSet / MR / CI / findings 视图
│   └── views-mr.luau           # 保留现有 MR 组件模块（继续沿用现有 mr 模块映射）
├── src/
│   ├── bridge-client.luau      # stdio-bridge 子进程客户端（沿用已测实现，含重连/outbox）
│   ├── host-store.luau         # host 侧任务/会话订阅状态与 RPC 请求路由（处理 wb.core_rpc / ws.rpc）
│   ├── rpc-methods.luau        # host 允许的 RPC 方法白名单与参数整理（纯函数，可单测）
│   ├── rpc-cache.luau          # window 侧本地缓存模型（纯表，缓存 overview/mission，<50ms 即时渲染）
│   ├── view-model.luau         # 保留基础状态格式化并导出兼容入口（整合 encodeUiEvent/decodeIntent）
│   └── pure/                   # 【纯逻辑层：禁止调用 tern.*，可在无 Tern 测试环境直接 require 单测】
│       ├── mission-intent.luau # UI key/event → 领域 intent（stem 全局唯一）
│       ├── vm-overview.luau    # overview 聚合响应 → Attention/矩阵视图 model（纯映射）
│       ├── vm-mission.luau     # mission 聚合响应 → Cockpit model（阶段、假设/计划/证据分区格式化）
│       ├── vm-pool.luau        # 目录池/设备/ChangeSet 格式化
│       └── status-tokens.luau  # 中文状态文案与语义色 tone 映射
├── window/
│   ├── launcher.luau           # 【核心】所有 Tern 窗口/pane/split/float/tab/new_window 动作的纯构造 + cx 执行
│   ├── context-collect.luau    # 采集当前焦点 cwd、选中文本、文件路径、Agent 会话上下文（纯本地 cx）
│   ├── notify-router.luau      # cx:notify / notification_action 回跳路由
│   ├── omni-controller.luau    # overlay.modal / overlay.panel / statusbar.popover 的 mount/update/unmount 生命周期
│   ├── git-menus.luau          # tern.git.file_item / line_item / files.button 注册与上下文回调
│   └── commands.luau           # tern.command / tern.bind 注册所有 Workstation 命令与快捷键（复用/扩展旧 window/commands.luau）
├── window.luau                 # 薄入口：组装 window/* 模块；启动 sidebar/statusbar/widget 常驻挂载；本地缓存订阅
└── host.luau                   # 薄入口：ensureRuntime 建立 stdio-bridge → UDS 连接；定义 block + message 路由
```

**模块预算核算**（Tern 上限：每个 UI entry ≤32 模块、entry+modules ≤1 MiB）：

- `[ui.main]`：entry 根 `ui.luau` + modules（`components` + 7 个视图 + 4 个纯格式化/映射模块）≈ **12 个模块**（注意所有模块文件 stem 必须互不重复；若 `src/pure/intent.luau` 与旧模块同名需改名为 `mission-intent.luau`），远低于 32；源码合计预计 ~110 KB（远低于 1 MiB）。
- `[ui.omni]`：entry 根 `omni.luau` + modules `views/components.luau` + 复用的必要纯格式化模块 ≈ **3–4 个模块**；独立 entry 避免在主 bundle 里用复杂 model 判别混排 modal（解决当前 `isBlockModel`/`isStatusbarModel`/sidebar 猜模型类型的脆弱问题！）。
  - `ui.luau` 的 model 也加一个显式 `mountKind` 字段（`"block"` / `"sidebar"` / `"statusbar"`），由各自 mount 调用处写死，替代基于字段猜测的启发式判断，彻底消除误判。
- 所有新模块 stem 不得重复（Tern 受限 bundle `require` 按 **文件 stem** 解析：`components.luau` 与别的目录同名文件不可共存于同一 entry 的 modules 列表——命名时保证 stem 唯一，并写进模块评审检查项）。

---

## 9. 分阶段实施计划（任务卡与验收标准）

> **验证总门禁**：所有自动化测试必须零付费模型调用（Core 侧注入 `StubDriver`/`FakeOmp`；插件侧用 `tern plugin test` 无头场景 + vitest UDS 集成测试）。离屏视觉检查用 `WORKSTATION_UI_PREVIEW` 预览脚本生成 dark/light 两套 PNG，不抢占用户桌面。  
> **任务编号约定**：使用独立 `SPX-` 前缀，不改历史 154 任务基线文件。

### Phase 0 — Super-agent 数据闭环与发起引擎对齐（Core 为主，约 1–1.5 天）

| 任务 ID | 内容 | 负责文件 | 验收标准（自动化） |
| --- | --- | --- | --- |
| `SPX-P0-01` | `RunService` 增加只读账本快照访问器（plan/workUnits/hypotheses/decisions/gatesWithDigest/steerQueue/checkpoints） | `services/run-service.ts` | 单测断言返回拷贝不可变，且与 `kernelState` 内容一致；零外部写路径暴露 |
| `SPX-P0-02` | 实现 `mission-read-model.ts` 与 3 个 RPC（`workstation.overview` / `workstation.mission` / `workstation.resources`），同步 registry 三处计数断言 | `services/mission-read-model.ts`、`routes/workstation.ts`、`contracts/.../registry.ts`、3 个计数测试文件 | 真实 UDS 测试：`registry` parity 通过，`workstation.overview` 返回 attention items 与 mission summaries，`workstation.mission` 返回账本分区 |
| `SPX-P0-03` | 升级 `workstation.launch`：默认 `mode='autonomy'` 走 `task.create` + `prompt.submit`（带 `acceptanceContract` 生成/透传），支持 `runId` 返回；`workstation launch` CLI 同步支持 `--mode autonomy` | `routes/workstation.ts`、`workstation/src/commands/launch.ts` | **核心闭环测试（注入会“谎报完成”后“真修复”的 StubDriver）**：首次 agent 口头报 done 但测试命令失败 → Core 独立验收拦截不判 `done` → 写 `hypothesis_recorded(status='rejected')` 并在 `workstation.mission.hypotheses` 读到 → 自动修复 prompt 投递 → 二轮测试通过 → `task.status === 'done'` 且证据 `treeHash` 匹配。**证明插件主入口启动的是真 Super-agent，不是普通 prompt** |
| `SPX-P0-04` | `actionDigest` 全链路透传：overview/mission 带 digest、Luau `host-store` resolve 带 digest、ACP Facade `uds-runtime` resolve 带 digest | `mission-read-model.ts`、`host-store.luau`、`acp-facade/src/uds-runtime.ts` | 单测构造带 `actionDigest` 的 Gate：传错 digest 时 `gate.resolve` 被拒且 Gate 仍 open；传对 digest 后 resolve 成功并唤醒监督循环 |

### Phase 1 — Tern 原生窗口编排层与 Omni 主入口浮层（插件骨架重构，约 1.5–2 天）

| 任务 ID | 内容 | 负责文件 | 验收标准 |
| --- | --- | --- | --- |
| `SPX-P1-01` | 按 §8 重构插件目录与 manifest：`[ui.main]` 与 `[ui.omni]` 双 bundle、`mountKind` 显式分发、纯逻辑 `src/pure/*` 与 UI 分离；更新 `verify.mjs` 模块清单与预算检查 | `plugin.toml`、`host.luau`、`window.luau`、`ui/*` | `luau-lsp` 全过；模块 stem 无冲突；两 entry 模块数 ≤32、体积 ≤1MiB；纯逻辑模块在无 `tern` 全局环境断言可加载 |
| `SPX-P1-02` | 实现 `window/launcher.luau` 全套窗口动作（tab/split/right/down/left/up/float/park/unpark/over/glimpse/`new_window`/warroom `TabSpec`/`open_url`/`open_file`/`open_acp_chat`）与离散 argv 构造器 | `window/launcher.luau` | Luau 纯函数单测覆盖所有方向、ratio 越界拒绝、恶意含 `; $( )` 路径的离散 argv 不含 shell 拼接；在 `tern serve --control`（隔离后台无窗口实例）或 `tern plugin test` 无头环境验证 `cx:new_block` / `cx.layout:tab` / `cx.layout:split` 打开 `workstation.mission` 块成功 |
| `SPX-P1-03` | 实现 `overlay.modal` Omni 浮层（`window/omni-controller.luau` + `ui/omni.luau` + `omni.css`）与上下文采集（cwd/选区/文件）；支持 Enter 直接下达并 toast、⌘Enter 下达并分屏打开 Cockpit、Esc dismiss 清理 | `window/omni-controller.luau`、`window/context-collect.luau`、`ui/omni.luau`、`omni.css` | `tern plugin test` 场景模拟 `tern.command` / 触发 `open_omni` 命令后 `shot` + `layout.json` 断言 `.workstation-omni-root` 可见且背景非透明；模拟输入目标并触发提交，断言 `workstation.launch`（autonomy 模式）请求参数含上下文与目标；dismiss 后 `unmount` 清理 |
| `SPX-P1-04` | 接入 `cx:pick`（选会话/选 Harness）、`cx:prompt`（快捷插话/备注）、系统通知 `cx:notify` + `notification_action` 回跳、状态栏 `statusbar.popover` 快捷审批、`tern.chrome.widget` 组件与悬停卡 | `window/commands.luau`、`window/notify-router.luau`、`window.luau` | 单测验证 `WidgetView.render` 为纯函数且 <4ms 无 RPC；通知 payload 带 `id="workstation-task-..."` 与正确 `pane`；popover mount/update/unmount 生命周期正确 |

### Phase 2 — 主驾驶舱视图（Attention Inbox、任务矩阵、单任务 Cockpit 账本）（约 1.5–2 天）

| 任务 ID | 内容 | 负责文件 | 验收标准 |
| --- | --- | --- | --- |
| `SPX-P2-01` | 实现 `src/pure/vm-overview.luau` 与 `vm-mission.luau`（纯 reducer/映射）+ `window` 侧 RPC 缓存层（`tern.ui.update` 增量刷新） | `src/pure/*`、`src/host-store.luau`、`window.luau` | 纯逻辑单测覆盖：Attention 排序（critical 防篡改/高风险 > 超时临近 > 普通 gate > MR ready）、空账本、超长列表截断、treeHash stale 判定 |
| `SPX-P2-02` | 实现 `views/attention.luau` / `missions.luau` / `cockpit.luau` / `hypothesis.luau` / `evidence.luau` 并接 `styles.css`；Cockpit 内建插话框（`prompt.submit` 三模式 + 队列状态） | `ui/views/*`、`styles.css` | 单测断言 Gate 批准按钮携带 `actionDigest` 发送 `gate.resolve`、插话提交发 `prompt.submit` 带正确 `mode`；离屏预览脚本输出暗/亮两套 PNG 并通过 `layout.json` 检查关键节点可见、无重叠（可选用 `tern audit` 触控/布局重叠审计） |
| `SPX-P2-03` | 侧边栏与状态栏常驻升级：侧边栏显示 Attention 摘要与活跃任务（点击在右侧 split 直接打开该任务驾驶舱，而非只改本地 model） | `window.luau`、`ui/views/*` | 点击侧边栏任务触发 `launcher.open_split` 行为（在 `window` 测试中注入 mock `cx` 验证收到正确 `new_block`/`split` 参数） |

### Phase 3 — 跨 Harness 协作、工作区资源与 Review/MR 深度联动（约 2 天）

| 任务 ID | 内容 | 负责文件 | 验收标准 |
| --- | --- | --- | --- |
| `SPX-P3-01` | 「工作区与池」视图接 `workstation.resources` / `pool.*` / `device.list`（目录槽位状态、持有者、导入/排空/回收操作；设备租约显示） | `views/pool.luau`、`host-store.luau` | 用临时 git 仓与目录池集成测试：导入 2 个目录到池后 UI model 正确显示槽位与互斥状态，执行 drain 后 RPC 被调用且模型刷新 |
| `SPX-P3-02` | 跨 Harness 切换（`cx:pick` 选 driver → `context.preview` 展示 token 估算与省略项 → 确认后 `thread.switchDriver`）与只读会诊入口 | `window/launcher.luau`（或 `actions.luau`）、`host-store.luau` | 集成测试：先跑 omp stub 会话产出历史事件，调用 `context.preview` 返回胶囊结构，再对非活跃会话执行 `switchDriver` 并确认 `delivery/capsule` 事件出现 |
| `SPX-P3-03` | Review/MR 工作台打通：`Delivery` 页接 `mr.*` 真实列表/diff/CI，一键 Tern 原生 Review + `cx.git:annotate` 行内批注、`tern.git.file_item` / `line_item` 右键「派修选中行」回投 `prompt.submit`、`cx:open` 打开 GitLab 链接 | `views/delivery.luau`、`window/git-menus.luau`、`annotate.luau` | 单测验证 `line_item` 回调参数（行号范围/文件路径）被正确封装为修复 prompt；`mr.*` 聚合视图对无 MR 仓显示 `unchanged` 原因 |

### Phase 4 — 远程跟随与 Super-agent 效果度量（约 1 天）

- **远程跟随**：验证 Tern 远程 pane（`tern remote` / SSH）下 Luau `host` 跑远端、`ui` bundle 随窗口渲染、TSP pane 带内协议正常（Tern 官方架构保证）。
- **度量与内省**：在主驾驶舱底部提供 Super-agent 量化指标面板（对应 `super-agent-autonomy-design.md` §13）：谎报拦截次数、防篡改拦截次数、平均自动修复轮数收敛、已证伪假设复用拦截数（避免重走死路）、插话排队无丢失计数、机器资源队列等待时长——全部从 Core 事件与 `supervisor` 统计聚合。

---

## 10. 兼容、迁移与回滚方案

1. **保持插件标识不变**：继续 `id = "workstation"`，已存在的 `tern plugin link` 路径和 `plugin-data/workstation/kv.json` 中的 `localBridge` 配置**无需重新设置**。
2. **Block ID 与命令别名**：
   - `workstation.mission` 保留：不带 `args` 打开主驾驶舱（默认落 `待你处理` Tab），带 `args = { taskId }` 打开单任务 Cockpit。
   - 旧命令 `open_mission`、`next_pending_gate`、`open_tsp_mission` 保留注册，确保已有 keybinds（如用户自定义过）不失效；旧 `open_tsp_*` 默认入口指向已修复的可执行 `mission-entry.js`（本轮已修），并在 launcher 统一接管。
3. **Lua 文件组织兼容**：
   - 旧顶层文件 `ui.luau`、`views/*.luau` 如果移动进 `ui/` 目录，需在 `plugin.toml` 的 `[ui.main].modules` 同步写新路径，且 `host.luau`/`window.luau` 中对共享模块的相对 `require("./...")` 同步更新，避免旧残留文件被误打包。
   - 也可选择**保留现有文件名位置只重构内容**以降低迁移风险（`views/` 仍在根下，新增 `views/` 文件加入 `modules` 即可，`ui.luau` 与 `omni.luau` 都放包根，modules 写 `"views/components.luau"` 等）。**推荐此低风险方案**：所有 UI 文件继续放包根 `views/` 与 `omni.luau`（与现有 `verify.mjs` 的 `MODULES` 相对路径结构一致），只把**纯逻辑**移到 `src/pure/`、**窗口动作**放 `window/`，模块白名单写对应相对路径、stem 保持全包唯一（如 `components.luau` 不与其它文件重名）。更新计划以低风险布局为准。
4. **配置与 wrapper 不受影响**：`settings.json` 里的 `workstation-omp` 自定义 agent wrapper 与备份不动。
5. **回滚**：所有改动在 git 中独立分支/提交完成；若新 UI 不符合预期，`git revert` 对应提交并 `tern plugin reload workstation` 即可秒级回滚到旧界面（Core 新增 RPC 为只读或增量可选字段，向后兼容旧插件调用）。

---

## 11. 风险登记与控制点

| 风险 | 影响 | 控制措施 |
| --- | --- | --- |
| `AutonomySupervisor` 会话与 `SessionService` writer 冲突 | 用户在原生聊天窗发消息导致监督错乱或 `WORKTREE_BUSY` | 监督会话默认只读镜像 + `prompt.submit` 插话仲裁；明确禁止未暂停监督时双通道并发写（§4.3） |
| `new_window` 后新窗口定向打开 pane 的时序 | 驾驶舱开到了旧窗口而不是刚开的新窗口 | `cx:command("new_window")` 后通过 `cx.window_key()` 与新窗口 `window_start` 事件握手定向；列为 Phase 1 实测验收用例（在无头控制端测试或留“用户手动确认一次”验证脚本） |
| 无头 `tern plugin test` 虚拟时钟无法测真实子进程 IPC | 误以为插件连不上 Core 而误改逻辑 | 沿用已验证纪律：无头测试只验首帧 DOM/交互路由；IPC E2E 一律用 vitest UDS + PassThrough（前一轮 0.2s 级稳定验证） |
| `kernelState` 直接暴露被外部误改 | 破坏事件溯源一致性 | 只暴露深拷贝只读快照访问器；所有写操作必须走 `submitKernelCommand` / RPC |
| 聚合 RPC 查询 `events` 表历史变慢 | 超大数据库下 `workstation.mission` 慢 | `kernelState` 内存 Map 直接读 O(1)；`verification` 历史只取带索引字段 + `LIMIT 20` 最新行并用 `EXPLAIN QUERY PLAN` 在测试中校验不走全表扫描（符合项目巨型表防控要求） |
| UI 模型过大导致每次 `update` 开销高 | 大任务列表下界面卡顿 | `vm` 层预截断（任务最多前 100 条、假设最多前 50 条、活动最多前 30 条），长文本限长；`applyTree` 已做 keyed diff，避免全树重建 |

---

## 12. 需要你拍板的 3 个方向决策（含推荐默认值）

如果确认按本计划进入实现，请重点确认以下三点（不回复则后续按推荐默认值执行）：

1. **默认执行引擎**
   - **推荐（默认 A）**：插件「开始执行任务」默认走 **`RunService` + `AutonomySupervisor`**（`mode = autonomy`，带独立验收、防作弊、假设账本、自修复），M3 `workflow` 和裸 `session` 作为显式可选项。
   - 备选（B）：默认走 M3 `end-to-end` DAG 工作流（固定 8 阶段流水线，角色分工明确但不用 M0 假设账本），把 `autonomy` 作为选项。
2. **监督会话与 Tern 原生聊天窗的关系**
   - **推荐（默认 A）**：监督执行期间在 Mission Cockpit 内做**只读实时流 + `prompt.submit` 插话仲裁框**（绝不抢 writer），另允许一键打开**独立交互会话**的原生 `workstation-omp` 聊天窗；用户明确“接管对话”时先优雅暂停监督循环再放开写权限。
   - 进阶长期路线（B，投入更大）：在后续 Core 里程碑把 `RunService` 的底层会话宿主统一切换到 `SessionService`（让监督会话天然就是 `SessionService` 的 thread，ACP Facade 聊天窗可原生共用 `DeliveryMachine` 和上下文胶囊），本计划 Phase 0 不阻塞于此，接口预留 `threadIds` 字段平滑过渡。
3. **Omni 浮层默认快捷键**
   - **推荐（默认）**：`ctrl+alt+space`（避开 macOS 系统输入法切换 `ctrl+space` 与 Tern 已有快捷键冲突），用户可通过命令面板 `Workstation: Open Omni Composer` 随时呼出；如你希望用 `cmd+shift+j` 或 `opt+space` 可在计划中改一处常量。

---

## 13. 实施完成记录与实测证据（2026-12-29 实施轮）

### 13.1 三个方向决策的执行结果

均按第 12 节推荐默认值落地：
1. **默认执行引擎 `autonomy`**：`workstation.launch` 不传 `mode` 时默认 `autonomy`，走 `RunService.createTask`（写入 `acceptanceContract`、`metadata.verifyCommands` / `protectedPaths`）→ `RunService.submitPrompt` → `AutonomySupervisor` 自主闭环。M3 `workflow` 与 `session` 作为发起台/ Omni 浮层显式可选项。另支持 `autoStart: false`（只建任务与契约、不启动 agent，供初始化/预览/测试使用）。
2. **监督期只读流 + `prompt.submit` 插话仲裁**：详情驾驶舱通过 `workstation.mission` 拉账本与 `steerQueue` 状态，插话框走 `prompt.submit`（`taskId` + `text` + `mode: auto|steer|interrupt`），由 Core 决定排队、`steer` 立即注入或 `interrupt` 打断重投，不抢占 writer lease。独立交互会话可一键打开 `workstation-omp` 原生聊天窗。
3. **Omni 浮层快捷键 `ctrl+alt+space`**：已在 `window.luau` 绑定 `plugin.workstation.open_omni`；命令面板命令 `Workstation: Open Omni Composer` 同步可用。

### 13.2 各 Phase 落地清单

| Phase | 交付内容 | 主要文件 |
| --- | --- | --- |
| Phase 0（commit `d1064fb`） | `workstation.launch` 默认 autonomy 闭环 + 契约/验收命令/保护路径自动装配；`workstation.overview` / `workstation.mission` / `workstation.resources` 三个聚合读模型 RPC；`RunService` 内存账本只读投影（`getKernelOpenGatesMerged` / `getKernelRunSummariesByTask` / `getAutonomyLedgerSnapshot`，避免无索引扫 `events.task_id`）；`actionDigest` 全链路透传 | `apps/workstationd/src/routes/workstation.ts`、`services/mission-read-model.ts`、`services/run-service.ts`、`packages/contracts/src/control/registry.ts`、`acp-facade/src/uds-runtime.ts` 等 |
| Phase 1（窗口编排与原生集成） | `window/launcher.luau`（纯 argv/Launch/URL 构造 + 白名单与 POSIX 转义 + `executeWindowAction` 执行器）；`src/url-route.luau`（`tern-workstation:action/<name>` URL 编解码）；`window/context-collect.luau`（焦点 pane `cwd`、选区、目录等上下文胶囊芯片）；`window/omni-controller.luau` + `omni.luau` + `omni.css`（`overlay.modal` 浮层，`pill` 模式/隔离/自治选择、提交 `workstation.launch`、可选自动开作战室）；chrome widget（进行中/待审批角标与点击展开卡片）、`tern.git.line_item` / `file_item` 右键「交给 Workstation 处理…」、命令面板命令组与 `ctrl+alt+space` / `cmd+alt+shift+m` 快捷键 | `window/launcher.luau`、`window/omni-controller.luau`、`window/context-collect.luau`、`src/url-route.luau`、`omni.luau`、`omni.css`、`window.luau` |
| Phase 2（Attention / 矩阵 / Cockpit / 账本） | 默认首页 `attention`「待你处理」收件箱（只呈现门禁/防篡改/预算/停滞/MR 等待办，非门禁项提供详情/分屏/作战室按钮，门禁项提供批准/拒绝并带 `actionDigest` + `expectedRevision`）；`overview` 任务矩阵卡片行与 4 个窗口动作按钮（放在 `task-row` 外部避免事件冒泡）；`detail` 驾驶舱新增窗口动作栏、假设账本、工作单元、决策记录、Core 独立验收记录与插话仲裁框 | `views/attention.luau`、`views/overview.luau`、`views/detail.luau`、`views/launch.luau`、`styles.css` |
| Phase 3（目录池/设备、Harness 切换、证据与 MR） | `views/pool.luau` 目录池槽位（idle/leased/quarantined 状态色）与移动设备租约视图，切到 `pool` Tab 自动拉 `workstation.resources`；`switch_harness` 胶囊交接链；`open_evidence_report` 本地报告打开/摘要 toast；MR 既有原生评审联动与 Git diff 右键派修菜单保留并接 Omni | `views/pool.luau`、`src/host-store.luau`、`src/view-model.luau`、`ui.luau` |

### 13.3 实测中修正的关键设计与排坑（重要维护知识）

1. **`fullscreen` 与多栏分屏互斥**：Tern `session/plugin.rs` 中 `if plugin.fullscreen { how = Where::Tab }`，一旦 `[[blocks]]` 设 `fullscreen = true`，`open_split` / `open_warroom` 会被强制变成独立 Tab。
   - **最终方案**：`[[blocks]]` 设 `palette = false` 且不开启 `fullscreen`（保留分屏/多栏能力），主入口统一走我们自己的命令 `open_mission`（标题 `Workstation: Open Mission Control`，`cx:new_block("workstation.mission", nil, "tab", { focus = true })`），并绑定 `cmd+alt+shift+m`；`scripts/verify.mjs` 的 smoke 场景同步改为通过该真实主入口命令打开。内置半屏 `New Mission Control` 不再干扰。
2. **多窗格隔离与 taskId 直达驾驶舱**：`host-store` 按 pane key 维护独立实例状态；`initBlock` 在收到 `args[1] = taskId`（来自 `open_split` / `open_warroom` / 原生命令）时自动选中该任务并把初始 Tab 切到 `detail`，因此分屏窗格可直接落到对应任务驾驶舱（已离屏截图验证左右两 pane 分别显示矩阵与指定任务详情）。
3. **窗口动作 URL 桥**：Block host 中的按钮不能随意改动别的 pane，统一由 `winact:<action>:<id>:<sub>` → `decodeIntent`（`route_action`）→ `host-store` 构造 `tern-workstation:action/<name>?...`（`url-route.luau`）→ `cx:open(url)` → Tern `view::open_url` → `routed_link` → 我们的 `tern.route.link` 处理器（返回 `{ handled = true }`）→ 窗口本地 `launcher.executeWindowAction(cx, ...)`。整条链路已在真实无头 replica 中点击验证（日志确认 `cx:open` → `route.link` → `new_block` 返回新 pane id）。
4. **浮动预览按钮收敛为原生下方分屏**：Tern 的 `float`（PiP）为终端小视频块设计，`glimpse/over` 对复杂驾驶舱展示位置不直观；最终 `open_float` 动作与详情页按钮（`下方分屏`，key `winact:open_split:<taskId>:down`）统一走确定性的原生 `beside dir=down` 分屏。当前详情页 6 个窗口按钮为：`三叶作战室 Tab`、`右侧分屏`、`下方分屏`、`独立新窗口`、`原生聊天窗`、`切换 Harness (胶囊)`。
5. **replica 协调器 `applyTree` 对齐 Tern `Scene` 非原子语义**：Tern `Scene::patch` 遇错不 rollback（前半批 ops 已生效），旧 `applyTree` 用 `pcall` 吞 `insert` 错误且把 `prevState` 留在旧版本，导致 Luau 缓存与 Tern 树脱节、后续连锁报 `unknown parent`。
   - 重写为：拓扑 DFS 序（父必先于子）、传递闭包 `gone` 集合并按深度降序对**每个**被删 key 显式发 `ui.remove`（对真实 `Scene` 幂等安全，同时兼容测试用 `createFakeUi` 的非级联标记）、`hasChildren` 容器禁写 `text`、`src`/`href`/`style` 属性过滤、先建/更完全部节点再反向发 `insert` 保证兄弟顺序与 `ctx.order` 完全一致，不吞 `insert` 错误。
   - 新增 `tests/ui_reconcile_spec.luau`：内置严格模拟 Tern `Scene/Document` 规则的 DOM 模拟器（含插入点校验、`holds_elements` 校验、最终结构与兄弟顺序逐项比对），多轮增删/前插/重排/跨视图切换全过。
6. **左侧导航按钮漏绑事件（交互全链路的直接根因）**：`ui.luau` `drawRail` 原先画了 `<button data-nav-tab>` 却漏写 `rec.bind(key, "click")`，导致点击导航完全不发事件。已补上绑定，并写了脚本全局扫描确认所有 `views/*.luau` 的 `button` 元素均有 `ui.bind`。
7. **Luau 模式串陷阱**：`string.match` 不支持正则 `|` 分支（原 `^steer%-mode:(auto|steer|interrupt)$` 永远匹配不到正常值），已改为先匹配 `([a-z]+)` 再显式白名单判断；`launch-mode:autonomy` 点击也补入 `decodeIntent` 白名单。
8. **审批按钮的 `optionId` 映射**：Core `gate.resolve` 会把 `choice` 直接作为 `optionId` 交回 ACP 权限应答，传 `"approve"` 可能不被 agent 识别。`host-store` `resolve_gate` 现在先匹配 `gate.choices` 中显式 `optionId`/`id`，否则把 `"approve"`/`"reject"` 映射到真实的 `allow_once`/`reject_once` 类选项 id，并自动附带 `actionDigest` 与 `expectedRevision`。
9. **Omni 浮层居中与 `pill` 变量名**：`omni.luau` 全部绘制统一走 `rec`（`shared.beginTree` 录制器），不在 `draw` 内混用裸 `ui`；`omni.css` 根节点采用 Tern 官方模态卡片居中写法（`position: fixed; left: 50%; top: 10vh; transform: translateX(-50%); width: min(680px, calc(100vw - 48px)); max-height: 84vh`），全部嵌套规则包在 `.workstation-omni-root` 内不污染 Tern 全局。

### 13.4 自动化验证证据（全部非交互桌面操作、零付费模型调用）

- **Luau 单测 7 套件全绿**：`window_spec`、`host_store_spec`、`model_spec`、`mr_spec`、`mr_window_spec`、`launcher_spec`、`ui_reconcile_spec` 全部 `unit OK`。
- **类型与冒烟**：`luau-lsp` typecheck `35 Luau files checked` 通过；`verify.mjs --mode smoke`（通过 `Workstation: Open Mission Control` 打开）`workstation-mission-root` 挂载成功且 stderr 干净。
- **真实无头 replica 交互 E2E（`tern plugin test`，临时 `TERN_CONFIG_DIR`/`HOME`）**：`.workbench-local/preview-ui.mjs` 驱动三组真实鼠标点击/键盘输入/命令面板场景：
  - `tabs-e2e`：命令面板打开主入口 → 依次点击 rail 各 Tab → `workflow`/`autonomy` 胶囊切换 → `steer` 胶囊 → 点击插话输入框逐字输入英文 → 高频来回切 Tab。`exit=0`、`warnCount=0`；截图确认受控输入回写 `keep public API unchanged`、模式胶囊高亮正确。
  - `window-actions-e2e`：矩阵页点击「分屏」→ 右侧打开指定任务驾驶舱（左侧保持任务矩阵）→ 再点击「下方分屏」→ 同 Tab 三窗格。`exit=0`、`warnCount=0`；截图确认多窗格独立状态正确。
  - `omni-e2e`：命令面板打开 Omni → 点击文本域输入目标 → 点击「阶段流水线」胶囊 → `Escape` 关闭。`exit=0`、`warnCount=0`；截图确认居中模态、胶囊高亮与关闭后恢复桌面。
  - 另单独离屏验证 `open_warroom`（`openChat=false` 纯终端叶，避免测试拉起真实 `omp`）生成单 Tab 三叶布局，截图确认三栏完整。
  - 全程 CSS 解析 0 错误/0 未知属性告警、replica 0 故障卡。
- **TS 侧回归**：根 vitest 12 文件 67 用例（`workstation-mission-model`、`workstation-launch`、`acp-facade-uds-runtime`、`m1..m4-routes`、`daemon-smoke`、`remote-routes`、`launch`、`cli-basic`、`commands-m1`）+ `@workstation/acp-facade` 36 用例 + `@workstation/tsp-panes` 22 用例全部通过；`contracts`/`workstationd`/`workstation`/`acp-facade`/`tsp-panes` build 通过；`sync-package-exports.mjs --check` OK；`check-import-boundaries.mjs` 637 文件 0 违规；`oxlint` 0 告警 0 错误。
- **隔离 Core 在线 UDS 验证**：重启 `.workbench-local/start-workstation.mjs`（新 PID，加载最新 `dist`）后，经 `workstation.sock` 实测：
  - `workstation.launch`（`autoStart: false`、省略 `mode`）返回 `mode = "autonomy"` 并创建任务（未启动 agent/模型）；
  - `workstation.mission` 返回完整 `hypotheses / decisions / workUnits / verifications / openGates / bindings / steerQueue` 字段；
  - `workstation.overview` 的 `missions` 包含刚创建任务、`attention.items` 结构正确；
  - `workstation.resources` 返回 `{ poolSlots: [], devices: [] }` 结构正确。

### 13.5 未在用户桌面实测的边界（如实说明）

- `open_new_window` 通过 `tern.kv.workstationPendingNewWindowLaunch`（20s TTL）+ 新窗口 `window_start` 中 `consumePendingNewWindow` 投递 Cockpit：逻辑与单测就绪，但 `tern plugin test` 只有一个临时无头窗口，跨 OS 窗口生命周期未在用户桌面实测（按约束我们不操作用户桌面）。建议用户在桌面自行点一次「独立新窗口」确认。
- `open_chat` 与 `open_warroom` 默认聊天叶会启动 `tern acp workstation-omp`（本地 omp 子进程）。为守零模型费用纪律，自动化测试只覆盖了离散 argv 构造/转义与 `openChat=false` 布局，未在无头测试中真正启动 `workstation-omp` 会话。
- `switch_harness` 真实执行依赖目标 driver（如 `acp-v1`）已在 Core `SessionService` 注册且该任务有可切换的交互 thread 绑定（`threadId`）；监督期未绑定交互 thread 的任务会提示「无可切换会话」。
