# 动态工作流（Dynamic DAG Workflow）设计与可行性评估

> **日期**：2026-12-30  
> **状态**：可行性与架构设计提案（待用户确认后进入实现）  
> **关联文档**：  
> - 后续演进（已实现）：[`workflow-orchestration-studio-design.md`](./workflow-orchestration-studio-design.md)（模板库/版本/草稿持久化 + NSH 可视化编排面板 + 二次复查修复）及 [`HTML 交互稿`](../design/workflow-studio-design.html)  
> - 前置问题审查：[`../qa/core-chain-and-workflow-audit.md`](../qa/core-chain-and-workflow-audit.md)（本设计的 P0 前置修复来源）  
> - 现有工作流引擎：`native/crates/workstation-server/src/workflow.rs`（403 行）  
> - 现有存储：`task_specs.workflow_spec_json`（拓扑 JSON）+ `workflow_nodes` 表（运行态行，`db.rs:351-364`）+ `workflow.nodes` 只读 RPC（`server.rs:991`）

---

## 1. 结论：能做，而且现在做收益很大；但要按「状态机 + 版本化原子变更」做，不是改 JSON 字符串

当前架构有两个天然适合做动态工作流的基础：

1. **拓扑与运行态本来就分表存放**：`task_specs.workflow_spec_json` 存 `WorkflowSpec { nodes: [{id, kind, goal, dependsOn, ...}] }`（定义），`workflow_nodes` 表存 `(status, child_task_id, attempt, summary)`（状态）。新增/修改定义不必推翻存储结构。
2. **调度器已经是事件/轮询驱动的单循环**：`run_workflow_loop`（`workflow.rs:260`）按 `pending + depends_on 全部 done/skipped` 选择可运行节点。只要新增节点以 `pending` 写入、移除节点从可调度集合排除，现有的「满足依赖即调度」循环天然能接纳新节点继续执行，而不需要重启整个工作流。

但目前直接加动态编辑会立即撞上的 4 个现实障碍（均已在前一轮实测复现）：

- **Gate 消费与状态不严谨**：`resolve_gate` 不校验 choice（任意值让节点永久卡 `waiting_gate`），`retry_node/skip_node` 后父任务状态停在 `waiting_gate`；`handled_gates` 是内存集合。动态删除一个正处于 `waiting_gate` 的节点若不联动关掉它的 open Gate，就会留下永远点不掉的孤儿门禁。
- **启动/重入会重置已完成节点**：`workflow.rs:249-251` 每次进入循环把所有节点无条件写成 `pending`。动态改图触发重新进入循环时，会把已经 `done` 的节点全部重跑一遍。
- **跨节点文件成果不流动（P0-3）**：上游 agent 在各自独立游离 worktree 写文件，下游命令在原目录验收。增删节点再灵活，新加的验证节点依然看不到上游代码成果。
- **只有 500ms 轮询、无变更通知**：`workflow.rs:392` 固定 `sleep(500ms)` 且每 tick 重复查 2–3 次节点表、拉 50 条已解决 Gate 在内存过滤；改图后最长要 500ms+ 才生效，重试也串行慢。

因此正确路线是：**前置修复 3 个工作流基础缺陷 + 引入「单一事务式图变更入口 `workflow.mutate` + 图版本号 CAS + 纯函数变更规划器 + 按 `nodeAttempt` 精确消费 Gate」**。

---

## 2. 动态工作流的三种能力层级（为什么值得做成 Super-agent 主特性）

动态工作流不只是「人手动加减节点」，它对 Super-agent 的核心价值分三层：

| 层级 | 谁发起变更 | 典型场景 | 审批与自治策略 |
| --- | --- | --- | --- |
| **L1 人在回路动态编排** | 用户（桌面 App / Tern / CLI） | 跑之前拼 DAG；执行中在尾部加一个「顺便生成 GitLab MR」节点；删掉不需要的节点；跳过卡住的非关键节点 | 本地直接生效（遵守状态矩阵）；远端写操作走 `task:submit`/`local:control` scope，破坏性删除已完成节点可要求确认 |
| **L2 失败后分支调整（半自动）** | Core 规则 / 用户一键 | 某节点连续失败或进入预算上限时，除了 `retry/skip/abort`，还能「插入一个诊断子节点」「从失败节点后分叉两条修复路线」 | 建议变更自动展示 diff（增/删/改边），按自治档位 A1/A2/A3 决定直接生效或开 `graph_edit` Gate |
| **L3 Agent 自主改图（Super-agent 动态规划）** | Planner / Orchestrator Agent 通过受控工具或 RPC 提议 | 初始 Planner 根据目标生成 4–8 个节点的定制 DAG（不再是写死的 impl→check）；移动端节点发现闪退后，自动在交付前插入「修复闪退」与「复验」节点；一个方案证伪后删除无效分支、追加替代方案分支 | 通过统一的 `workflow.mutate { actor: "agent", ... }` 入口，服务端按 Policy 做权限判定（禁止删除受保护的最终独立验收节点、禁止扩大隔离逃逸；A2 下新增测试/验证节点自动允许，删除已完成节点需 Gate） |

**L1 必须先打牢（数据模型、事务、版本、状态矩阵对 L1/L2/L3 完全通用）**；L2/L3 只是调用方换成 Planner 提示词工具 + Policy 自动审批策略，引擎层无需重写。

### 一个杀手级交互：完成后追加节点继续跑（Continue-after-Done）

持久化 DAG 相比一次性 Agent 会话的独特优势：当工作流已到 `done`（或 `failed`），用户在图上追加一个「跑全量 UI 回归」或「生成 MR」节点时，系统把父任务状态从 `done` 置回 `running`，**保留所有已完成节点的 `done` 结果与上下文摘要，只执行新追加/重新置为 pending 的节点**。这让「接着上一个任务成果继续派生工作」零成本完成。

---

## 3. 数据模型与状态机设计

### 3.1 拓扑扩展（`WorkflowSpec` / `WorkflowNodeSpec`）

`task_specs.workflow_spec_json` 继续存定义，新增向后兼容字段（全部 `#[serde(default)]`，旧库 JSON 无需迁移即可读）：

```rust
pub struct WorkflowSpec {
    #[serde(default)] pub name: Option<String>,
    #[serde(default)] pub max_parallel: Option<usize>,
    pub nodes: Vec<WorkflowNodeSpec>,
    // 拓扑版本号随每次成功 mutate 递增（也冗余写入 tasks 表列做 SQL CAS，见 3.3）
    #[serde(default = "default_graph_version")] pub graph_version: i64,
}

pub struct WorkflowNodeSpec {
    // 现有字段保持不变：id, title, kind(agent|command|mobile), goal, cwd, driver_kind,
    // isolation_mode, verify_commands, command, mobile, depends_on, optional, timeout_sec
    #[serde(default)] pub origin: Option<String>,       // "user" | "planner" | "agent" | "builtin"
    #[serde(default)] pub locked: Option<bool>,          // 关键验收节点防误删（删除需显式 force 或 Gate）
    #[serde(default)] pub notes: Option<String>,         // 节点说明/验收要点（注入子任务 prompt）
}
```

顺手修掉现存死配置：`workflow.rs:245` 目前只读 `spec.max_parallel.unwrap_or(3)`，从不读 `settings.set` 里允许设置的 `workflow.maxParallel`（`server.rs:1181` 在允许键列表里但引擎不读）。改为：优先级 `spec.max_parallel`（ mutate 时持久化进 spec）→ `meta_get("workflow.maxParallel")` → 默认 `3`，统一 clamp `1..=8`。

### 3.2 节点运行态状态机（严格枚举，去掉中文猜测匹配）

`workflow_nodes.status` 统一收敛为以下明确状态：

```
pending ──(依赖就绪 & 并发槽有空)──▶ running ──▶ done
  │                                   │
  │ (上游 failed/cancelled 传播? 见规则)│ (节点/子任务开阻塞 Gate)
  │                                   ▼
  │                              suspended_gate ◀──▶ 裁决后回 pending 或 running
  │                                   │
  ▼                                   ▼
skipped ◀──(人工 skip / optional 跳过)┘
failed / cancelled ──(retry_node / retry_subtree)──▶ pending（attempt 在下次调度时 +1）
任何非 running 终态前状态 ──(removeNode)──▶ removed（墓碑保留审计，默认不展示、不参与调度）
```

- **终态定义统一**：工作流完成判定只看**当前图中有效（`status != "removed"`）节点**是否全部为 `done | skipped`（且内存 `running` map 为空）。空图规则：允许初始空图（作为草稿不启动），运行中删到最后一个节点时给出校验错误（至少保留 1 个节点）或按显式 `allowEmptyComplete` 结束，避免误删成空图后卡死。
- **父任务 `status` 派生规则**（不再散落手工 patch）：
  - 存在有效节点 `status == "suspended_gate"` 且有关联 open Gate → 父 `status = "waiting_gate"`；
  - 否则若有 `pending/running` 有效节点（含刚追加的节点）或内存 `running` 非空 → 父 `status = "running"`（并清空多余的 `waiting_gate`）；
  - 全部有效节点 `done|skipped` → 父 `status = "done"`（写 `task_done` 事件一次，用 `completion_notified_version` 防止重复发完成事件）；
  - 全部剩余路径因 `abort` 取消 → `cancelled`；无恢复路径失败（未启用重试且用户选 `fail_workflow`）→ `failed` 并写 `task_failed`（目前 `workflow.rs` **从不写 `task_failed`**，父失败路径只有取消，工作流失败终态事件本身也是缺失项！）。
- **上游失败的下游传播规则**：当前代码中，如果上游节点失败且**不**经过 Gate（例如 `optional` 失败置 `skipped` 可继续；非 optional 必开 Gate），若上游最终被置为 `cancelled` 而没有置 `skipped`，下游 `depends_on` 检查只认 `done|skipped`（`workflow.rs:348`），导致下游节点永远停在 `pending`、父 loop 永不完成也不失败（`all_terminal` 只认 `done|skipped`，于是无限 500ms 空转）——**这是现有引擎又一处隐蔽死循环：非 optional 失败被 cancel、或重试子任务被外部 `task.cancel` 取消后，节点状态既不回 pending 也不标 failed，父 loop 永久空转卡死**。
  - 设计修复：`execute_node` 轮询看到子任务 `cancelled` 时，把该节点标记为 `failed`（`summary = "子任务被取消"`）并走标准失败 Gate（可重试/跳过/终止），而不是留在 `pending`/`running` 无出口；对 `waiting_gate`/`budget_exhausted` 等阻塞态显式映射为 `suspended_gate` 并转发可见通知，不再按运行超时倒计时杀掉（超时计时只在节点 `running` 时累计）。

### 3.3 SQLite 轻量迁移（向后兼容现有库）

`db.rs` 启动迁移段使用 `ALTER TABLE`（先检查列是否存在，项目 `db.rs` 现有迁移方式保持一致）：

- `tasks` 表加列 `workflow_graph_version INTEGER NOT NULL DEFAULT 1`；
- `workflow_nodes` 表加列 `last_gate_id TEXT` 和 `last_gate_attempt INTEGER`（精确记录该节点已消费的 Gate id 与节点 attempt 轮次，杜绝历史 Gate 重放）；
- 不需要新建大表：每次变更审计直接作为一条领域事件写入现有 `events` 表（`kind = "workflow_graph_mutated"`，payload 含 `{baseVersion, graphVersion, actor, reason, opsSummary, addedIds, removedIds, rewiredEdges}`）。因为走 `emit_event_tx` 写 `events` 表，**现有 `bridge.subscribe` 增量推送和 `context.events` 历史查询零改动即可把改图事件实时推给所有客户端并进入时间线展示**！

---

## 4. 变更操作的语义与节点可变更矩阵

### 4.1 统一变更入口 `workflow.mutate`（批处理原子应用）

不要为 add/remove/update 分别写 3 套各自读写 DB 的逻辑（容易产生半完成的图）。对外只暴露一个事务入口（可加语法糖 RPC 内部都转成 ops 调用同一纯函数）：

```json
{
  "taskId": "task_xxx",
  "expectedGraphVersion": 3,
  "idempotencyKey": "mut-client-001",
  "reason": "在移动端验证前插入安全扫描节点",
  "actor": "human",
  "ops": [
    {
      "op": "addNode",
      "node": { "id": "sec_scan", "title": "安全扫描", "kind": "command", "command": "./scripts/sec_scan.sh" },
      "insertAfter": ["impl"],
      "before": ["mobile_verify"]
    }
  ]
}
```

支持的 `ops`（一次调用可携带多个，**同一事务内全部应用或全部回滚**）：

| `op` | 参数 | 行为语义 |
| --- | --- | --- |
| `addNode` | `node`（完整 `WorkflowNodeSpec`，id 缺省自动生成可读 id）, `insertAfter?: [id]`, `before?: [id]` | 新增节点（初始 `pending`）。若只给 `insertAfter` 未给 `dependsOn`：默认 `dependsOn = insertAfter`；同时给 `before` 时，把 `before` 列表里**原本直接依赖 `insertAfter` 的下游边**自动改接到新节点之后（经典「插入中间节点」语法糖，见下例）。`before` 与显式 `dependsOn` 冲突时校验报错 |
| `removeNode` | `nodeId`, `rewire?: "bypass"\|"detach"\|"error"`（默认 `bypass`）, `force?: bool` | 对非 running 节点标记 `removed`。`bypass`：若 `X` 上游有 `{U}`、下游有 `{D}`，则把 `D` 的依赖中 `X` 替换为 `{U}`（保留上下游顺序衔接，在响应 `rewiredEdges` 返回改了哪些边给用户看）。`detach`：仅从下游依赖中删掉 `X`（不补上游边）。`error`：若仍有下游依赖 `X` 则拒绝删除并返回依赖列表。若节点处于 `suspended_gate`，同事务取消其关联 open Gate |
| `updateNode` | `nodeId`, `patch`（`title/goal/command/verifyCommands/driverKind/timeoutSec/optional/notes`）, `resetToPending?: bool` | `pending` 节点直接改；`done/skipped` 节点默认拒绝改参数（提示需 `resetToPending: true` 重跑），`resetToPending=true` 时把节点改回 `pending`（并返回警告 `invalidatedDownstream` 列出已完成的下游供调用方决定是否一起重跑） |
| `setDependencies` | `nodeId`, `dependsOn: [...]` | 改连线（增/删依赖边）。对 `running` 禁止；对 `pending` 直接生效（保证无环、不依赖 `removed` 节点）；若依赖了已 `done` 的新上游，调度器自然等所有依赖满足（已 done 的立即可用） |
| `retryNode` | `nodeId`, `includeDownstream?: bool`, `reason?: string` | 将 `failed/cancelled/done/skipped` 节点重置为 `pending`（`includeDownstream=true` 时把所有传递下游的非 running 节点一并重置为 `pending`）。重置后该节点下次调度会用 `previousFailureSummary`（取上次 summary）拼进新子任务 prompt，**避免盲跑重蹈覆辙**。父状态若已 `done` 则回到 `running` |
| `cancelNode` | `nodeId`, `remove?: bool` | 对 `running` 节点的子任务执行带 epoch 取消并等待子进程停止后标 `cancelled`（`remove=true` 时再置 `removed`），关联 open Gate 同事务取消；不会留下后台孤儿循环 |
| `setMaxParallel` | `maxParallel: number` | 更新运行时并发上限（1..8），持久化进 spec 立即对后续调度生效 |

**插入语法糖示例**：现有 `impl → mobile_verify`。调用 `addNode { id:"sec_scan", kind:"command", command:"./scan.sh" }, insertAfter:["impl"], before:["mobile_verify"]`，纯函数规划器自动产出新边：`impl → sec_scan → mobile_verify`（原 `impl → mobile_verify` 移除），无需调用方算两条边，也不产生环。

### 4.2 节点状态 × 操作可变更矩阵（纯函数强制校验）

| 节点当前状态 | `addNode`（作为下游引用它） | `updateNode` | `setDependencies`（改它依赖） | `removeNode` | `retryNode` |
| --- | --- | --- | --- | --- | --- |
| `pending` | ✅ | ✅ 直接生效 | ✅（重验 DAG） | ✅（处理 open gate 若有） | 无需（已 pending） |
| `running` | ✅（下游本来就等它） | ❌ 返回 `NODE_RUNNING`（提示改用子任务插话 `prompt.submit`） | ❌ 返回 `NODE_RUNNING` | ❌ 需用 `cancelNode` 两步完成 | ❌ 提示先取消或等完成 |
| `suspended_gate` | ✅ | ❌ 先裁决或取消 Gate | ❌ | ✅ 同事务取消该节点 open Gate | ✅ 同时取消旧 open Gate 后重置 pending |
| `done` / `skipped` | ✅ | 默认 ❌；`resetToPending=true` 允许并告警下游 | 默认 ❌（已完成节点加新依赖需走 retry）；允许只删冗余边？统一走 retry 语义 | ✅ 允许（若 `locked=true` 需 `force:true` 或 Gate） | ✅（可带子树） |
| `failed` / `cancelled` | ✅ | ✅ 仅改参数（保持 `failed`/`cancelled`，由 `retryNode` 触发执行） | ✅ | ✅ | ✅ |

> 正交原则：`updateNode` 只改定义不改运行状态（除非显式传 `resetToPending: true`）；`retryNode` 是触发重新进入 `pending` 的唯一入口，状态变更明确可预测。

---

## 5. 并发与一致性：单写者状态机 + 乐观版本控制 + 即时唤醒

### 5.1 谁能写什么（消除竞态）

- **运行态（`running/done/suspended_gate` 等生命周期迁移）的唯一写者**：该工作流的唯一 `run_workflow_loop` 任务（配合现有 `loop_running` CAS + 修复后的单 loop 保证，外部 `switch_driver` 等不得绕过）。
- **`workflow.mutate` RPC 不写 `running` 状态**：只在 SQLite 事务中：
  - 校验 `expectedGraphVersion == tasks.workflow_graph_version`（不符返回 `VERSION_CONFLICT` 并附最新 `graphVersion` 与 `spec`，让 UI/Agent 拉新合并后重试，绝不静默覆盖另一端的并发编辑）；
  - 跑纯函数 `plan_graph_mutation` 得到变更计划（检查状态矩阵、DAG 合法性、上限）；
  - 在**同一个事务**里写新 `workflow_spec_json`、`graph_version = old + 1`（带 `WHERE workflow_graph_version = old` 原子 CAS）、upsert 新增/修改的 `pending` 行、标记 `removed` 行、取消关联孤儿 Gate、插入 `workflow_graph_mutated` 事件；
  - 事务提交后：更新父任务派生 `status`（若从 `done` 因新 pending 节点唤醒则改回 `running` 并确保 loop 在运行）→ `hub.publish_push("overview", ...)` → `rt.wf_notify.notify_waiters()` **立即唤醒调度循环**。
- **调度循环主结构改造**：
  - `TaskRuntime` 新增 `wf_notify: tokio::sync::Notify`（或每个任务 runtime 通用 `wake_notify: Notify`）。循环末尾用 `tokio::select!` 同时等待 `tokio::time::sleep(Duration::from_millis(500))` 与 `rt.wf_notify.notified()`：Gate 裁决、节点完成、动态改图、取消事件都主动 `notify_one()/notify_waiters()`，响应从「平均 250ms 轮询延迟」降到毫秒级，空闲时不做无谓高频 SQL。
  - `running: HashMap<String, RunningNodeHandle>`（记录 `node_id -> (attempt, JoinHandle/CancellationToken)`）与 DB 行在 loop 启动时做一次对齐：DB 中 `done/skipped/removed` **原样保留**；DB 中 `running` 但当前内存没有对应活跃 future 的（例如上轮异常退出遗留）按恢复策略续接其 `childTaskId`（若子任务 loop 仍活跃）或重置 `pending`。
  - Gate 消费**去掉 `handled_gates` 内存 HashSet**，改为按状态匹配：`list_gates(Some("resolved"))` 只处理 `gate.context.nodeAttempt == 当前节点表行 attempt` 且 `node.status == suspended_gate` 且 `gate.id != node.last_gate_id` 的 Gate，同事务把 `last_gate_id` 写入节点行。创建 Gate 时在 `context` 里同时写入 `"nodeAttempt": 当前attempt`。这样旧轮次的 Gate 永远不可能把第 2 轮正在运行的节点改回 `pending`。

### 5.2 纯函数规划器（便于单测与推理）

新建 `native/crates/workstation-server/src/workflow_edit.rs`（纯逻辑模块，不依赖 async / DB）：

```rust
pub struct MutationContext {
    pub spec: WorkflowSpec,
    pub node_states: HashMap<String, String>, // node_id -> runtime status
    pub graph_version: i64,
}
pub struct PlannedMutation {
    pub next_spec: WorkflowSpec,
    pub node_upserts: Vec<PlannedNodeState>, // (node_id, target_status_or_none, attempt_reset, summary)
    pub removed_node_ids: Vec<String>,
    pub cancel_gate_node_ids: Vec<String>,
    pub rewired_edges: Vec<(String, String, String)>, // (dependent_id, old_dep, new_dep)
    pub warnings: Vec<String>,
    pub parent_should_run: bool, // 是否因新 pending 节点需要父 loop 保持/恢复运行
}
pub fn plan_graph_mutation(ctx: &MutationContext, ops: &[GraphOp]) -> Result<PlannedMutation, String>;
```

纯函数可做 25+ 个细粒度单元测试覆盖：插入自动接线、删除旁路/strict error、成环拒绝、自依赖拒绝、删除最后节点、状态矩阵拒绝、版本冲突、locked 节点保护、`done` 后追加唤醒、重跑子树闭包计算、并发同批 ops 依赖顺序（先加 B 再让 A 依赖 B）。

---

## 6. RPC、权限与审计设计

新增 RPC（`server.rs` 路由 + `auth` scope）：

| RPC | Scope | 说明 |
| --- | --- | --- |
| `workflow.getGraph`（保留 `workflow.nodes` 兼容，内部调用同一实现） | `local:read`（远端映射现有 `task:read`/read scope 规则） | 返回 `{spec, graphVersion, nodes（有效+removed 可选 includeRemoved）, layers（拓扑分层数组方便 UI 画列）, maxParallel, canMutate}` |
| `workflow.mutate` | 本机 `local:control`；远端需 `task:submit`（或专门 `workflow:edit` scope）+ 破坏性 op（删除 done/locked 节点、取消 running 节点）在非 full 权限下要求 step-up（沿用现有 `gate:resolve:elevated` / TOTP 提权模式） | 参数 `{taskId, expectedGraphVersion, idempotencyKey, reason, actor, ops}`；`idempotencyKey` 存到 mutation 事件并在重试时按 key 去重返回上次结果（修现有 Gate/launch 幂等只查一半的通病） |
| `workflow.validate`（可选便捷只读接口） | `local:read` | 校验一段候选 `WorkflowSpec` 并返回分层 `layers`、环/错误信息、预计可并行起点，供 UI 编辑弹窗实时预览「可插入位置」和「删节点后接线预览」（也可纯前端算同一规则，服务端复核为准） |

**审计与可解释性**：
- 每次 mutate 写一条 `workflow_graph_mutated` 事件进 `events`（带 `actor, reason, addedIds, removedIds, rewiredEdges, graphVersion`）。
- 时间线 `timeline.rs` 识别该事件渲染为一张「工作流变更卡」：`+ 新增「安全扫描」 · 接线 impl → sec_scan → mobile_verify · 操作者：human · v3 → v4`。若由 Agent 发起且需人工批准，先开 `graph_edit` Gate（choices：`apply_graph_edit` / `reject_edit`），用户批准后 loop 应用同一份 `ops`（payload 存在 gate context）——**实现「Agent 提议改图，人类一键审批后原子生效」零额外机制**。

---

## 7. 桌面端（NSH）与 Tern / CLI 交互落地

### 7.1 桌面 NSH 客户端（升级现有 `context_panel.rs` 的 `dag_view`）

现有基础已经具备：`计划与上下文 → 工作流 DAG` 子标签（`ctx-sub-dag`）已经在渲染 `workflowNodes`（`context_panel.rs:209`），并且每张卡已有「打开子任务 →」跳转按钮（`select_task` 跳转）。在此之上增量升级：

1. **顶部工具条**：
   - `+ 添加节点` 主按钮（琥珀/主色实心）：弹出窗口内覆盖层编辑弹窗（复用现有 `modal_card` + `text_field` + `select_pills`，零 WebView）：
     - 节点类型分段：`Agent 子任务` / `命令验证` / `移动端验收`；
     - 标题与目标/命令输入框；
     - **插入位置选择**：用可点选的多选依赖列表（或快捷下拉 `插入到选中节点之后` / `追加到交付末尾`）+ `插到这些节点之前` 选择器，所见即所得显示预览文案 `将接线：impl → [新节点] → mobile_verify`；
     - 驱动选择（继承父级 / omp / ACP）、隔离方式（默认继承父集成工作区）、超时与可选开关。
   - `并发度` 步进控件（1–8，调 `setMaxParallel`）；`刷新`；显示当前 `图版本 v4`。
2. **按拓扑层分组的 DAG 画布式列表**：用 `workflow.getGraph` 返回的 `layers`（或纯函数按 `dependsOn` 分层）分栏/分组显示 `第 1 层（可并行起点）` → `第 2 层` …，每张节点卡显示：类型图标与标题、状态胶囊（使用现有动态状态胶囊）、依赖 chips（`依赖: impl`）、耗时/轮次（`#1`）、摘要行、`打开子任务 →`（有 `childTaskId` 时）以及按状态矩阵启停的操作按钮：
   - `编辑`（`pending` 或改参数弹窗）
   - `重跑` / `重跑含下游`（`done/failed/skipped`）
   - `跳过`（`suspended_gate` / 非关键节点）
   - `移除`（`pending/done/failed`；点击弹出轻量确认，**明示自动接线预览**：`删除「安全扫描」后将改为：impl → mobile_verify`；`locked` 节点需勾确认）
   - `取消并移除`（`running` 节点红色按钮，走 `cancelNode{remove:true}`）
   - 正在执行的节点卡上提供 `插话`（直接选中该 `childTaskId` 并聚焦插话输入，而不是去改运行中 goal）。
3. **实时同步与冲突处理**：
   - 现有推送链路已订阅域事件与 `overview`，`workflow_graph_mutated` 事件到达后标脏触发 `workstation.mission` 拉取，UI 近实时更新节点卡；顶部图版本 `graphVersion` 本地缓存，点提交时携带 `expectedGraphVersion`。
   - 若返回 `VERSION_CONFLICT`：弹非阻断 Toast「工作流已被其他窗口或 Agent 更新，已刷新最新版本」并立即重新拉取图，保留用户弹窗中未提交的草稿文本供用户确认后再点一次提交（不丢输入！）。
4. **完成后追加面板**：当工作流为 `done` 时，DAG 页顶部显示一条温和提示 `该工作流已完成 · 你可以继续添加节点扩展交付，原有已完成结果会保留`，加节点按钮保持高亮可用。

### 7.2 Tern 插件 / `workstation` CLI / Agent 工具

- `workstation` CLI 补齐：
  - `workstation workflow show --task <id>`（打印拓扑 + 分层 + 状态）
  - `workstation workflow add --task <id> --after impl --before mobile_verify --kind command --cmd "./scan.sh" --title "安全扫描"`（内部调 `workflow.mutate` 先 `getGraph` 拿 version）
  - `workstation workflow remove --task <id> --node scan --rewire bypass`
  - `workstation workflow retry --task <id> --node scan [--downstream]`
  - 修掉现有 `workstation launch` 的 `--autonomy` 解析 bug 并支持 `--workflow-spec <json或文件>`。
- Tern 插件：其窗口与 Luau 沙箱已支持 RPC 调用，可后续在 Tern 侧栏任务详情加一个简版「节点列表 + 添加命令节点/移除/重试」薄面板（走同一 `workflow.mutate` RPC，无需另写后端）。
- Agent 工具（Planner 自动改图 L3）：在 omp overlay 或后续 planner prompt 中提供受控改图指令通道（例如 Agent 通过特定结构化输出或本地 RPC bridge 调 `workflow.mutate { actor: "agent" }`），服务端 Policy 拦截：禁止 `removeNode` 受保护验收锚点节点、禁止把 `cwd` 改到工作区外、禁止降低验收标准（`verifyCommands` 只能增加不能清空！），其余按档位放行或开 `graph_edit` Gate。

---

## 8. 前置必须修复的底座问题（对应审计报告条目）

动态增删节点在以下底座修好后落地才可靠，建议直接合并进同一实施计划的第一阶段：

| 前置项 | 对应审计条目 | 对动态工作流的必要性 |
| --- | --- | --- |
| 统一集成工作区 + 子任务继承父 `verifyCommands/protectedPaths/autonomyProfile/driverKind` + 父成本归集 | P0-3 | 不修好这个，动态插入的验证节点读不到上游代码改动，加节点等于加摆设 |
| Gate `choice` 强校验、禁止 `allow_once` 隐式别名、Gate 携带 `nodeAttempt` 并按 attempt 精确消费、孤儿 Gate 随节点取消/删除联动关闭 | P0-4 | 动态移除/跳过/重试节点时最容易产生孤儿 Gate 与旧裁决重放 |
| 启动保留 `done/skipped` 节点状态、识别 `budget_exhausted` 子任务状态、取消/失败下游传播规则闭合 | P0-4 / P1-10 / 3.2 节补充 | 动态改图后重新调度不能把已完成节点清零重跑，也不能因子任务状态未覆盖而死循环 |
| `loop_epoch` + `CancellationToken` 真正停止运行中的节点子任务/子进程、循环退出写终态兜底 | P1-6 / P1-11 | 「取消并移除 running 节点」必须能真正停掉后台子进程而不是假取消 |
| `Notify` 即时唤醒替代纯 500ms sleep + 每 tick 合并单次 SQL 快照读取 | 性能与即时性 | 增删节点、改连线即时响应，而非慢半拍重读 |

---

## 9. 分阶段实施计划与验收测试清单

### 阶段 A（底座与纯逻辑核心，约占总工作量 35%）

1. SQLite 轻迁移：`tasks.workflow_graph_version`、`workflow_nodes.last_gate_id / last_gate_attempt`；Gate `context` 带 `nodeAttempt`；`resolve_gate` 校验 choice；按 attempt 消费 Gate。
2. 集成工作区与父契约继承（顺序共享集成树 + 并行独立子目录/分支显式合并的基础实现；先做顺序共享集成树 + 无依赖并行子目录隔离的稳妥版，减少首版合并复杂度）。
3. 新建 `workflow_edit.rs` 纯函数规划器 + 25 个单元测试；重写 `workflow.rs` 主循环使用持久化状态机 + `Notify` + `CancellationToken` + 派生父状态。

### 阶段 B（服务端 RPC + 幂等与权限，约占总工作量 25%）

1. 实现 `workflow.getGraph`（保留 `workflow.nodes` 兼容）与 `workflow.mutate`（原子事务、版本 CAS、idempotencyKey 去重、领域事件 `workflow_graph_mutated`、overview/Notify 推送、远端 step-up 权限）。
2. 16+ 个服务端真实集成测试（全部正向断言正确行为）：
   - 运行中在尾部 `addNode` → 自动被调度执行并输出文件，`done` 后追加节点唤醒父任务只跑新节点（原 `done` 节点 prompt 次数不增加）；
   - `insertAfter + before` 自动接线 `impl → sec_scan → mobile_verify` 无环；
   - `removeNode` 默认 `bypass` 自动把上下游接上（`A → X → B` 删 `X` 变 `A → B`），`rewiredEdges` 返回正确；`error` 模式拒绝；
   - 删除处于 `suspended_gate` 的节点后该节点 open Gate 自动变 `cancelled`，父状态正确恢复，0 孤儿门禁；
   - 并发 `expectedGraphVersion` 旧版本提交返回 `VERSION_CONFLICT` 不覆盖；两个不同 `idempotencyKey` 或同 key 重试行为正确（同 key 重复请求不重复加节点）；
   - `running` 节点 `updateNode`/`removeNode` 被拒；`cancelNode` 后子进程真实终止、状态落 `cancelled` 而非 `done`；
   - 循环依赖 `addNode`/`setDependencies` 100% 拒绝且原图不变；非法 choice 拒绝；Agent 删 `locked` 验收锚点节点被拦截；
   - 服务重启后图版本、已完成节点与运行拓扑完整恢复，不重跑已完成节点。

### 阶段 C（桌面 NSH 交互界面，约占总工作量 30%）

1. `state/workflow_edit.rs`（新模块，遵循现有 `state/` 分领域结构）：`workflow_nodes_spec` 缓存、`graph_version` Signal、`wf_editor_open` / `wf_editor_draft` 状态、`fetch_workflow_graph`、`submit_workflow_ops`（处理 `VERSION_CONFLICT` 自动拉新保留草稿并提示）。
2. `context_panel.rs` `dag_view` 升级：分层分组展示、依赖 chips、添加/编辑/移除确认（含接线预览）/重跑/取消移除按钮与弹窗；完成后追加引导条；图版本徽标。
3. 桌面测试：Headless 纯 Rust UI 测试（按钮点击触发正确 `workflow.mutate` RPC params、状态禁用逻辑）+ 真实 `workstation-server` 离屏 AppKit E2E（点开 DAG 页 → 添加命令节点 → 运行到完成 → 删除中间节点 → 截图入画廊），保留所有原有 `test_id` 不破坏现有 10 个平台测试。
4. 同步更新 HTML 可点击交互稿（`docs/design/workstation-v2-interactive.html`）的 DAG 页：支持在原型里动态增/删/重跑节点并演示运行中追加节点（交互稿内自测同步补断言）。

### 阶段 D（Super-agent 自主改图 L2/L3，后续增强）

1. 内置 Planner 支持生成初始定制 DAG（`mode: "workflow"` 且未传 `workflowSpec` 时可由 Planner 节点产出动态 DAG，替代或可选替代写死的 `builtin_workflow`）。
2. 提供 Agent 改图通道（结构化工具调用 `workflow.mutate`）+ Policy 护栏（保护锚点节点、禁止删改验收命令降级）+ `graph_edit` Gate 审批卡 UI（展示改图 diff 一键批准）。

---

## 10. 关键设计取舍总结

- **节点移除用软删除（`removed` 墓碑）而不是物理 DELETE**：保留 `child_task_id` 与历史执行轨迹可追溯，也避免循环引用/旧异步回调找不到行；UI 与调度默认过滤 `removed`。
- **拓扑变更走单一原子 `workflow.mutate` + `expectedGraphVersion` CAS**：复用本项目已经验证好用的 Gate `expectedRevision`/`actionDigest` 防冲突模式，解决多端（App + Tern + CLI + Agent）同时改同一工作流的覆盖问题。
- **运行态只由 loop 单写者推进，RPC 只改定义与 `pending` 意图**：从架构上避免 RPC 与调度器互相覆盖节点状态；`running` 节点要改参数一律走子任务 `steer`，要删除一律先 `cancelNode`。
- **先做 L1（人动态编排）做扎实，同一引擎无缝承载 L2/L3（Agent 提议/自主改图）**：底层 API、事务、Gate 审批与审计事件完全共用。


---

## 实施状态与原提案差异说明（2026-12-30 落地后补充）

### 已落地的部分（可直接使用）

| 模块 | 实际落点 | 实现说明 |
| --- | --- | --- |
| 纯函数变更规划器 | `native/crates/workstation-server/src/workflow_edit.rs` | `GraphOp`（serde tag `op`，camelCase 字段）支持 7 种：`addNode`（`insertAfter`/`before` 自动接线）、`removeNode`（`rewire: bypass|detach|error`，`force`）、`updateNode`（`patch`/`resetToPending`）、`setDependencies`、`retryNode`（`includeDownstream` 反向 BFS 重置非运行下游）、`cancelNode`（`remove` 可同事务先停子任务再移除）、`setMaxParallel`。每次 op 后去重 `dependsOn` 并跑 `validate_dag` 强校验，任一 op 失败整批返回 `INVALID_INPUT` 不产出部分状态。内置 **15 个规划器单元测试**。 |
| 原子持久化 + 版本 CAS + 幂等 | `store.rs` `apply_workflow_mutation` + `Supervisor::apply_workflow_mutation` | `tasks` 表新增 `workflow_graph_version` 列（新库建表含列，旧库 `PRAGMA table_info` 检查 + `ALTER TABLE` 幂等迁移）；`WorkflowSpec` 增加 `graph_version` 字段。整个变更在 `self.tx` 单个 SQLite 事务内完成：读当前版本与 spec → 幂等检查 `meta` 键 `wf_mut:<taskId>:<idempotencyKey>`（命中直接返回上次结果且 `idempotentReplay:true`，不重复加节点/执行） → CAS 校验 `expectedGraphVersion`（不符返回 `VERSION_CONFLICT`） → 执行规划器 → 写 `task_specs` 与 `workflow_graph_version` → upsert 节点状态 → 把 `removed` 节点行软删为 `status='removed'`（`list_workflow_nodes` SQL 过滤） → 同事务把受影响节点 open `workflow_node_failed` Gate 置 `cancelled` → 父状态派生更新 → 写 `workflow_graph_mutated` 领域事件和幂等结果 → 提交后广播事件。事务外取消被标记子任务、唤醒 `wf_notify`、必要时自动 `spawn_loop`（实现 `done` 后追加只跑新节点）。 |
| 状态矩阵 | 规划器内强制执行 | `pending`：可改参/改依赖/删/取消；`running`：拒改参/拒改依赖/拒直接移除/拒 retry（提示插话或先 `cancelNode`）；`waiting_gate`：拒改参/拒直接改依赖，可 `removeNode` 或 `retryNode` 或 `cancelNode`（均同事务取消 open `workflow_node_failed` Gate）；`done`/`skipped`：改参需 `resetToPending:true`（返回已完成下游未连带重跑的 `warnings`），拒直接 `setDependencies`，可 `removeNode`（`locked:true` 需 `force:true`）/ `retryNode`；`failed`/`cancelled`：可改参（保持原状态直到 `retryNode` 或 `resetToPending`）/改依赖/删/重跑。删除最后 1 个非移除节点拒绝。 |
| Gate 精确消费与启动不重跑 | `workflow.rs` `run_workflow_loop` | 不再使用内存 `HashSet handled_gates`：失败 Gate `context` 带 `{nodeId, nodeAttempt}`，节点置 `waiting_gate`；消费 resolved Gate 时只处理当前行仍为 `waiting_gate` 且 `nodeAttempt == row.attempt` 的记录，并立即把行迁移到 `pending`/`skipped`/`cancelled`——状态一旦离开 `waiting_gate` 即天然幂等，进程重启后也不会重放。创建 Gate 带 `idempotency_key = wfnf:<parent>:<nid>:a<attempt>`。loop 启动**只给 DB 中不存在的节点插入 `pending` 行**，绝不重置 `done`/`skipped`/`waiting_gate`。父 `status` 派生维护：有 open 父门禁才 `waiting_gate`，清空后恢复 `running`。 |
| 父集成工作区与契约继承 | `supervisor.rs` + `workspace.rs` + `workflow.rs` | `run_loop` 把 `prepare_workspace` 与租约心跳放在 workflow 分支**之前**，父工作流同样准备集成工作区（如 worktree）并写回父 `effectiveCwd`。子 agent 未显式指定 `cwd`/`isolationMode` 时默认在父集成目录以 `in-place` 运行，`PreparedWorkspace` 新增 `lease_holder`（`parent_task_id`）与 `family_shared` 实现同家族租约重入且子任务释放不误删父租约。子继承父 `verifyCommands`（节点未配时）、`protectedPaths`（并集 + 脚本自动保护）、`autonomyProfile`、`driverKind`、`maxAttempts` 以及父任务级 `__task_driver` 覆盖；重试把上一轮 `prev_summary` 失败原因注入新 goal。节点显式指定了 `cwd`/`isolationMode` 时尊重节点配置（已有并行子目录测试继续并行）。 |
| 调度冲突域与人工挂起 | `workflow.rs` | 解析后目标目录规范化（`canonicalize`）后建立冲突域：与当前正在运行节点目标路径相同的候选节点本轮跳过，不同子目录照常并行且受 `maxParallel`（在线可改）约束。子任务 `budget_exhausted`/`waiting_gate`/`paused`/`stagnated` 视为等人工挂起态，**不计入节点有效执行超时**（`active_elapsed_ms` 只在活跃态累加），父任务 `childOpenGates` 聚合子任务 open Gate 供直接裁决。每 tick 重新从 DB 加载 `WorkflowSpec`（因此运行中加节点无需重启 loop 即可被调度），并支持父 steer 队列转发给下一个 agent 节点。 |
| 成本归集与父预算 Gate | `store.rs` `sum_child_spent` + `workflow.rs` | 新增 `tasks(parent_task_id, status)` 部分索引与单行 `SUM(spent_usd)` 查询汇总父 `spent_usd`。当 `child_spent >= budget_usd` 且无 open 父 `budget` Gate 时创建 `budget` Gate（`context.workflowBudget=true`，按预算值幂等去重），暂停新 pending 节点调度；loop 内消费 resolved `budget` Gate（`meta` 键 `wf_budget_done:<gateId>` 持久化去重）：`continue_more` 按当前预算翻倍追加 `budgetUsd`，`abort` 置取消旗标。 |
| RPC 与 Schema | `server.rs` + `types.rs` + `bin/workstation.rs` | 新增 `workflow.getGraph`（`local:read`，返回 `{taskId, mode, supported, graphVersion, maxParallel, spec, layers, nodes}`，`nodes` 为拓扑与运行态合并后的完整视图，未启动任务也能看到全部 `pending` 节点）；新增 `workflow.mutate`（`task:submit`，参数 `{taskId, expectedGraphVersion?, idempotencyKey?, actor?, reason?, ops}`）；`workflow.nodes` 保留原 `{nodes, spec}` 结构并附带 `graphVersion`。`export_json_schemas` 新增 `workflowGraphOp`（`contracts/workstation-server-schemas.json` 同步更新）。`workstation` CLI 新增 `workflow show/add/remove/retry/parallel`。 |
| 启动崩溃恢复 | `server.rs` `start_server` + `store.recover_after_restart` | 在任何 DB 恢复前先做 socket 存活连接预检（若已有活着的 Server 监听直接退出，绝不误暂停它的任务、抢它的租约）。`recover_after_restart` 单事务回收 `leased/releasing` 池槽位与 `writer_leases` 与设备租约、取消孤儿驱动对话框 Gate（`permission`/`input_request`/`select_request`）、把 `running` 工作流节点重置为 `pending`（保留 `done`/`skipped`/`waiting_gate`）、将中断任务置 `paused` 并为无 open Gate 的任务创建 `interrupted` Gate（`resume_interrupted` 恢复 loop 并可连带恢复暂停子任务 / `abort` 终止）。 |
| 桌面 NSH 动态 DAG | `apps/desktop`（`state/workflow_edit.rs`、`views/context_panel.rs`、`views/modals.rs` 等） | 详见 `nsh-desktop-client-implementation.md` 第 13 节；含版本冲突草稿保留重试、旧 daemon `METHOD_NOT_FOUND` 只读降级、`rpc_spawn` detached Owner 修复与过期响应序号守卫。 |

### 与原提案的差异 / 本轮暂未做的部分（诚实说明）

1. **L1 已完整落地；L2/L3 未自动开启**：本轮交付的是「人在回路（L1）」的完整引擎、事务/RPC 底座和桌面/CLI 入口。Planner Agent 自主提议改图（L3）以及失败后自动插入诊断分支的 `graph_edit` Gate 策略（L2）尚未接入 orchestrator 提示词工具与 Policy 自动审批——底层 `workflow.mutate` 已预留 `actor` 字段，L2/L3 可直接复用同一入口叠加策略，无需重写引擎。
2. **桌面交互形态是「列表卡片 + 弹窗编辑」而非拖拽画布**：`insertAfter` + `before` 自动拼接接线、循环/非法依赖拒绝已在后端规划器完整实现并有单测；桌面弹窗当前通过依赖 chips +「接在末端之后 / 并行起点」表达依赖（新增节点通过 `insertAfter`/deps 挂接，`before`  splice 暂通过 RPC/CLI 暴露），尚未做自由拖拽节点画布的连线编辑器。
3. **`locked` 与 `force`**：后端规划器支持 `node.locked`（`removeNode` 需 `force:true`）与 `updateNode.patch.locked`；桌面 UI 对 `locked` 节点在移除预览中给出黄色提示并在确认时传 `force:true`。
4. **预算硬检查范围**：本轮完整实现了**工作流父级汇总成本预算 Gate**；单自治任务（非工作流）的 `budget_usd` 美元硬检查、infra 重试与验收 `attempt` 计数彻底拆分、omp `write_overlay_yaml` 按 A1/A2/A3 差异化配置仍未做，详见审计报告第 8 节未修清单。
