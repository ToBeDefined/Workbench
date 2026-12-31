# Super-agent 自主闭环与可信交付设计

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **定位**：在 M0（事件溯源 Kernel、Outbox、`OmpRpcDriver`、Worktree/Checkpoint、Policy、HostToolBridge）之上，把 Workstation 从“单轮 prompt → agent settle 即 `done`”升级为“**Core 独立验收 + 失败分诊 + 假设账本 + 语义停滞干预 + 检查点回滚 + 结构化交账 + 插话仲裁**”的可信自主闭环。
>
> **阅读约定**：本文明确区分两部分：
> - **§1–§10「本次落地范围（已实现，并经全量门禁验证）」**：完全基于当前已存在的包、预声明导出子路径、HostToolBridge 和 `@workstation/contracts/evidence`、`acceptance`、`plan` 现有模型实现，**不新建 M1–M5 尚未到期的包，不改 `package.json` exports，不改已应用迁移 `001`/`005`/`006`，不新增逻辑表**（新增聚合状态全部走 Kernel 事件溯源）。实测全量 Vitest **37 文件 / 243 测试**、9 步本地/CI 门禁与 **6 个零 token E2E 场景**全部通过。
> - **§11–§14「后续里程碑接口与流程定稿（M1–M5 插件式接入）」**：给出已冻结的 Port 接口、流程与安全红线，后续 M1–M5 任务只替换 Port 实现，不重写本闭环。

---

## 1. 现状问题与设计原则

### 1.1 本次设计针对的实证问题

1. **Settle 即 Done**：M0 `RunService.finalizeRunOnSettle` 在 `session_settled` 时硬编码 `outcome: 'completed'` 触发 `run.reconcileResult`，Core 未运行任何独立测试；`TaskSpecSchema.acceptanceContract`（`@workstation/contracts/acceptance`）与 `TaskStatusSchema` 中的 `'verifying'` 枚举均已存在但未被消费。
2. **自报不可信**：LLM 经常口头报告“测试已全部通过”，或写入永远通过的假测试（`it.skip` / 改断言 / 改受保护测试文件）。Core 此前没有自己的 `JobRunner` 验收结果与文件哈希基线。
3. **计划无命令、假设无账本**：`KernelState.workUnits` 与 `work_unit_*` 事件投影早已存在，但 `decide` 没有计划命令；跨轮失败原因只散落在日志里，后续重试容易重走已证伪方案。
4. **插话无仲裁**：运行中会话收到 `prompt.submit` 直接 `send`（未传 `streamingBehavior`、未判 `steer`），可能撞 `session_busy` 或在 settle 时提前把正在跟进新指令的 run 判为完成。
5. **保护边界单薄**：`PolicyRequest` 无 `protectedPaths` 字段；gate 审批未绑定被批准动作的 `actionDigest`（存在泛化场景“批 A 执行 B”的理论缝隙）；`createPolicyEngine` 未注入现成的 TS `CommandAnalyzer`。

### 1.2 五条不可妥协的设计原则

- **独立 Oracle 原则**：任务只有 Core 自己执行验收并拿到绿证据（或显式无 oracle 的豁免分支）才能进 `done`；agent 自报（`workstation_outcome_report`）只是线索，必须经 `git diff` 与 Core 验收交叉核对。
- **确定性规则优先于模型判断**：防作弊哈希校验、保护路径拦截、基础设施错误识别、DAG 无环、CAS 版本锁、停滞信号检测全部用纯函数/确定性逻辑实现，不能靠 Prompt 恳求模型遵守。
- **事件溯源优先**：所有跨重启需要的状态（假设、决策、计划版本、验收证据摘要、交账记录）写入 Kernel 事件账本并由 `project` 折叠，重启 `start()` 重放即恢复，**不新增表**。
- **失败先分诊、再动作**：`infra_env` 不修代码、`anti_cheat` 不自动重试（回滚受保护文件并暂停等人），`product_code` 才进入有界自修复循环。
- **单写者生命周期属主**：每个 Run 同时最多有一个 `AutonomySupervisor` 监督循环持有它的完成决策权（`supervisingRuns` 集合守卫）；监督循环通过显式的 `waitForNextSettle` 等待下一轮 agent 回合 settle，杜绝重复 settle 事件并发触发多个完成/修复分支。

---

## 2. 总体目标流程（本次落地的闭环）

```text
prompt.submit 投递 -> Worker 执行（omp RPC 子进程 + 隔离 worktree）
  │
  ▼
session_settled 到达 RunService.handleRuntimeEvent
  ├─ 若处于 suppressNextSettle（显式 turn interrupt 的收尾 settle）→ 清标记、flush 插话队列、不验收
  ├─ 若 run 已被 supervisor 接管（supervisingRuns.has(runId)）→ resolve settleWaiters，由监督循环继续
  ├─ 若该 run 有排队用户插话 queuedPrompts → 同步合并 flush 为下一条 prompt，继续 run，不提前验收
  └─ 否则 → 启动 AutonomySupervisor.supervise(runId, binding)（加入 supervisingRuns 防重入）
       │
       ▼
  ┌──────────────────── 监督循环（最多 maxRepairRounds 次修复） ────────────────────┐
  │ 1. 收取 agent 自报 outcomeReport（如有）→ 与 git diff/status 真实改动文件交叉核对     │
  │    outcome.status 为 blocked / needs_decision → 记录并转 waiting_human，不盲判绿     │
  │ 2. 计算验收前 worktree treeHash（computeTreeHash，隔离临时 index，不碰主仓 .git）    │
  │ 3. 验收前防作弊双检（在执行任何验收命令之前）：                                   │
  │    a. protectedPaths 基线 sha256 被改/增/删 → 精确恢复基线字节、删新增文件           │
  │    b. diff 扫描 detectTestTampering(git diff baseSha)（.only/.skip/删测/改脚本）     │
  │    命中任一 → verification_completed(anti_cheat_rejected) + run paused(task paused_human)│
  │    → 退出循环等人【绝不自动重试篡改】；未命中才进入步骤 4 执行验收命令               │
  │ 4. 解析验收计划（AcceptanceContract command/test/build/job criteria，或默认 profile    │
  │    test 命令，或显式 verifyCommands；无 oracle 且未要求严格验收 → skipped_no_oracle） │
  │ 5. 发 verification_started → 并发闸门（默认最多 2 个并行验证任务）外用 JobRunner      │
  │    在 worktree 内执行（写 jobs 表 Core 自己的行与 exit_code，日志 spool 落 stateDir） │
  │    验收后重算 currentTreeHash → 生成每 criterion 的 VerificationEvidence（绑定该 treeHash）│
  │    调 @workstation/contracts/evidence 的 evaluateAcceptanceGate 公式得 verdict               │
  │ 6. 非命令类 required criterion（manual/review 等）→ 内部人工 gate（绑定 actionDigest）│
  │    gate.resolve 通过且校验 actionDigest 一致才补 human_user provenance 的绿证据      │
  │ 7. verdict === 'pass' → 若此时收到用户排队的 follow-up → flush 继续等下轮 settle；    │
  │    否则 createCheckpoint + 写 verification_completed(status='passed') +              │
  │    run.reconcileResult('completed') → run succeeded / task done（真实绿！）          │
  │ 8. verdict !== 'pass' → 汇总输出经 native-bridge digestText 得 signatureHash/summary │
  │    → policy triageFailure 分诊：                                                    │
  │    • infra_env → 不修改代码、不发修复 prompt；免改码重试验证最多 1 次，仍败则记        │
  │      verification_completed(infrastructure_error) + effect_failed(lastError) +      │
  │      run 转 paused（task paused_human）退出                                          │
  │    • flaky_suspected → triageFailure 支持显式 hint 分类（本次 Supervisor 默认路径   │
  │      使用 infra_env / product_code 两主分支；flaky 复跑策略由后续分诊 Port 启用）       │
  │    • product_code → Kernel hypothesis.record(status='rejected') 记已失败方案          │
  │      + 本 attempt 建 checkpoint 作为可回滚快照                                       │
  │      → 更新轮次历史 → detectStagnation（空转/同签名/乒乓环/连续退化）：              │
  │        若建议 rollback_best 且存在最佳 checkpoint → 仅在该任务隔离 worktree 内        │
  │        reset+clean 到最佳 commit、校验 treeHash 复原、写 checkpoint_restored         │
  │      → repairRound+1 > maxRepairRounds（默认 2，0 可关）或预算耗尽                   │
  │        → 写 verification_completed(failed) + run.reconcileResult('failed')           │
  │        → task failed（诚实终态失败，绝非假 done）                                    │
  │      → 否则组装 ≤4KB 修复证据包（根因摘要 + 失败测试/断言 + 受保护路径警告 +          │
  │        近期已排除 hypotheses 列表 + 停滞换策略提示）经 Kernel prompt.submit           │
  │        投递到【同一 session】→ await waitForNextSettle(runId) 继续下一轮监督          │
  └────────────────────────────────────────────────────────────────────────────────────┘
```

---

## 3. 契约层扩展（`@workstation/contracts`）

全部为**向后兼容的增量**（已有枚举追加新值、已有 strict schema 增加带默认或 optional 字段），现有调用方代码零改动。

### 3.1 `DomainEventTypeSchema`（`src/events.ts`）

`DOMAIN_EVENT_TYPES` 追加 8 个持久化领域事件（`seq` 正常分配、写入 `events` 表、走 `events.subscribe`）：

| 新事件 `type` | 关键 `payload` 字段 | 投影作用 |
| --- | --- | --- |
| `hypothesis_recorded` | `{ hypothesis: HypothesisRecord }` | `state.hypotheses` 写入（按 `id`） |
| `hypothesis_updated` | `{ hypothesisId, status, note?, evidenceEventIds? }` | 合并更新 `state.hypotheses` 条目 |
| `decision_recorded` | `{ decision: DecisionRecord }` | `state.decisions` 写入 |
| `plan_activated` | `{ plan: TaskPlanRecord }` | `state.plans[taskId]` 写入，并同步 `state.workUnits` |
| `plan_patched` | `{ plan: TaskPlanRecord }` | 同上（全量快照替换该 task 的 units 集合） |
| `verification_started` | `{ taskId, runId, treeHash, criterionCount, round }` | 默认 `metaOnly`（幂等标记 `processedEventIds`），供 UI 实时显示“验证中” |
| `verification_completed` | `{ taskId, runId, treeHash, round, status, gateVerdict?, triageCategory?, triageReasonCode?, failureSignature?, criteriaPassed?, criteriaTotal?, criteriaResults?, unmet?, antiCheatFindings?, protectedViolations?, outcomeCrossCheck? }`（`status` ∈ `passed`/`failed`/`infrastructure_error`/`skipped_no_oracle`/`anti_cheat_rejected`/`agent_blocked`/`agent_needs_decision`） | 默认 `metaOnly`；状态转换由后续显式 Kernel 命令/状态事件执行 |
| `outcome_reported` | `{ taskId, runId, report, mismatches? }` | 默认 `metaOnly`，通过 `events` 表与实时订阅可审计 |

注意：`LiveStreamFrame`（`live.subscribe`）与本账本事件仍是两条完全独立的通道；`message_delta`/`tool_progress` 永不进 `events` 表。

### 3.2 `PolicyRequestSchema`（`src/policy.ts`）

在 `.strict()` 对象上新增两个可选字段：
- `protectedPaths?: string[]`：禁止写入的仓库相对路径/绝对路径/目录前缀列表。
- `role?: 'writer' | 'scout' | 'planner' | 'critic' | 'verifier' | 'test_author'`：调用方角色标签（M1 ToolRegistry `RoleScope` 与 Policy 同源共用）。

### 3.3 `control/core.ts` 请求扩展

- `promptSubmitSpec.request` 新增 `mode: z.enum(['auto', 'steer', 'interrupt']).default('auto')`（旧请求不带 `mode` 解析后自动为 `'auto'`）。`promptSubmitSpec.response` 原本就是 `.passthrough()`，允许返回 `status: 'accepted' | 'queued' | 'steered'` 与 `queuedCount?`。
- `gateResolveSpec.request` 新增 `actionDigest: z.string().min(8).max(128).optional()`（当 gate 存储了 `actionDigest` 且调用方传了 `actionDigest` 时二者必须一致，不一致拒绝且 gate 保持 `open`）。

---

## 4. Kernel 纯域扩展（`@workstation/kernel`，零 `node:*`）

### 4.1 新状态类型（`src/state.ts`）

```ts
export interface HypothesisRecord {
  id: string;
  taskId: string;
  statement: string;
  status: 'proposed' | 'testing' | 'supported' | 'rejected';
  note?: string;
  evidenceEventIds: string[];
  treeHash?: string;
  createdAt: number;
  updatedAt: number;
}

export interface DecisionRecord {
  id: string;
  taskId: string;
  title: string;
  choice: string;
  rationale: string;
  alternatives: string[];
  createdAt: number;
}

export interface TaskPlanRecord {
  taskId: string;
  planVersion: number;      // >= 1，每次 plan.patch 成功 +1
  status: 'active' | 'completed' | 'superseded';
  units: WorkUnit[];        // 复用 @workstation/contracts/plan 的 WorkUnitSchema 形状
  autoSerialized: Array<[string, string]>; // 被自动串行化的 [前置id, 后置id] 对
  createdAt: number;
  updatedAt: number;
}
```

`KernelState` 新增三个 `ReadonlyMap`：`hypotheses`、`decisions`、`plans`；同步更新 `createInitialKernelState`、`toSerializableState`（`version: 1` 保持不变、纯 JSON 数组/对象可安全序列化）和 `deserializeKernelState`（对老 JSON 缺失字段默认空 Map，向后兼容）。`project` 的 `metaOnly` 通过 `...state` 自动携带新 Map 引用。

### 4.2 新命令（`COMMAND_TYPES` 扩到 15 个）与错误语义

| 命令 `type` | `payload`（Zod 校验） | 纯决策规则与失败 DomainError | 事件 |
| --- | --- | --- | --- |
| `hypothesis.record` | `{ taskId, hypothesisId?, statement(min1), status?(默认 proposed), evidenceEventIds?, treeHash? }` | task 不存在 → `NOT_FOUND`；statement 空 → `INVALID_PARAMS` | `hypothesis_recorded` |
| `hypothesis.resolve` | `{ hypothesisId, status: 'proposed'\|'testing'\|'supported'\|'rejected', note?, evidenceEventIds? }` | hypothesis 不存在 → `NOT_FOUND` | `hypothesis_updated` |
| `decision.record` | `{ taskId, title(min1), choice(min1), rationale(min1), alternatives? }` | task 不存在 → `NOT_FOUND` | `decision_recorded` |
| `plan.propose` | `{ taskId, units: Array<{id} & WorkUnitSpecFields>, hotspotFiles? }` | task 不存在 → `NOT_FOUND`；已有 active 计划 → `VERSION_CONFLICT` (`plan_already_active`)；空 units/重复 id/悬空 dependsOn → `INVALID_INPUT`；DAG 环 → `INVALID_INPUT` (`plan_dependency_cycle`)；先执行写路径自动串行化再验环 | `plan_activated`（`planVersion = prev+1`，首次 1） |
| `plan.patch` | `{ taskId, expectedPlanVersion(int>=1), ops: PlanPatchOp[] }` | 计划不存在 → `NOT_FOUND`；`expectedPlanVersion !== plan.planVersion` → `VERSION_CONFLICT` (`plan_version_conflict`)；patch 后 DAG 环/非法状态迁移（用 `canTransitionWorkUnitStatus`）→ 拒绝且 `ok:false` **不改输入 state 引用** | `plan_patched`（`planVersion + 1`） |

`PlanPatchOp` 支持四种：`{type:'add_unit', unit}`、`{type:'remove_unit', unitId}`（运行中或已完成终态单元不可删；删除后从其余单元 `dependsOn` 中剪除该 id）、`{type:'set_deps', unitId, dependsOn}`、`{type:'set_status', unitId, status, outcome?}`（校验 `canTransitionWorkUnitStatus`）。

所有新命令统一走 `decide` 内部的 `finish(events, [])` → 自动执行 `project` 折叠 + `checkInvariants`；`ok:false` 分支返回原输入 state 不触碰。

### 4.3 写路径冲突自动串行化（`src/autonomy-plans.ts`）

- 输入取每个 `WorkUnit.spec.filesHint` 作为预期写路径提示（`WorkUnitSpecSchema` 已有 `filesHint` 字段），`hotspotFiles` 由任务级参数传入（默认 `['**/*.pbxproj', 'Package.resolved', 'Podfile.lock', 'package.json', 'pnpm-lock.yaml']` —— 纯字符串 glob 匹配器实现，不用 `node:path`）。
- 判定两单元写集合是否相交：路径前缀规范化（去 `./`、压缩重复 `/`、去末尾 `/`），按目录边界前缀比较（`a === b` 或 `a.startsWith(b + '/')` 或反向）；`*.pbxproj` 等 `*` 通配同时匹配完整路径与 basename。**只有双方均声明非空 `filesHint` 且（路径前缀相交或共同命中同一 hotspot 文件）时才自动串行；未声明 `filesHint` 的单元之间不盲目串行。**
- 确定性规则：按单元 `id` 字典序遍历有序对 `(u1, u2)`，若写集合相交（含共同命中同一 hotspot 文件）且当前图中 `u2` 不传递依赖 `u1` 且 `u1` 不传递依赖 `u2`，则给 `u2.dependsOn` 追加 `u1.id`（保持数组有序去重）并记录 `autoSerialized` 对。只加“不影响已有可达性”的边，因此**数学上保证不引入新环**；最后仍跑 `findDependencyCycle`（复用 `@workstation/contracts/plan`）兜底。

### 4.4 不变量（`src/invariants.ts`）

新增检查：对 `state.plans` 中每个 `TaskPlanRecord`：`planVersion >= 1`、单元 id 唯一、所有 `dependsOn` 都在 `unitIds` 内、`findDependencyCycle(units)` 为 null。只约束新 Map，不影响 M0 旧命令生成的状态。

### 4.5 语义停滞检测（`src/stagnation.ts`，经 `./budget` 预声明子路径 re-export）

输入轮次历史 `RoundHistoryItem[]`（每轮含 `round, treeHash?, failureSignature?, passedCount, failedCount, diffLines?`）：

| 信号 `signal` | 纯函数判定规则 | 对应建议 `recommendedAction` |
| --- | --- | --- |
| `no_diff_progress` | 最近连续 `>= 3` 轮（含当前）`treeHash` 非空且完全相同 | `change_strategy` |
| `repeated_failure_signature` | 最近连续 `>= 3` 轮非空 `failureSignature` 完全相同且均非 pass | `change_strategy`（多次同错后升为 `advisory_consult`） |
| `ping_pong_cycle` | 最近 4 个 `treeHash` 满足 `T1, T2, T1, T2`（`T1 !== T2`）或长度 6 呈 `T1,T2,T3` 周期重复 | `rollback_best`（回滚最佳快照并换方向） |
| `worsening_regressions` | 最近 3 轮 `failedCount` 严格递增且大于更早基线 | `rollback_best` |

输出 `{ stagnated: boolean, signals: string[], recommendedAction, bestRoundIndex }`；`bestRoundIndex` 用纯评分函数 `scoreRound(r)`（通过测试数 `+100`/个、失败数 `-100`/个、失败签名相同轻微惩罚）选历史最佳轮次，供回滚目标选择。无任何信号且轮数少于阈值时 `stagnated: false, recommendedAction: 'none'`。用 `fast-check` 属性测试验证任意输入下纯函数不抛错、相同输入输出恒等、`bestRoundIndex` 合法。

---

## 5. Policy 纯策略扩展（`@workstation/policy`，保持 `allowedDependencies: ['@workstation/contracts']`）

### 5.1 保护路径规则 R0（`path-guard.ts` + `rules.ts`）

- `path-guard.ts` 新增 `matchProtectedWriteTarget(target, baseCwd, protectedPaths)`（复用文件内已有的路径解析与包含关系判断；保护项支持仓库相对路径、绝对路径、目录前缀、`foo/*` 单段通配与 `foo/**` 前缀通配；返回首个命中规则字符串用于 reason）。
- `rules.ts` `createDefaultPolicyRules()` 数组**最前面插入 R0**（先于一切 auto-allow 规则）：
  - `req.protectedPaths` 非空时：写类工具（`write/edit/apply_patch/...`）检查 `req.paths` 及 `req.input.path/filePath`；shell 类工具额外扫描命令中的输出重定向目标（`>`、`>>`）是否命中保护路径；命中返回 `deny`、`reasonCode: 'protected_path_write_forbidden'`、`ruleId: 'protected-path-guard'`。
  - 普通 `grep cat` 只读提及保护路径**绝不误伤**（不查普通 shell 命令文本里出现的文件名）。

### 5.2 失败分诊与测试防作弊扫描（新增纯文件 `src/triage.ts`，由 `./engine` re-export）

- `triageFailure(input: { exitCode?: number|null; signal?: string|null; timedOut?: boolean; stdout?: string; stderr?: string; signatureHash?: string; categoryHint?: 'infra_env'|'product_code'|'flaky_suspected' }): FailureTriageVerdict`（纯字符串正则与规则，无 I/O、不 import `native-bridge`）：
  - 显式 `categoryHint` 直接返回对应分类（供上层分诊测试/策略显式指定 `flaky_suspected` 等）；默认文本判定覆盖：
  - **强 infra 信号**：`ENOSPC`/`No space left on device`、`EADDRINUSE`、`database is locked`、CoreSimulator 不可达/连接丢失、模拟器离线/启动失败、`xcodebuild` 构建服务锁超时/断开、Android `adb device offline` 等 → `category: 'infra_env'`，`confidence: 'high'`，`codeModificationAllowed: false`；进程被信号杀死（`signal` 非空且无断言输出）→ `infra_env`（`medium`）。
  - 含断言/失败测试标记（`AssertionError`/`actual:`/`expected:`/`XCTAssert`/`not ok`/`FAIL`）且无 infra 信号 → `product_code`（`high`），`codeModificationAllowed: true`；其余非零退出兜底为 `product_code`（`confidence: 'low'`，不盲目否认代码问题但也不把明显环境故障推给模型）。
  - 输出 `{ category, confidence, reasonCode, summary, codeModificationAllowed }`。
- `detectTestTampering(diffText)`（纯 diff 文本扫描）：
  - 新增行（`+` 开头且非 `+++` 文件头）出现 `\b(it|test|describe)\.(skip|only|todo)\s*\(`、`\b(xit|xtest|xdescribe|fit)\s*\(`、`@Ignore`/`@Disabled`（Android/JUnit 注释新增启用跳过）、`XCTSkip`、`assumeTrue(false)` → 记录 tamper finding。
  - `diff --git a/<path> b/<path>` 段含 `deleted file mode` 且路径匹配测试文件命名（`*.test.*`、`*.spec.*`、`Tests/`、`androidTest/`、`test/` 目录下源文件）→ `deleted_test_file` finding。
  - `package.json` diff 段中删除/修改 `"test"\s*:` script 行 → `test_script_modified` finding（防把 test script 改成 `exit 0`）。
  - 返回 `{ tampered: boolean, findings: string[] }`（findings 去重排序确定）。

### 5.3 组合根注入现成 TS CommandAnalyzer

`@workstation/native-bridge/command-analyzer-ts` 的 `createTsCommandAnalyzer()` 返回对象 `.analyze(cmd)` 的返回字段与 `@workstation/policy` `shell-guard.ts` 的 `CommandAnalysisShape`（`parseOk`、`invocations{program,argv,subcommand?}`、`redirectTargets`、`networkUrls`、`flags`、`riskSignals`、`reason?`）结构兼容。在 `apps/workstationd/src/composition.ts` 直接 `createPolicyEngine({ commandAnalyzer: createTsCommandAnalyzer() })`（tsc 验证兼容性，无需跨层反向依赖——由 composition root 适配注入）。这样 bash 风险分级立刻用上现成结构化解析而非纯 fallback 正则，且零 Rust 依赖。

---

## 6. 结构化交账与 Kernel 内省 Host Tools（复用 `HostToolBridge` 原生通道）

### 6.1 机制（`runtime-omp` 已内建支持，无需改 driver）

- `OmpSessionHandle.initialize()` 启动时自动调用 `bridge.listDefinitions()` 发送 `set_host_tools`，并自动发送 `bridge.listUriSchemes()`。
- omp 发 `host_tool_call`（字段 `id, toolCallId, toolName, arguments`）时，`HostCallRouter` 调 `bridge.call(input, ctx)`（`ctx.bindingId` 标识来源会话）并把结果回成 `host_tool_result`。
- `HostToolDefinition.loadMode?: 'essential' | 'discoverable'` 已支持渐进披露分级——本次两个工具都标 `loadMode: 'essential'`（共 2 个，远小于 ≤8 常驻预算）。

### 6.2 本次实现的两个 Host Tool（在 `RunService` 内建默认 bridge，若外部显式传入自定义 bridge 则尊重外部 bridge）

1. **`workstation_outcome_report`**
   - `parameters` JSON Schema：`required: ['status', 'summary']`；`status` enum `['implemented', 'blocked', 'needs_decision']`；`summary` string(max 4000)；`claimedChangedFiles` string[]；`assumptionsMade` string[]；`remainingRisks` string[]；`testsAgentClaimsToHaveRun` array of `{ command: string, claimedExitCode: number }`。
   - 调用处理：校验参数（Zod schema 本地定义于 `workstationd`）→ 通过 `ctx.bindingId` 查 `LocalSessionHost.get(bindingId)` 获取 `taskId`/`runId`（绑定未知则返回 `isError: true`，绝不猜）→ 存入 `RunService.outcomeReports`（按 runId 存最近一次，监督循环 settle 时消费）→ `persistStandaloneDomainEvent('outcome_reported', { taskId, runId, report })` → 返回 `{ content: [{type:'text', text:'Outcome report recorded by Workstation Core.'}], isError: false }`。
   - 注意 Core 完成验收时**不依赖**模型一定调了它（未调用时 `outcomeReport` 为空，照样正常独立验收），它用于交叉核对和给后续 Critic 提供“模型声称改了什么/有什么未验证假设”。
2. **`workstation_hypothesis_record`**
   - `parameters`：`required: ['statement']`；`statement` string(1..1000)、`status` enum `['proposed','testing','supported','rejected']`（默认 `'proposed'`）。
   - 调用处理：查 `taskId` → `submitKernelCommand({ type: 'hypothesis.record', payload: { taskId, statement, status } })` → 走 Kernel 纯命令、`commitCommand` 落账、`hypothesis_recorded` 事件广播 → 返回成功文本（含生成的 `hypothesisId` 供后续 resolve 引用）。失败（如参数不合法）捕获后返回 `isError: true` 的工具结果，绝不把异常抛穿 `HostCallRouter`。

---

## 7. Core 独立验收执行器与防作弊基线（`apps/workstationd/src/autonomy/`）

### 7.1 `protected-guard.ts`（受保护文件快照与字节级还原）

- `buildProtectedManifest(worktreePath, protectedRelPaths)`：
  - 安全校验每个相对路径解析后必须位于 `worktreePath` 内（拒绝 `..` 逃逸和绝对路径外指），跳过符号链接逃逸（`realpath` 校验在根内，防用 symlink 指向外部后篡改）。
  - 对文件条目记录 `{ relPath, sha256, contentBase64 }`（单文件 > 2 MiB 拒绝并记错误；目录条目递归遍历非 `.git`/`node_modules` 文件，记录每个文件 sha256 与 ≤256 KiB 文件的 base64 内容，目录文件总数上限 1000 防爆内存）。
  - 返回 `{ hashes: Record<rel, sha>, contentsBase64: Record<rel, string>, dirs: string[] }`。
- 持久化到 `<cfg.stateDir>/protected-manifests/<taskId>.json`（临时文件写入后 `renameSync` 原子替换、权限 `0600`），daemon 重启不丢基线。
- `checkProtectedManifest(worktreePath, manifest)` → `{ ok, changed: string[], added: string[], removed: string[] }`：重新遍历计算，文件集合差（added/removed）与哈希差（changed）任一非空即违规。
- `restoreProtectedManifest(worktreePath, manifest)`：把基线 `contentsBase64` 精确写回原相对路径（自动建父目录），并**只删除本次检查中新出现在保护目录/路径下的文件**（`added` 列表内的文件，逐个 unlink，绝不做目录级 `rm -rf`），保证只恢复被保护的测试/配置资产，不动其他正常改动。

### 7.2 `acceptance-runner.ts`（用 `JobRunner` 产出 Core 自己的 `jobs` 记录与 exit code）

- 内部持有 `JobRunner`（`spoolDir = path.join(cfg.stateDir, 'job-spool')`，绝不使用默认 `process.cwd()/.workstation-spool` 污染主仓；`killGraceMs = 1500`、`stdioDrainGraceMs = 500`），并用简单计数信号量限制**全 daemon 同时最多 `maxParallelVerifications`（默认 2）个验证命令并发执行**，避免多任务自修复时 CPU 雪崩拖慢事件循环。
- 跟踪活跃 `JobHandle` 集合，`stop()`/`cancelAll()` 在 daemon 停机时取消正在运行的验证子进程组。
- **命令解析规则（`resolveVerificationPlan`）**：
  1. `spec.metadata?.verifyCommands` 为非空字符串数组 → 每条作为 `['/bin/sh', '-c', cmd]` 执行（用户显式配置的 shell 命令，cwd 强制为任务 worktree）。
  2. `taskSpec.acceptanceContract?.criteria`：筛选 `kind` 属于 `'command' | 'test' | 'build' | 'job'` 的 criterion：
     - `params.argv` 为字符串数组 → 直接用 `argv`（免 shell，最安全优先）；
     - `params.command` 为非空字符串 → `['/bin/sh', '-c', command]`；
     - 两者都没有且 `kind === 'test'` → 用默认测试命令；
     - `timeoutMs` 取 `params.timeoutMs`（默认 120_000，钳制在 `[1000, 600_000]`）；`required` 取 `c.required`；`EvidenceKind` 映射：`test→unit_test`、`build→build`、其余→`command`。
     - 非命令类 required criteria（`manual`/`review`/`ui_flow`/`screenshot`/`assertion` 未给命令）单独收集进 `nonCommandCriteria` 交人工/Reviewer gate，**不假装它们已通过**。
  3. 若前两者都没给可执行命令：`spec.metadata?.verifyOnSettle === false` 或 **`!spec.cwd`（未显式指定项目目录——防呆不自动拿 daemon 自身 cwd 仓的 package.json 跑全量测试）** → 返回 `skip: true`；否则探测 `worktreePath/package.json` 的 `scripts.test`（存在非空字符串）：若匹配 `node --test` 直接执行绝对路径 `[process.execPath, '--test']`（零 npm 包装开销与 PATH 歧义），否则 `['npm', 'test']`（并注入含 Node 目录的 PATH）；探测不到 → `skip: true`（`skipped_no_oracle`，保持非代码仓普通任务的原有完成语义）。
- **执行与记账**：
  - 执行前在 Core 主库 `jobs` 表 `INSERT` 一行（`id`、`kind = 'verification'`、`lane = 'verify'`、`status = 'running'`、`cwd`、`argv_json`、`timeout_ms`、`started_at`、`owner_task_id`、`owner_binding_id`，`pid/pgid` 初始 NULL）。
  - 进程完成后在同一连接 `UPDATE jobs SET status=?, pid=?, pgid=?, ended_at=?, exit_code=?, signal=?, stdout_sha256=?, stderr_sha256=?, error_json=? WHERE id=?`（状态直接用 `JobResult.status`：`'succeeded'|'failed'|'timed_out'|'cancelled'|'spawn_error'`），**验收可信退出码直接来自 `JobRunner` 进程结果而非模型汇报**。
  - 失败证据：`JobResult` 自带 `tail`（stdout/stderr 环形尾部）与 `stdoutSha256`/`stderrSha256`、`spoolPaths`（spool 文件保留在 stateDir 供排查，路径写入事件 summary 引用；完整失败摘要字符串截断到 ≤2000 字符进 `VerificationEvidence.summary`）。

### 7.3 `AutonomySupervisor` 判决细则（`src/autonomy/supervisor.ts`）

- **显式合同 vs 默认探测**：若 `taskSpec.acceptanceContract` 存在则直接用原合同交给 `evaluateAcceptanceGate`；若只是默认探测到 `npm test`（无显式合同），构造一个合成最小合同 `{ schemaVersion: 1, version: 1, criteria: [{ id: 'default-test', kind: 'test', text: 'Repository default test command', required: true }], protectedPaths: [] }` 走**同一个** `evaluateAcceptanceGate` 公式——保证行为只有一套公式。`protectedPaths` 的 diff 防作弊扫描结果与文件哈希违规独立于公式先检查（作弊违规优先级最高）。
- **验收前防作弊双道防线（均在执行任何 `JobRunner` 命令之前，因此篡改过的 `package.json` test script 根本不会被执行）**：
  1. `protectedPaths` 基线哈希校验（若首轮 prompt 前已快照 manifest）：发现 changed/added/removed → `restoreProtectedManifest` 字节级恢复基线文件并只删除新增违规文件；
  2. `detectTestTampering(git diff baseSha)` 扫描（`maxOutputBytes` 4 MiB 上限）：覆盖 `package.json` test script 篡改、`.only/.skip`、删测试文件等，即使目标不在 `protectedPaths` 内也拦截。
  - 任一命中 → 写 `verification_completed`（`status: 'anti_cheat_rejected'`，带 `antiCheatFindings`/`protectedViolations`）+ `effect_failed`（记 run `lastError`）+ `run_status_changed`（`paused` → task `paused_human`），退出监督循环，**绝不自动重试篡改**（用户检查后显式 `run.resume` + `prompt.submit`）。
- **状态机与人工 gate 细节**：验收执行前写 `task_status_changed` 把 task 置 `'verifying'`（`task.get` 实时可见）；进入下一轮 repair prompt 前写 `run_status_changed`（`running`）同步 run/task 为 `running`。人工 required criteria 的 gate 超时（`choice === null`）产生 `inconclusive` 证据并直接把 run 暂停为 `paused`（task `paused_human`，reason `manual_verification_gate_timeout`），不在人超时后继续给模型乱发指令。非保护路径触发的 diff tamper 不覆盖业务源码文件（只暂停交人审），保护路径违规则精确还原保护文件本身。
- **`jobs` 表计数与 `runningJobCount` 指标**：现在 Core 自己写 `jobs` 行了，把 `RunService.runningJobCount` 的查询范围对齐为 `jobs WHERE status = 'running'`（已有索引 `jobs_status_lane`），自监控指标立即变得真实可用。
- **监督循环与 `run.resume` 兼容**：`supervisingRuns` 在循环正常结束（`done`/`failed`/`paused_human`/`waiting_human`/`budget_exhausted`）后从集合删除；`RunService.stop()` 时 `supervisor.stopAll()` 中止所有 `waitForNextSettle` 等待并触发 `acceptanceRunner.cancelAll()`，保证停机干净退出。

---

## 8. 插话仲裁（steer / queue / interrupt）与 settle 抑制

### 8.1 状态跟踪（`RunService`）

- `busyBindingIds: Set<string>`：`turn_started` 加入；`session_settled`、`runtime_exited`、会话意外关闭时移除。
- `queuedPrompts: Map<runId, Array<{ text, localPromptId, taskId, queuedAt }>>`：运行中排队的用户后续指令。
- `suppressNextSettle: Set<bindingId>`：显式 `mode: 'interrupt'` 打断当前 turn 时加入，对应 `session_settled` 到达时消费掉并跳过本次验收/完成判定（防止把被打断的半成品回合误判为完成）。
- `settleWaiters: Map<runId, Set<{resolve, reject, timer}>>`：供 `AutonomySupervisor` 等待下一轮 settle（`session_settled` 先唤醒 waiters，再决定是否需要自动进入新监督循环；意外 session close / daemon stop 时 reject 所有该 run 的 waiters 防悬挂）。

### 8.2 `prompt.submit` 行为表（`mode` 默认 `'auto'`）

| 条件 | 行为 | 返回 `status` |
| --- | --- | --- |
| `mode === 'interrupt'` | 对目标 run 的活 binding 加 `suppressNextSettle` 并 `await localSessionHost.interruptRun(runId)`（`handle.interrupt` 本身等到 settle/退出才返回），随后按新 prompt 正常走 Kernel `prompt.submit` → Outbox 投递 | `'accepted'` |
| 会话未在 turn 中（`!isRunTurnInFlight`） | 原有 Kernel `prompt.submit` + Outbox `prompt.deliver` 流程不变 | `'accepted'` |
| 会话 turn 进行中 + `mode === 'steer'` | `await handle.steer({ text, localPromptId })`：若返回 `{ kind: 'injected' }` → 写 `prompt_sent` 账本事件（带 `steered: true`）直接返回；若 `{ kind: 'prompt_required' }` → 落回下方排队分支（绝不吞字） | `'steered'` 或 `'queued'` |
| 会话 turn 进行中 + `mode === 'auto'` | 入 `queuedPrompts` 队列（纯同步无锁竞争）+ `persistStandaloneDomainEvent('prompt_queued', ...)` 落账（`logicalTurnKey` 用唯一队列键避免撞 `project` 更新条件） | `'queued'` |

`flushQueuedPrompts(runId)` 为**同步函数**：取出该 run 全部排队文本（按到达顺序），用明确的 `\n\n--- Follow-up instruction ---\n\n` 分隔合并为一条文本，同步走 Kernel `prompt.submit` 生成唯一 `logicalTurnKey` 与 `prompt.deliver` outbox 项并唤醒 outbox。`session_settled` 处理器在见到 `queuedPrompts` 非空时**先 flush 再 return**，run 保持 `running`，直到这批后续指令跑完 settle 且无新排队后才进入监督验收。

---

## 9. Gate `actionDigest`（防 TOCTOU“批 A 执行 B”）

- `GateRecord` 增加可选字段 `actionDigest?: string`；`project` 的 `gate_opened` 分支从 `payload.actionDigest` 写入（可选字段向后兼容，已有 `GateRecord` 字面量不受影响）。
- `RunService.openGateAndWait` / 内部通用 `openInternalGate({ taskId, runId, title, choices, actionDigest? })`：在 `gate_opened` 事件 payload 和 `kernelState.gates` 中记录 `actionDigest`，同时写 SQL `gates`（`actionDigest` 放 `gate_opened` 事件 payload 和 `summary` 前缀 JSON 不必要——直接从事件与内存查，`GateRecord` 已持久化在账本事件里，重启 `project` 重放自动恢复 `actionDigest`，无需改 `gates` 表结构！）。
- `RunService.resolveGate`：
  - 若 `gate.actionDigest` 存在且 `req.actionDigest` 也提供，二者不等 → 抛 `DomainErrorException('VERSION_CONFLICT', 'gate actionDigest mismatch', { reasonCode: 'gate_action_digest_mismatch' })`，**gate 保持 `open`、waiter 不 resolve**；
  - 审批通过后由 `RunService.assertGateActionApproved(gateId, expectedActionObj)`（校验 gate 状态为 `resolved` 且存储的 `actionDigest === sha256(stableStringify(expectedActionObj))`）在真正执行人工批准的动作（如人工验收 criterion 对应的工作树状态/命令集合）前调用——测试覆盖错误 digest 被拒且 gate 不丢、正确 digest 正常执行。

---

## 10. 本次实现的测试矩阵与验收标准

| 层级 | 测试文件（实测全过） | 覆盖点 |
| --- | --- | --- |
| Kernel 纯域单测（6 项） | `packages/kernel/test/autonomy-kernel.test.ts` | 5 个新命令 happy path；`plan.patch` CAS 版本冲突 `ok:false` 且 state 不变；DAG 环拒绝；写路径/hotspot 自动串行无环且顺序确定；`WorkUnit` 状态机迁移与删单元依赖剪枝；`hypothesis`/`decision` 账本；`KernelState` 序列化向后兼容；`detectStagnation` 四信号与最佳轮次；`fast-check`（80 runs 固定 seed）随机 patch 保证无环、不变量成立、版本号严格 +1 |
| Policy 纯策略单测（3 项） | `packages/policy/test/triage-protected.test.ts` | `protectedPaths` R0 压过 `writeRoots` auto-allow、写/shell 重定向拒而只读放行、`role` 字段合法；`triageFailure` infra 信号 vs 断言失败区分及 `codeModificationAllowed`；`detectTestTampering` 各模式命中与正常测试不误报 |
| Workstationd 集成测试（9 项，workstationd 共 26 项测试全过） | `apps/workstationd/test/autonomy-supervision.test.ts` | ① 真 `HostToolBridge` 双工具 `set_host_tools`/`host_tool_call`/`host_tool_result` 往返 → `outcome_reported`/`hypothesis_recorded` 落账、Core `jobs` 行 exit 0、`outcomeCrossCheck.matches=true`、verified `done`；② 受保护测试篡改 sha256 拦截→字节恢复→`paused_human`、0 次自动重试、0 次 Job 执行；③ 非保护路径 `package.json` test script 篡改 diff 前置拦截（命令 0 执行）；④ 人工 `manual` criterion gate 审批后 `criteriaPassed=2` verified `done`；⑤ `actionDigest` 错值拒/对值过/执行前校验；⑥ `steer` 注入不发第二条 prompt；⑦ `auto` 排队合并后续轮完成后才 `done`；⑧ `interrupt` 抑制被中断回合验收且顺序正确；⑨ 隔离 worktree 回滚 treeHash 精确复原与非隔离主 checkout 回滚拒绝 |
| 自主闭环 E2E（6 场景全过，零 token） | `test-e2e/m0/run-all.mjs`（S1/S3 亦新增 Core 独立验证 `passed` 断言） | **S5 谎报拦截自修复**：首轮 fake 不改代码却通过真 `workstation_outcome_report` 声称全过并 settle → Core 独立跑测试失败（账本序列精确断言 `failed` → `passed`）、`outcomeCrossCheck.claimedButNotChanged` 抓到谎报的 `src/calc.js` → 自动发含 `Workstation Core 自动验收未通过` 的修复 prompt（`prompt_seen` 精确为 2 次）→ 修复后 Core 二次验证通过 → `done`、worktree 测试 exit 0、treeHash 一致。**S6 保护篡改拦截**：fake 改源码+篡改受保护测试 → Core 判 `anti_cheat_rejected`、worktree 测试文件 sha256 字节复原、`paused_human`、无自动重试、主 checkout 未变 |

---

## 11. 后续里程碑冻结接口与流程（M1–M5 插件式接入）

以下 Port 定义在本设计中定稿。本次实现中 `AutonomySupervisor` 已预留 `reviewEvaluator` / `advisoryConsult` 的可选注入点（或明确的扩展位），后续里程碑只提供 Port 适配实现，不重写监督循环。

### 11.1 跨 Harness 只读会诊 Port（M1：`M1-ORC-02` 与 ACP 接入，优先于迁移写者）

```ts
// 概念接口（M1 落 packages/orchestration/src/consult-port.ts，文件归属 M1-ORC-02 扩展）
export interface AdvisoryConsultRequest {
  taskId: string;
  failedRunId: string;
  currentHarnessKind: string;
  worktreePath: string;          // 只读挂载/只读工具集访问
  treeHash: string;
  evidenceDigest: string;        // <= 4 KiB 摘要
  rejectedHypotheses: string[];  // 已排除方案，禁止重复建议
  budgetUsdCap: number;          // 单次会诊硬预算上限
}
export interface AdvisorySecondOpinion {
  rootCauseHypothesis: string;
  suggestedApproach: string;
  implicatedFiles: string[];
  whyPreviousAttemptsFailed: string;
  confidence: 'low' | 'medium' | 'high';
}
export interface AdvisoryConsultPort {
  consultSecondOpinion(req: AdvisoryConsultRequest, signal: AbortSignal): Promise<AdvisorySecondOpinion>;
}
```

- **实现红线**：M1 适配器用 `AcpV1Driver` 起一个**只读角色会话**（Policy `role: 'critic'` + `readRoots: [worktreePath]`、`writeRoots: []`、工具列表不含写工具/shell 执行或 shell 仅限只读白名单命令），**不抢原 worktree 的 writer lease、不修改原 worktree 文件**；会诊结束立即 `close` 会诊会话释放进程。
- **触发条件**：`detectStagnation` 首次建议 `advisory_consult`（如同签名失败达阈值）且任务预算允许时，先调 `AdvisoryConsultPort`，把返回的 `suggestedApproach` 与 `whyPreviousAttemptsFailed` 拼进下一轮 steer/repair prompt 给原 omp 主力 writer。只有会诊后仍失败才走完整 `M1-CTX-04` Handoff 写者切换（避免每次失败都付跨 harness session 迁移成本与双写风险）。

### 11.2 Reviewer 独立评审与 Merge Train（M1 评审、M4 GitLab MR 闭环）

- **Reviewer Port**：评审者与实现者必须**不同模型家族或不同实例上下文**（防自评偏差）；只读输入为 `<baseSha>...<checkpointCommit>` diff 切片（大 diff 走分页/文件过滤），输出强类型 `{ verdict: 'approve' | 'request_changes', findings: Array<{ severity, file, line?, issue, suggestion }> }`。`request_changes` 且 `severity === 'blocker'` 存在时视同验收未过，把 findings 转成 ≤4KB 证据包走 S1 自修复（消耗 `review` 子预算并计入 `maxRepairRounds`）。
- **GitLab 交付与 CI 自修复（M4）**：PASS 后推 Draft MR（默认不 merge），轮询 pipeline 绑定 `headSha`（旧 SHA 的 pipeline 结果一律忽略——防陈旧 CI 信号误判，与 `isEvidenceStale` 同思想）；CI 失败拉失败 job trace 存 CAS、经 `LogDigester` 压缩后走本闭环的 `triageFailure` → `product_code` 自修复推新 commit 等下一轮 CI；基础设施 CI 失败（runner offline）只重试 job 不改代码。

### 11.3 移动与多仓并行资源编排（M1 目录池 × M3 设备池）

1. **固定锁获取顺序（全局唯一顺序，防 AB-BA 死锁）**：`任务 writer lease → 目录池槽位租约（FutuClient 槽位） → 模拟器/AVD 设备租约 → 机器级编译 lane 令牌`；任一环节超时/失败按严格逆序释放已持有的上游租约，绝不持上游租约无限等下游。
2. **一任务一模拟器**：iOS 用 `simctl clone <Workstation-Template-UDID> workstation-task-<short>`（APFS 秒级克隆）避免共享设备 UI 串扰，也不改 bundleId 规避 entitlements/Keychain 问题；Android 用 `M3-DEV-04` 独立端口 AVD 池。复用前按 `M3-DEV-03` L1（卸载 App）/L2（`simctl erase`）/L3（删除克隆）分级清理；租约中断/掉线由 `triageFailure` 判 `infra_env`，**业务源码 diff 必须为 0**。
3. **机器级编译并发配额**：全量 `xcodebuild` 设机器级并发 lane 上限（按物理内存估算，默认 16GB 内存并发 2），独立 DerivedData 目录隔离；排队期间任务状态显示 `queued_resource` 而非 agent 卡死。
4. **热点文件与 Merge Train**：`hotspotFiles`（`*.pbxproj`、`Package.resolved`、`Podfile.lock`、`pnpm-lock.yaml`）在计划期已由 Kernel 自动串行化写冲突；多个 WorkUnit 完成后由 integration WorkUnit（kind `'integration'`）在独立集成分支按 DAG 拓扑顺序逐个 merge 并跑 L1 验证，失败只隔离修复对应分支，绝不在主 checkout 手工解冲突。

### 11.4 Tool Search 渐进披露、Runbook 两段自学习与迁移版本纪律

- **Tool Search（M2 扩 `tool-gateway`）**：工具分 `essential`（常驻 ≤8 个，如 `workstation_outcome_report`、`workstation_hypothesis_record`）与 `discoverable`（GitLab diff、日志检索、scheme、设备等）——本次 `workstation_outcome_report`/`workstation_hypothesis_record` 的 `HostToolDefinition` 已显式标 `loadMode: 'essential'`，与 `HostToolBridge` 原生字段对齐；M2 的 MCP 目录工具统一通过 `workstation_tool_search` 按需检索注入，并按 `role`（`scout/critic/writer/verifier`）过滤可检索集合。
- **Runbook 两段自学习（防记忆自毒）**：只在任务 verified-pass 且 CI 绿后从“最后成功路径”（剔除中间失败轮次事件）提炼候选 `RepoRunbook`（绑定 `projectKey`、工具链版本、相关构建文件哈希）；先以 `candidate` 状态写入 Context Store，经后续任务沙箱试跑或验证通过后晋升 `active`；一旦采用后失败率上升自动降级为 `stale` 停用。绝不让单次未验证的模型自我总结直接成为全局高优先指令。
- **数据库迁移号纪律（长期有效）**：版本 `1`（`001_core.sql`）、`5`（`005_remote.sql`）、`6`（`006_hot_query_indexes.sql`）已在账本/计划中占用，`2/3/4` 分别为 `002_context`/`003_workflow_verification`/`004_forge` 预留。未来新增表/列一律使用 **版本 7 起**的新迁移文件，或并入**该功能归属里程碑已预留的迁移文件**（如 context 相关并入 `002_context.sql`、workflow/verification 相关并入 `003_workflow_verification.sql` 的预留归属任务中实现）；**严禁修改任何已应用迁移文件字节**（checksum 账本校验会拒绝启动）。
- **Backlog 任务基线纪律**：当前计划基线保持 **154 个任务**（M0 31/31 完成，M1–M5 共 123 个 todo）不变，`package-exports-contract.json` 与 `docs/plan/tasks/*` 生成物不漂移。下一节列出的 M1 薄切片作为**候选补充任务卡草案**冻结在文档中，需要纳入正式 DAG 时由统一变更一次性追加并运行 `validate-and-render.mjs` 重生成基线数字（避免局部修改任务文件造成 154/355/exports 多处基线不一致）。

---

## 12. 候选补充任务卡草案（纳入正式 `plan/tasks/M1.json` 前的冻结输入）

以下 3 张卡是后续正式 re-baseline 时的精确输入草案（文件路径均已避开现有任务 `files` 与预声明子路径；若跨包导出新增子路径需同步预声明 `package-exports-contract.json`）：

1. **`M1-ACC-01`（最小生产验收切片，`stream: 'verification'`，size M，P0）**
   - `dependsOn`: `['M0-DMN-01']`（M0 后已落地于 `workstationd/src/autonomy/*` 的核心部分直接作为其实现基础，此卡用于把实现下沉/归入 M1 正式包或补齐 `ui_flow`/`screenshot` criteria 的 M3 前兼容适配）。
   - 内容：正式 `VerificationPort` 契约抽象与 `project-profile` 只读探测精简版；`M3-EVD-01`/`M3-EVD-02`/`M3-PRF-01` 后续在其接口上扩展而非另起接口。
2. **`M1-HYP-01`（Planner/PlanPatch 工作流接线，`stream: 'orchestration'`，size M，P0）**
   - `dependsOn`: `['M1-CTX-03']`（Kernel `plan.propose`/`plan.patch`/`hypothesis.*` 纯域命令已在本设计落地；此卡负责把 Planner 模型角色产出接入 Kernel 命令，并把 `RejectedApproaches` 不可截断分区接入 `CapsuleCompiler`）。
3. **`M1-ORC-02`（跨 Harness 只读会诊与自动升级路由，`stream: 'orchestration'`，size L，P0）**
   - `dependsOn`: `['M1-ORC-01', 'M1-CTX-04', 'M1-ACP-04']`（实现 §11.1 `AdvisoryConsultPort` 接 `AcpV1Driver` 只读会话，接入 `M3-WFL-03` 之前的精简 `detectStagnation` 信号，并在 `M1-E2E-01` 增加自动会诊验收场景）。

---

## 13. 量化验收指标（Super-agent 效果度量）

1. **谎报完成拦截率（False-Done Catch Rate）**：注入谎报完成的脚本 agent，Core 独立验收首轮拦截率必须 **100%**（S5 E2E 已实测通过：首轮 `failed` 后才进入自修复，绝无直接 `done`）。
2. **受保护测试篡改拦截与恢复率**：篡改 `protectedPaths` 的注入测试必须 100% 被识别、受保护文件 100% 字节还原、任务 `done` 次数为 0（本次 S6 E2E 实测为硬断言）。
3. **自动修复收敛与轮数上界**：`product_code` 首轮失败经自动修复后收敛轮数分布（平均 ≤ 2 轮），超限任务诚实落 `failed`/`paused_human`，绝不无限烧预算。
4. **基础设施故障零代码修改率**：`infra_env` 故障注入时业务源码变更文件数恒为 **0**（triage 单测 + supervisor 行为断言）。
5. **跨轮/跨 Harness 重走死路率**：Kernel `hypothesis.record(status='rejected')` 已写入账本并在 `buildRepairPrompt` 中注入近期 `RejectedApproaches`（M1 继续验收 B harness Capsule 含 `rejectedApproaches` 不可截断分区）。
6. **插话不丢字/不提前完成率**：慢回合中 `auto` 插话 100% 被投递且 run 在后续指令完成前不被标 `done`（已在 `autonomy-supervision.test.ts` 硬断言通过）。
