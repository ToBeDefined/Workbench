# Workbench 接口与跨任务契约冻结（Interface Freeze）

> **地位**：所有并行任务执行前的共同契约基线。各任务卡 `interfaces` 字段与本文冲突时，**以任务卡 ID 所属流的所有者规则 + 本文全局不变量为准**；发现矛盾不要私自改他人文件，按 `implementation-plan.md` 升级给集成者处理。
> **配套文档**：
> - 主架构：[`../../architecture/workbench-architecture.md`](../../architecture/workbench-architecture.md)
> - UI 与 TSP 原生界面设计：[`../../architecture/ui-stack-and-tsp.md`](../../architecture/ui-stack-and-tsp.md)
> - 执行手册：[`../implementation-plan.md`](../implementation-plan.md)
> - 本地验证 runbook：[`../runbooks/local-verification-and-spikes.md`](../runbooks/local-verification-and-spikes.md)

---

## 1. Monorepo、包命名、exports 与分层依赖契约

### 1.1 Workspace 与工具链
- Node **`>=24.0.0`**（开发基准 Node 24.19，内置 `node:sqlite` 可直接用），包管理 **pnpm**（单一根 `pnpm-lock.yaml`），语言 TypeScript（`strict`, `module: "NodeNext"`, `target: "ES2023"`, `verbatimModuleSyntax: true`, `exactOptionalPropertyTypes: true`）。根 `package.json` 保持 `"type": "module"`。
- `pnpm-workspace.yaml` 的 `packages` 必须包含三项：`packages/*`、`apps/*`、`clients/*`（`M0-ENG-01` 负责；缺 `clients/*` 会导致 `@wb/tern-plugin` 不被识别为 workspace 包）。
- 日常开发运行方式：源码运行 `tsx` / `vitest`（通过 `exports` 的 `source` 条件直接读 `.ts`，免先 `tsc` 编译全仓），生产入口 `node dist/...`。
- **锁文件纪律**：`pnpm-lock.yaml` 不属于任何任务 `files`；任务 worktree 内禁止把 `pnpm-lock.yaml` 的冲突 diff 提交进 merge（详见 `implementation-plan.md` §4.3）。

### 1.2 `package.json` `exports` 规范（无巨型 barrel）
每个 `@wb/*` 包（由该包脚手架任务在 `package.json` 中一次性预声明公共子路径）：
```json
{
  "name": "@wb/example",
  "type": "module",
  "exports": {
    "./task": {
      "types": "./dist/task.d.ts",
      "source": "./src/task.ts",
      "default": "./dist/task.js"
    }
  }
}
```
- **禁止维护巨型 `src/index.ts` barrel** 把所有模块揉在一起导出（避免并行修改同一文件 + 循环依赖 + tree-shaking 失效）；按领域子路径导出（如 `@wb/contracts/task`、`@wb/workspace/tree`）。
- 跨包 import **只能 import 对方 `exports` 声明的公共子路径**，禁止深链 `@wb/xxx/src/internal/foo.ts`。
- **`package.json` 修改权与预声明 `exports`（关键并行保障）**：
  - 普通并行特性任务**绝不修改任何 `package.json` / `tsconfig.json`**（只往 `src/` 写自己 `files` 声明的新文件）。
  - 允许改某包 `package.json` 的只有：① 该包的**脚手架创建任务**；② 对该 `package.json` 拥有明确 `files` 所有权的 **`DMN` 组合根链任务**（如 `apps/workbenchd/package.json` 归 `M0-DMN-01`→…→`M5-DMN-01` 有序链，用于追加 workspace `dependencies` 字段，追加时不得删改既有 `exports`）；③ `M5-PRO-01` 给 `packages/protocol/package.json` 加 `ws`（依赖 `M0-PRO-01` 有序）。
  - **预声明子路径数据源：`plan/package-exports-contract.json`**（已生成并随计划入库，从全部 153 个任务的 `files` 静态提取了 30 个包的 392 个非 test 公共子路径，含 `.ts` 与 `.tsx`——包含后续里程碑才创建的 `control/session.ts`、`forge.ts`、`wss-server.ts`、`mission-pane.tsx` 等）。`new-package.mjs` 创建包时自动把该包全部预声明子路径写进 `exports`（`./<sub>` → `{ types:'./dist/<sub>.d.ts', source:'./src/<sub>.ts', default:'./dist/<sub>.js' }`；`.tsx` 源文件对应 `./src/<sub>.tsx` 与 `./dist/<sub>.js` 同理映射，由 `sync-package-exports.mjs` 按实际后缀生成）。
  - 这样既保证 `exports` 是**显式子路径清单（无通配暴露私有实现）**，又保证未来才实现的文件从 scaffold 完成那一刻起就具备合法 exports——后续同包任务只创建对应文件，**永不改 `package.json` 加 exports**。需要手动核对或修复时由 scaffold/`DMN` 任务（仅对 `files` 里拥有的那个包）运行 `node scripts/sync-package-exports.mjs --only <pkgDir>`（只改该包 `package.json` 的 `exports` 字段）；`node scripts/sync-package-exports.mjs --check` 校验当前已存在的包全部符合契约。
  - 两个整目录自包含包由各自唯一任务全权管理（`files` 为目录 `/**`）：`packages/web-server/**`（`M2-WEB-01`）与 `packages/web-remote/**`（`M5-WAP-01`）。其中 `packages/web-remote` 的公共入口固定为 **`@wb/web-remote/server`**（在 `src/server.ts` 导出 `startRemoteWebServer` 并在其 `package.json` `exports` 中显式声明 `"./server"`），供 `M5-DMN-01` 跨包 import。
  - 若计划外新增了需要被**其他包** import 的新文件：先由主控集成者把子路径加进 `plan/package-exports-contract.json` 并由合法持有该 `package.json` 的任务同步 `exports`；**同包内部**文件互相 import 不需要走 `exports`，直接用相对路径 `./sub.js` 即可。

- **`source` 条件解析与相对 import 后缀（防 `dist` 未编译报错）**：
  - `tsconfig.base.json` 配 `"customConditions": ["source"]`；根 `vitest.config.ts` 配 `resolve: { conditions: ['source'] }`（均由 `M0-ENG-01` 建立，两个配置缺一不可：否则 `tsc` 或 `vitest` 会走 `default` 指向 `./dist/*.js`，在未提前 build 的干净 worktree 里报模块不存在）。
  - 包内部相对 import 统一写 **`.js` 后缀**（如 `src/a.ts` 中 `import { x } from './b.js'` 指向 `src/b.ts`），符合 `module: "NodeNext"` ESM 规则，`tsc` 编译到 `dist` 后 Node 无需重写路径直接运行。
  - `apps/workbenchd` 与 `apps/wb` 的 `src/commands/*`、`src/routes/*` 走目录自动发现，未放进 `exports` contract（外部不要跨包深链 commands/routes；入口导出文件如 `composition.ts`、`run-service.ts` 已在 contract 内）。

### 1.3 分层依赖红线（`scripts/check-import-boundaries.mjs` 检查）
- `packages/contracts`：**零内部 `@wb/*` 依赖**（只允许 `zod` 与 Node 纯类型/内置模块；绝不 import `@wb/protocol` 或 `@wb/storage`）。
- `packages/kernel`、`packages/policy`：只依赖 `@wb/contracts` 与纯工具，不 import runtime/IO/子进程模块（TaskKernel 纯函数、零 I/O）。
- `packages/runtime-*` / `packages/orchestration` / `packages/workflow`：不 import `apps/*`；不反向依赖 `apps/workbenchd`。
- **跨包并行解耦用结构化 Port（依赖倒置 DIP）**：功能模块 A 需要功能模块 B 的能力但 B 尚未合入（或不希望声明硬包依赖）时，在 A 自己的文件里定义最小结构化接口（如 `GateServicePort`、`TreeHasher`、`ArtifactTransferPort`、`EventLogReader`），构造函数注入；只有该里程碑的 **`DMN` 组合根任务**在 `apps/workbenchd` 里 import 两边具体实现并装配。
- 任何 `packages/*` 与 `clients/*` **禁止 import `apps/*` 内部源码**。`clients/web` 浏览器代码连 Node 内置模块也不能在运行路径 import（纯浏览器 `.js` ESM）。
- 新包默认层归属（供 `package-map.mjs` 规则参考）：`@wb/contracts` 独立最底层；`@wb/kernel`、`@wb/policy` 领域纯层；`@wb/runner-remote`、`@wb/web-remote`、`@wb/protocol`、`@wb/storage`、`@wb/context`、`@wb/workspace`、`@wb/artifacts` 为基础设施/服务层（可依赖 contracts、声明过的协议/存储接口）；`apps/workbenchd`、`apps/workbench-runner`、`apps/wb` 为应用组合根层（可依赖所有服务层）；`clients/*` 为客户端适配层（只可依赖公开协议契约与纯工具，不可 import 服务端内部实现）。

### 1.4 已分配的核心包名
- `@wb/contracts`、`@wb/protocol`、`@wb/storage`、`@wb/kernel`、`@wb/policy`、`@wb/artifacts`、`@wb/workspace`、`@wb/context`、`@wb/orchestration`、`@wb/workflow`、`@wb/devices`、`@wb/ui-driver`、`@wb/forge-gitlab` 等（以各任务 `packages` 字段为准）。
- 应用与客户端：`@wb/workbenchd`（`apps/workbenchd`）、`@wb/wb`（`apps/wb`）、`@wb/workbench-runner`（`apps/workbench-runner`）、`@wb/tern-plugin`（`clients/tern-plugin`）、`@wb/runner-remote`（`packages/runner-remote`）、`@wb/web-remote`（`packages/web-remote`）、`@workbench/web-client`（`clients/web`）、`@wb/tsp-panes`（`packages/tsp-panes`，官方 `@stencil-hq/tern` TSX 原生面板包）。

---

## 2. SQL 迁移文件唯一负责人与数据库不变量

### 2.1 迁移文件分配表（文件名数字序 = `schema_migrations.version`）
| 迁移文件 | version | 唯一负责创建/写入该文件的任务 | 包含的表 / 对象 |
| --- | ---: | --- | --- |
| `packages/storage/migrations/001_core.sql` | 1 | 计划已预置并通过 `node:sqlite` 实测；`M0-STO-01` 集成校验（禁止改名/重排既有列语义） | **28 张逻辑表/虚拟表**（不含 FTS5 自动创建的 5 张 shadow 表）：`schema_migrations`, `meta`, `command_receipts`, `tasks`, `threads`, `events`, `events_fts` (FTS5), `thread_heads`, `work_units`, `outbox`, `inbox_dedup`, `artifacts`（含 `keep_until` 列）, `artifact_links`, `worktrees`, `checkpoints`, `session_bindings`（含 `workspace_set_id`/`pool_slot_id` 可空外键）, `prompt_deliveries`, `gates`, `jobs`, `managed_processes`，多仓扩展 4 张 `workspace_sets`, `workspace_set_repos`, `changesets`, `changeset_mrs`，以及目录池/互斥/备份扩展 4 张：**`directory_pools`, `pool_slots`, `resource_leases`, `pool_backups`**；另含触发器 **`events_fts_ad`**（`AFTER DELETE ON events` 按 `rowid=old.seq` 同步删除 FTS） |
| `packages/storage/migrations/002_context.sql` | 2 | **`M1-CTX-01`** | `context_blocks`（UNIQUE(thread_id, kind, version)）、`adr_records`、`hypothesis_records`、`artifact_annotations` 等 Context 域表 |
| `packages/storage/migrations/003_workflow_verification.sql` | 3 | **`M3-STO-01`**（**独占 M3 全部新增主库 DDL**，其他 M3 任务不得自行新建迁移文件改主库表结构） | `devices`、`device_leases`（含 `fencing_token`、`owned_by_workbench_snapshot`，部分唯一索引保证同设备最多一条 active/releasing 租约）、`verification_evidence`、`review_findings`（UNIQUE(task_id, dedupe_key)）、`workflow_runs`、`workflow_node_attempts`、`workflow_timers`、`workflow_outputs` |
| `packages/storage/migrations/004_forge.sql` | 4 | **`M4-GLB-02`** | `forge_cache(kind, cache_key, head_sha, payload_json, fetched_at, expires_at, PK(kind, cache_key))` 及 M4 域缓存表 |
| `packages/storage/migrations/005_remote.sql` | 5 | **`M5-SEC-02`**（独占 M5 主库迁移） | `principals`、`pairing_invites`、`remote_sessions`、`remote_runners`（status 含 `online/draining/quarantined/offline/reconciling`）、`remote_audit_log`、`distributed_leases`（供 `M5-SCH-02` 读写） |

### 2.2 迁移与 SQL 编写纪律
1. **迁移框架行为**（`M0-STO-01`）：按文件名数字升序；每个迁移在单个 `BEGIN IMMEDIATE ... COMMIT` 同步事务中执行并写入 sha256 checksum；已应用版本 checksum 不符或 `min_reader_version` 高于当前版本 → **拒绝启动且绝不删库**；迁移前后跑 `PRAGMA quick_check`；执行迁移连接 `PRAGMA foreign_keys = ON`。
2. **命名与类型**：表/列 `snake_case`；主键 TEXT（UUIDv7/ULID 等可排序 ID）；时间戳 INTEGER 毫秒；JSON 统一 TEXT 列经 `@wb/storage` 的 `stringifyJson` 编码，**不直接绑定裸 JS 对象为 SQL 参数**；**无外键指向更晚版本迁移才创建的表**（避免跨里程碑打开低版本子集时报错）。
3. **严禁业务代码绕过迁移建主库表**：Control 主库新表只能进上述 `00X_*.sql`（**包括 `M5-SCH-02` 的 `distributed_leases`**，禁止在代码里 `CREATE TABLE IF NOT EXISTS` 绕过 checksum 账本）。Runner 进程自己的**独立本地 SQLite 文件**（存 `runner_command_receipts`、`runner_event_spool`）物理上不与 Control DB 同文件，由 `M5-RUN-01` 在 Runner 本地库自建 `CREATE TABLE IF NOT EXISTS` 是允许的例外；**第二个明确例外**是 `M0-LPB-01` 的 `host-lock.ts`：为跨进程/跨主库实例互斥在 `hostLockDir`（本机文件系统）下为每个 `sha256(resourceKey)` 打开的纯锁用途 `<hash>.sqlite` 文件——**只借 SQLite 原生文件锁执行 `BEGIN IMMEDIATE`，不建任何业务表、不存业务数据、绝不 unlink 锁库文件**（业务主库表仍严禁绕过迁移自建）。
4. **`inTransaction` 同步铁律**：`inTransaction<T>(db, fn: () => T): T` 内 `fn` **禁止返回 Promise / 禁止跨 `await`**（实现检测 `isTransaction` 拒绝嵌套事务、发现 Promise 立即抛错）。所有外部网络/子进程/模型调用必须先完成后进事务、或在事务提交后通过 Outbox 执行。

### 2.3 `001_core.sql` 已落地的关键索引语义（不要破坏）
- **写者租约唯一索引**：
  ```sql
  CREATE UNIQUE INDEX session_bindings_active_writer_unique
    ON session_bindings(active_writer_key) WHERE active_writer_key IS NOT NULL;
  ```
  `active_writer_key` **只在当前持有活跃写者租约时非 NULL**；租约释放/park/close 时必须**置回 `NULL`**（历史 binding 行保留且互不冲突；不要拿 `thread_id` 永久非空占坑，否则一个 thread 永远只能有一条历史 binding）。
- **Gate 唯一 open 索引**：`gates(work_unit_key, gate_key) WHERE status = 'open'`。`work_unit_key` 列 `NOT NULL DEFAULT ''`（用空串而非 NULL 表达“任务级 gate”，确保 SQLite 部分唯一索引把无 workUnit 的同 key gate 也约束为最多一个 open）。`status` CHECK 限定 `open/resolved/expired/cancelled`。
- **Artifact GC 可达性**：判断 CAS 对象是否可回收依据 `artifact_links` 引用与未完成 outbox/payload 引用 + grace period，**不依赖容易漂移的内存/列 `ref_count`**；`M0-ART-01` `putStream` 先写 `.tmp` 边算 sha256 边限大小再原子 rename。
- **Prompt 投递幂等账本**：`prompt_deliveries` 含 `logical_turn_key UNIQUE`、`marker`、`payload_hash`、`capsule_hash`、`status`（`prepared / sent_awaiting_ack / delivered / uncertain / superseded`）——崩溃恢复“先查后重发”靠它，不靠猜。
- **互斥租约唯一索引与状态同步 CHECK**（`resource_leases`，目录池/`in-place`/路径重叠/`git-common-meta`/`build-permit`/`ftc-user-config` 共用）：`CREATE UNIQUE INDEX resource_leases_active_key_unique ON resource_leases(resource_key) WHERE released_at IS NULL;`；表级 `CHECK ((state = 'released') = (released_at IS NOT NULL))` 保证 `state` 与 `released_at` 永远同步，`CHECK (kind NOT IN ('dir-slot','project-root','in-place') OR canonical_path IS NOT NULL)` 保证路径类租约必有 realpath；`owner_task_id`/`workspace_set_id` 外键为 **`ON DELETE SET NULL`（禁止 CASCADE 删租约）**，`pool_slot_id` 外键 NO ACTION（禁止删有租约历史的槽位行）。`pool_slots.canonical_path` 全局 UNIQUE，导入默认 `state='admission_pending', enabled=0`。

---

## 3. 错误模型与冻结错误码表

### 3.1 `Result` 与 `DomainError`（`M0-CON-01` 实现并冻结）
```ts
export type Result<T, E = DomainError> = { ok: true; value: T } | { ok: false; error: E };

export interface DomainError {
  code: string;                    // 必须是 ERROR_CODES 常量表中的值
  message: string;                 // 人类可读摘要（脱敏，不含 token/私钥）
  reasonCode?: string;             // 可选业务细原因（如 SESSION_MOVED 细节）
  retryable?: boolean;             // 上层是否可安全重试提示（非盲重试授权）
  details?: Record<string, unknown>; // 结构化上下文（如最新 version、当前 holder、fencingToken）
}
```
- `DomainError` 跨进程/JSON-RPC 传输时必须可 `JSON.stringify`，**不携带原始 `Error.stack` 或本机敏感绝对路径到非本机连接**。
- **JSON-RPC 错误映射**（`M0-PRO-01` `RpcRouter`）：线上传输错误对象形如 `{ code: <JSON-RPC 数字码，如 -32602>, message: <摘要>, data: { domainCode: <ERROR_CODES 值>, reasonCode?, retryable?, details? } }`；标准映射：参数 Zod 校验失败 → `-32602` + `INVALID_INPUT`/`INVALID_PARAMS`；未知 method → `-32601` + `METHOD_NOT_FOUND`；领域 `DomainError` → `-32000`（或自定义区间）+ `data.domainCode` 放原 `error.code`；未预期异常 → `-32603` + `INTERNAL_ERROR`（日志内记录完整堆栈但响应只给 requestId）。
- `CallerScope` / `principalId` / `scopes` **由连接握手上下文注入**，绝不能由模型工具调用参数传入伪造身份（`M0-CON-03` 契约）。

### 3.2 `ERROR_CODES` 全集（在 `M0-CON-01` 一次性预定义，后续任务只引用不私加）
```
INVALID_INPUT, INVALID_PARAMS, METHOD_NOT_FOUND, NOT_FOUND,
INTERNAL_ERROR, TIMEOUT, CANCELLED, INFRA_ERROR,
WORKTREE_BUSY, SESSION_LEASED, SESSION_MOVED,
BUDGET_EXCEEDED, BUDGET_INSUFFICIENT, STALE_GENERATION,
UNKNOWN_OUTCOME, POLICY_DENIED, UNSUPPORTED_CAPABILITY,
IDEMPOTENCY_CONFLICT, VERSION_CONFLICT, GATE_ALREADY_RESOLVED,
FRAME_TOO_LARGE, PACK_UNAVAILABLE
```
各域特有但只在单包内部使用的细原因（如 `stale_chunk`、`missing_device`）放入 `reasonCode` 字符串，不污染全局 `code` 联合类型。

---

## 4. 跨驱动（AgentDriver）与会话语义核心不变量

适用于 `OmpRpcDriver`（`M0-OMP-*`）、ACP v1 Driver（`M1-ACP-*`）、远程 `RemoteAgentSessionHandle`（`M5-RUN-02`）及 ACP Session Facade（`M2-FAC-*`）——**上层 `SessionService` / `TaskKernel` 只面向 `M0-CON-03` 的 `AgentDriver` / `AgentSessionHandle` Interface，不关心底层是 omp RPC 还是 ACP stdio 还是远程 WSS 桥**。

1. **`AgentDriver` 形状**：`{ kind; probe(instance); open(spec, ctx) }`；`AgentSessionHandle` 提供 `send / steer / interrupt / configure / respondToRequest / close / subscribe`（可选 `fork? / readMessages?` 由 `AgentCapabilities` 显式声明）。
2. **`SteerAck` 三态（绝不把失败伪装成已注入）**：
   ```ts
   type SteerAck =
     | { kind: 'injected' }                       // 已被当前进行中的 turn 接收（如 omp RPC steer）
     | { kind: 'prompt_required'; reason: string } // 当前不支持中途注入，需要等新 turn 或走队列 prompt
     | { kind: 'unsupported' };                   // 该 driver/模型不支持 steer
   ```
3. **`interrupt`  settle 语义**：`interrupt()` 返回的 Promise **只有在旧前台 turn 确认完全停止（收到 settled / 进程退出确认）后才 resolve**；在此之前上层不得向同一 binding 发送新 prompt。`RemoteAgentSessionHandle` 也必须等远端真实 settle 才 resolve（见 `M5-RUN-02`）。
4. **Settle 与事件终态**：一次逻辑前台 turn 的完成判定以 driver 的终态事件为准（omp RPC 注意 `prompt_result(sessionSettled=false)` 与后续 `session_settled` 的区别——以 `M0-OMP-01` 实测 Spike 结论为准；ACP 以 `session/prompt` response 的 `stopReason` 为准）。
5. **父子会话与子代理约束**：
   - 观察到的 subagent / child session 默认只读（`subagentObservation` 能力标记），禁止向 child binding 发送 `steer`/`send` 抢写；
   - 成本聚合：**父会话报告的累计 cost 若已含后代开销，汇总器不得再把 child 的 cost 加一遍**（按 driver 的 `costReporting` 能力字段与 binding 父子关系去重）。
6. **写者唯一性与 `SessionService` 租约**：同一逻辑写者键 `active_writer_key` 在 SQLite 层有非 NULL 唯一索引兜底；跨 Controller（如用户在 Tern 里手开输入与 Core 自动编排同时存在）通过 `acquireInteractiveLease` / `controller-lease` 仲裁，显式 takeover 必须写审计事件。
7. **观测模式与托管模式分离**：`SessionService.openOrAttach({ mode: 'managed' | 'observed' })` —— `observed`（如只读 tail 用户手开的 omp JSONL，`M1-CTX-08`）绝不写 session 文件、绝不向该 omp 进程注入 prompt。
8. **跨机迁移串行交接**：任何 session handoff 必须先源端 settle → close handle → 释放写租约 → 打包 → 目标端恢复；源端一旦标记 `moved`，后续对源 binding 的 `send`/`steer` 必须拒绝（`domainCode: 'SESSION_MOVED'` 或 `'SESSION_LEASED'`）。

---

## 5. 上下文、Evidence、工作流与交付不变量

1. **Capsule 与 `treeHash`**：
   - `treeHash` 是 **Git tree OID**（通过临时 index 计算 `git write-tree` 等价物，不修改用户真实 index，遵循 `M0-WSM-01`），不是 commit SHA、不是时间戳。
   - `VerificationEvidence` 绑定 `treeHash` 与 `buildArtifactSha`；代码 `treeHash` 变化后，旧 `treeHash` 的通过性证据标记为 **stale**（不能拿修改前的测试通过截图冒充修改后通过）。
   - `provenance.authorKind === 'human_user'` 只能由已认证的用户控制入口写入，模型工具调用身份禁止伪造 `human_user`。
   - Handoff 投递状态机（`M1-CTX-04`）：崩溃恢复后对 `uncertain` 状态的投递**先查询目标 session 历史是否已含 marker**（`logical_turn_key` / 唯一 marker），确认未送达才重发；避免重连后重复注入大段上下文。
2. **任务与 Gate**：
   - 所有入口（Tern、ACP Facade、CLI、Web、内部定时器）对 TaskKernel 的写操作收敛到统一 `submit(command)` 入口，事件与投影与 Outbox 在**同一事务**提交（`commitCommand`），重放 `commandId` 且 `payloadHash` 相同返回首次结果、不同抛 `IDEMPOTENCY_CONFLICT`。
   - `resolveGate` 幂等：同一 gate 重复提交**相同** choice 返回原 resolution；提交**不同** choice 返回 `GATE_ALREADY_RESOLVED`（HTTP 409）；默认超时策略 `pause_safe`（暂停等待人工，不擅自选择高危分支）；取消任务批量 cancel 关联 open gates。
3. **设备租约与防误伤红线**：
   - `ownedByWorkbench === true` 必须**同时满足**：名称以 `WB-`（iOS 模拟器）或 `wb_`（Android AVD）开头 **且** 存在于本工作台创建的 `devices` 表中。名字像但非本工作台创建的一律 `false`。
   - 任何 boot/tap/install/shutdown/delete/erase 前必须校验目标 UDID 属于当前持有的租约且 `ownedByWorkbench` 为 true；测试绝不触碰运行前已存在的用户设备（如本机正在运行的 `iPhone 17 Pro Max`）。
   - `DeviceBroker` 每次 acquire 递增 `fencingToken`；心跳过期进入 `reconcile` 先查 owner/Job 引用再标 `releasing`，不盲目擦设备；`baguette heal` 会重启 SpringBoard 杀 App，**只有 infra 恢复器显式判定全局输入失效时才可调用**，普通 `BaguetteDriver` 永不自动调用。
4. **自主闭环与自修预算**：
   - 验证失败修复循环、CI 自修循环均有**硬 `maxLoops`**（默认交付 GitLab 段 `wait_ci` 为首次 + 最多 3 轮代码修复；infra 失败重试指定 job 不计入代码修复轮数）。
   - 改动验收测试/断言保护路径（`AcceptanceCriterion.protectedPaths`）由 anti-cheat 检查拦截——模型不得靠删测试或放宽断言来让门禁变绿。
   - 默认交付终点：**GitLab Draft MR + 当前 `headSha` 对应 CI pipeline 绿 → 停止，报告待人工合并**。不自动 merge、不自动发布。`push` 非快进默认拒绝（`POLICY_DENIED`），绝不无 lease `--force`。
5. **Rust 热路径**：TS 实现是语义基准与 **fallback**（日常 `tsx watch` 开发没有 Rust binary 也能跑）；Rust sidecar 加速的 treeHash / 大日志索引 / xcresult 解析等结果必须与 TS/Git 基准做差分测试一致。

---

## 6. Control API 分组、`registry.ts` 与守护进程/CLI 自动发现

### 6.1 `packages/contracts/src/control/` 文件归属
| 文件 | 唯一创建者（任务 ID） | 导出内容 |
| --- | --- | --- |
| `control/core.ts` | `M0-CON-04` | Core 系统/健康/任务基础方法 specs |
| `control/registry.ts` | `M0-CON-04` 创建；**只有** `M0-CON-04` → `M1-DMN-01` → `M2-DMN-01` → `M3-DMN-01` → `M4-DMN-01` → `M5-DMN-01` 依次修改 | `composeControlSpecs(groups)` 合并各域分组并检测重名（重名报错/抛异常） |
| `control/session.ts` | `M1-ORC-01`（`M1-DMN-01` 负责注册进 `registry.ts`） | session/thread/switchDriver RPC specs |
| `control/gates.ts` | `M2-POL-03`（`M2-DMN-01` 注册） | gates list/resolve/cancel RPC specs |
| `control/verify.ts` | `M3-CON-01`（`M3-DMN-01` 注册） | verify/device/workflow RPC specs |
| `control/forge.ts` | `M4-CON-01`（`M4-DMN-01` 注册） | mr/pipeline/diff/capability RPC specs |
| `control/remote.ts` | `M5-SEC-02`（`M5-DMN-01` 注册） | `remote` 命名空间 RPC specs、`REMOTE_SCOPES`、`REMOTE_WEB_ROUTES`、`remoteApiPath` |
| `control/pool.ts` | `M3-LPB-01`（**不改 `registry.ts`**，由 `routes/pool.ts` 自动发现模块直接用 specs 在 `router` 注册） | `pool.list/import/admit/disable/drain/reconcile/inspect` specs |

- 契约文件统一遵循 `M0-CON-04` 类型：`ControlMethodSpec { name, request: ZodType, response: ZodType, requiredScope: string, kind: 'query' | 'command' | 'subscription' }`。
- `WireEnvelope`（`M0-CON-04`）：`{ v: 1, connectionId, epoch, seq, type: 'cmd' | 'res' | 'evt' | 'ack' | 'ping' | 'pong', id?, method?, replyTo?, traceparent?, body }`。`epoch` 在同一服务进程生命周期内不变，进程重启产生新 `epoch`（客户端据此触发 `snapshot_required` 或重新拉快照，见 `M5-PRO-02`）。

### 6.2 `workbenchd` 路由自动发现
- `apps/workbenchd/src/router-loader.ts`（`M0-DMN-01`）提供 `loadRouteModules(dir)`：**按文件名排序**动态 import 目录内 `.ts`/`.js` 非 test 文件，每个模块必须导出 `export function register(router, ctx): void`。
- 文件命名按里程碑/域隔离（`core.ts`、`session.ts`、`gates.ts`、`bridge.ts`、`verify.ts`、`forge.ts`、`capabilities.ts`、`remote.ts`），互不修改他人路由文件；**只有各里程碑 `DMN-01` 任务能改 `apps/workbenchd/src/composition.ts` 与 `apps/workbenchd/package.json`**。
- `ctx` 扩展向后兼容：后续 `DMN` 往 `ctx` 上新增可选/新增字段时必须保证既有 `core.ts` 等路由解构字段不缺失。

### 6.3 `wb` CLI 命令自动发现
- `apps/wb/src/bin.ts`（`M0-CLI-01`）启动时扫描 `apps/wb/src/commands/` 下命令模块，同名命令报错并以非零退出。
- 每个命令文件导出：
  ```ts
  export const command = {
    name: string,        // 顶层命令名，如 'remote'、'runner'
    summary: string,
    flags: ...,          // 遵循 cli-kit.ts 声明格式
    async run(args, ctx): Promise<number> // 返回进程退出码；0 成功，非零失败
  }
  ```
- `ctx` 约定（`M0-CLI-01`）：`ctx.client` 封装 UDS RPC 与事件订阅；`ctx.json` 为 true 时 **stdout 只输出合法 JSON**，所有进度/诊断日志走 stderr（方便 `jq` 管道与脚本解析）。
- 子命令（如 `wb remote pair`、`wb runner status`）在各自单文件 `commands/<name>.ts` 内部解析二级子命令（参数 `args._` 或 `cli-kit` 位置参数），**禁止为同一顶层命令拆多个同名 `command.name` 文件**（会触发同名报错）。
- 特性任务**绝不修改 `apps/wb/src/bin.ts` 或 `apps/wb/package.json`**（除 `M0-CLI-01` 与各里程碑 `DMN-01`）。

---

## 7. Tern 插件契约冻结（基于 Tern 1.0.6 实测与官方 `longrun` 示例）

完整实测背景见 [`../../architecture/ui-stack-and-tsp.md`](../../architecture/ui-stack-and-tsp.md) §2.1 与 §5。这里冻结可编码契约：

### 7.1 `plugin.toml`（只归 `M2-PLG-01` 修改，此后任何任务不改）
- 顶层：`schema = 1`（整数）、`id = "workbench"`、`name = "Workbench"`、`version = "0.1.0"`、`description`、`host = "host.luau"`（只用 `host`，不再写 `service`）、`window = "window.luau"`。
- 唯一 block：`[[blocks]]` → `id = "mission"`、**`title = "Mission Control"`（必填）**、`ui = "main"`。
- UI entry：`[ui.main]` → `entry = "ui.luau"`、`capabilities = []`（核心数据走 bridge，不靠用户手动开启 `ui.cap` 权限）、`modules = [9 个预声明相对路径]`。
- 9 个 `modules` 预声明文件（`M2-PLG-01` 创建 stub `return {}` 保证文件存在；stem 唯一，对应关系如下）：

| 相对路径 | stem（`ui.luau` 内 `require` 名） | 最终实现者 |
| --- | --- | --- |
| `src/view-model.luau` | `view-model` | `M2-PLG-02` |
| `views/shared.luau` | `shared` | `M2-PLG-02` |
| `views/overview.luau` | `overview` | `M2-PLG-02` |
| `views/detail.luau` | `detail` | `M2-PLG-02` |
| `views/gates.luau` | `gates` | `M2-PLG-02` |
| `views/evidence.luau` | `evidence` | `M2-PLG-02` |
| `mr/model-mr.luau` | `model-mr` | `M4-VWR-02` |
| `mr/views-mr.luau` | `views-mr` | `M4-VWR-02` |
| `mr/actions-mr.luau` | `actions-mr` | `M4-VWR-02` |

- 若未来 M4/M5 还需要更多 `ui.luau` 子模块：优先复用上述 9 个文件内部按子表拆分导出（如 `views/detail.luau` 内再拆纯函数，host/window 侧辅助模块直接放 `window/`、`src/` 走 host/window `./相对路径` require 不进白名单）。确需新增 `ui.luau` 白名单模块时，必须由该里程碑 `DMN` 任务（M4 归 `M4-DMN-01`——届时需先把 `plugin.toml` 加进该 `DMN` 任务的 `files` 并确认无并行冲突；M5 不加插件模块）统一改 `plugin.toml`，普通并行特性任务禁止改 `plugin.toml`。
  > 注：`M4-DMN-01` 已 owning `host.luau`、`ui.luau`、`window.luau` 并负责把 MR tab 接进 `mission` 第 5 个 tab；由于 `M4-VWR-02` 的三个文件已预声明在 `modules` 里，`M4-DMN-01` 接线时**不需要改 `plugin.toml`**。

### 7.2 三 VM 上下文 `require` 与能力矩阵（硬红线）
| VM 上下文 | 入口文件 | `require` 写法 | 允许的 `tern.*` 能力 | 禁止事项 |
| --- | --- | --- | --- | --- |
| **host** | `host.luau`（及其 `require('./src/...')` 的 `src/bridge-client.luau`、`src/host-store.luau`） | 相对路径：`require('./src/bridge-client')` | `tern.process.spawn`、`tern.fetch`、timer、`tern.json`、`cx`（BlockCx）等 | 不得 `require` 任何 `views/*.luau` 或 `ui.luau` bundle 专用模块（依赖注入传纯数据即可） |
| **window** | `window.luau`（及其 `require('./window/...')`、`require('./src/window-bridge')` 的模块） | 相对路径：`require('./window/commands')` | `tern.ui.mount`、`tern.ui.update`、`cx.git:annotate`、window `cx` 等 | 不调用 host-only `tern.block.define`；handler 保持 <50ms；不交叉 require host-store |
| **ui bundle** | `ui.luau`（及 `[ui.main].modules` 里的 9 个模块） | **裸 stem**：`require('overview')`；且为便于 host 测试 VM 直接 `require('../views/x')` 单测，**这 9 个模块之间通过 `deps` 参数互相注入依赖，模块自身零 `require`（或只 `require` 不依赖任何 stem 的自包含工具）** | bundle `ui` 对象（`ui.el`/`ui.text`/`ui.attr`/`ui.classes`/`ui.bind`/`ui.canvas`/`ui.embed`/`ui.confirm`/`ui.send`/`ui.after` 等）与纯 Lua 标准库 | **严禁** `tern.process`、`tern.fetch`、`ui.cap`、路径/时钟敏感 API；**严禁** `require('./...')` 逃出白名单；**严禁** require host/window 模块 |

### 7.3 `BlockDef`、`model` 与 `ui.luau` 签名及事件协议
```lua
-- host.luau（上下文: host）
-- 类型注解使用 BlockDef<S> / UiEvent / BlockCx（来自 tern.d.luau，全局 tern）
tern.block.define("mission", {
  init = function(cx: BlockCx, args: { string }, saved: any): MissionState ... end, -- args 是字符串数组!
  model = function(state: MissionState, cx: BlockCx): MissionModel ... end,         -- 必需（因 [ui.main] 存在）
  event = function(state: MissionState, ev: UiEvent, cx: BlockCx) ... end,          -- 读 ev.key / ev.ev / ev.value
  save = function(state: MissionState): { [string]: any } ... end,                  -- 小 JSON
  title = function(state: MissionState): string? ... end,
  unmount = function(state: MissionState, cx: BlockCx) ... end,
})

-- ui.luau（上下文: restricted ui bundle）
return {
  mount = function(ui, model) ... end,   -- 必需：首次挂载；model 含 host model() 返回值与 nativeLeaves
  update = function(ui, model) ... end,  -- 可选：后续 model 更新
  event = function(ui, ev) ... end,      -- 可选：bundle 内事件；通过 ui.send(key, name, value) 通知 host
}
```
- `ui.send(key, name, value)` 与 host `event` 字段映射（官方 `longrun` 已验证）：`ui.send("gate:g-1", "resolve", "approve")` → host `ev.key == "gate:g-1"`、`ev.ev == "resolve"`、`ev.value == "approve"`（value 为字符串；复杂参数由 `view-model` 的纯 Lua 编码器编码成字符串）。
- **`view-model` / views 签名**：纯函数 reducer（`init(opts)`、`applySnapshot(state, snapshot)`、`applyEvent(state, actionEvent)`、`encodeUiEvent(ev)`、`decodeIntent(key, evName, value)`）+ view 渲染 `render(ui, model, deps)`（调用注入的 `ui` 对象，稳定 key）；测试通过 fake `ui` recorder（记录 `el`/`text`/`attr`/`classes`/`bind` 调用生成内存树）断言 key 唯一与 intent 编码。
- **`nativeLeaves`（MR diff 等原生嵌入）**：host `model(state, cx)` 返回对象里携带 `nativeLeaves` 映射（`model.nativeLeaves[token]`，具体 token 生成走 Tern host `cx` 原生 leaf 创建 API，由 `M4-VWR-01` 提供 diff leaf 数据、`M4-DMN-01` 在 host `model` 里组装），`ui.luau` 内用 `ui.embed(key, 'native', token)` 放置；切换文件必须换 token。
- **持久化与恢复**：`save` 只存 `{ selectedTab, selectedTaskId, lastSeq, viewMode }` 等小状态；`init` 立即用 `args`/`saved` 渲染骨架并异步经 `bridge-client` 拉最新 snapshot；多副本通过 host `model` 下发一致数据，不靠 window 本地内存共享状态。
- **UI 设计纪律**：遵循 Tern 设计 rulebook（无 side stripe 色条、无 card-in-card 装饰嵌套、无装饰性渐变、无 text-transform uppercase 滥用；主题色 token 来自 Tern theme，不写死亮暗色值）；所有 Luau 文件使用全局 `tern`（不 `require("tern")` 以便 `luau-lsp` 解析类型；`BlockDef`/`BlockCx`/`UiEvent` 类型名可用，由 `tern.d.luau` 全局声明提供）。
- **Headless 验证契约（`clients/tern-plugin/scripts/verify.mjs`）**：
  - `--mode typecheck`：临时目录跑 `tern plugin types` 生成 `tern.d.luau`（不写仓库），按 `api.md` 配置 definitionFiles 跑 `luau-lsp`；找不到 `luau-lsp` 时非零退出并给明确安装提示（不得静默跳过报成功）。
  - `--unit <spec.luau>` / `--mode smoke`：在 `os.tmpdir()` 建临时插件包（复制源码 + 测试专用 `host.luau` 用相对 `require` 跑纯断言，断言失败 `error()`）+ 场景文件（仅含 `shot unit`）→ 运行 `tern plugin test <absTmpDir> <absScenarioPath> --out <absOutDir>`，env `TERN_CONFIG_DIR=<tmpConfig>`。
  - **三重防假绿判定**：① exit code === 0；② stdout+stderr 不含 `plugin failed to load`、`runtime error:`、`WARN tern_plugins`；③ `out` 下至少一个 `*.layout.json` 存在且 JSON 可解析。禁止在 scenario 中用 `dump`（ctl-only），禁止用 `plugins expect` 断言 `ui.luau` bundle 文本（只查 terminal main surface）。
  - 交互 UI 测试（已在本机 Tern 1.0.6 实测跑通完整闭环，约 1.3s）：设 `STENCIL_FIXTURE_ROOT=<tern源码>/app/tern`（含 `goldens/`）与 `TERN_CONFIG_DIR=<tmpConfig>`，scenario `.txt` 写：
    ```text
    palette "New Mission Control"
    wait 200
    key Enter
    wait 500
    click "button.wb-approve-btn"
    wait 500
    shot after-click
    ```
    实测确认：① `ui.el(key, parentKey, tag)` 在 `mount` 与 `update` 中重复调用是 **keyed upsert**（幂等更新同一 key 节点，`blocks.md` "Updating a leaf keeps its node and interaction state"），因此 `mount`/`update` 可共用同一个幂等 `draw(ui, model)` 函数；② `ui.classes(key, "cls-a cls-b")` 支持空格分隔多 class，渲染进 `layout.json` 的 CSS `path`（如 `section.wb-mission-root.wb-state-clicked`）；③ `click "<CSS selector>"` 是合法 scenario 命令（`harness.md`），点击触发 bundle `event` → `ui.send` → host `event` → `model` 更新全链路真实生效；④ 断言脚本解析 `out/<scenario>/<shot>.layout.json` 的 `elements` 数组，断言存在 `e.path` 含 `div.plugin-mount` 且含目标 class/后缀（如 `wb-state-clicked`）且 `e.visible === true`、`e.rect[2] > 0` 的元素（`layout.json` 元素条目含 `path, rect, visible` 与样式属性，**不含文本字符串字段**，所以不要用文本匹配 `layout.json`）。

---

## 8. 远程协议、鉴权与 Web HTTP API 冻结（M5）

### 8.1 Scope 与身份
- `REMOTE_SCOPES`：`gate:read`、`gate:resolve`、`task:read`、`task:submit`、`task:control`、`runner:enroll`、`runner:dispatch`、`admin:pair`、`admin:runner`。
- 权限判定**精确匹配** `principal.scopes` 包含 `spec.requiredScope`（不做隐式通配）；默认 Web 配对会话只给 `gate:read, gate:resolve, task:read`；`task:submit`/`task:control`/admin 类必须显式指定。
- 设备密钥：Ed25519（SPKI 导出，`fingerprint = sha256(spkiDer)` hex 前 32 字符）；challenge 签名消息固定域分隔串 `wb-auth-v1\n<role>\n<audience>\n<nonce>\n<exp>`；challenge 默认有效期 ≤120s 且服务端消费一次后作废（防重放）。
- 私钥只存本机 0600（目录 0700），**绝不写日志、绝不进 pairing URL、绝不作为 RPC 参数传出**。

### 8.2 Web HTTP 路由（`REMOTE_WEB_ROUTES` 单点定义于 `M5-SEC-02`）
| 键 | 方法 + 路径 | 所需 scope | 说明 |
| --- | --- | --- | --- |
| `exchange` | `POST /api/v1/session/exchange` | 无（用一次性 invite token） | body `{ token }`；原子消费 invite；返回 HttpOnly Cookie + JSON `{ principalId, scopes, csrfToken }` |
| `gates` | `GET /api/v1/gates` | `gate:read` | 列出可见 open gates |
| `gateResolve` | `POST /api/v1/gates/:id/resolve` | `gate:resolve` | 必填 `X-CSRF-Token` 与 `Idempotency-Key` header；body `{ choice, note?, expectedRevision? }`；**actorPrincipalId 只取 session** |
| `tasks` | `GET /api/v1/tasks` | `task:read` | 任务摘要列表 |
| `taskCreate` | `POST /api/v1/tasks` | `task:submit` | 提交任务（服务端硬 cap 预算上限） |
| `taskEvidence` | `GET /api/v1/tasks/:id/evidence` | `task:read` | 证据元数据与受控访问路径 |
| `events` | `GET /api/v1/events` | `task:read` | SSE 流，支持 `Last-Event-ID`/cursor 续传与 15s keepalive |

- 安全头与 cookie：`Set-Cookie: wb_session=<token>; HttpOnly; Path=/; SameSite=Strict`（HTTPS 加 `Secure`；仅显式 `allowInsecureLoopbackCookie` 且 Host 为 loopback 时本地测试可省略 Secure）；所有非 GET/HEAD `/api/v1/*` 校验 `X-CSRF-Token`（DB 存 hash）与 `Origin`（存在时必须同源或等于 `publicOrigin`）；不盲目信任 `X-Forwarded-For`。
- 前端 pairing 链接：`https://<host>/#t=<inviteToken>`（token 在 URL **fragment** 而非 query——浏览器不会把 fragment 发给服务器或放进 Referer）；`main.js` 启动第一件事读出 token 后立刻 `history.replaceState(null, '', location.pathname + location.search)` 抹掉地址栏 fragment，再 POST exchange。
- `clients/web/src/api.js` 的 `WEB_API_ROUTES` 字面量必须与 `REMOTE_WEB_ROUTES` 路径字符串**逐字一致**（Node 测试静态断言集合相等）。

### 8.3 远程 Runner 与放置/租约不变量
- **出站连接**：Runner 只发起出站 WSS 连接（穿越 NAT，不开公网入站端口），TLS 证书校验必须开启（测试自签 CA 显式传 `ca`，严禁 `rejectUnauthorized:false` 或 `NODE_TLS_REJECT_UNAUTHORIZED=0`）。
- **幂等执行**：Runner 本地 `runner_command_receipts` 对 `commandId` 去重；同 id 同 payload hash 已完成直接回缓存结果，同 id 不同 hash 抛 `IDEMPOTENCY_CONFLICT`；fencingToken 小于已见最大值返回 `STALE_GENERATION`（重启后 fence 状态仍持久有效）。
- **游标同步**：重连携带 `{ epoch, seq }` cursor；epoch 不匹配或游标早于服务端保留水位 → `snapshot_required` + 新快照；客户端按 seq 去重（`<= lastAppliedSeq` 丢弃，跳号触发 gap fill）。
- **放置安全**：`PlacementRequirement.allowLocalFallback` **默认 `false`**；远端指定平台（如 `ios` + `darwin`）无可用 Runner 时排队或明确报错，**绝不静默回退到本机执行**。`quarantined`/`draining`/`offline`/`reconciling` 状态 Runner 不被分配新任务。
- **quarantine 非破坏原则**：设备/Runner 失联进入 quarantine 只停止派新任务、把 in-flight 标 `interrupted_unknown`（不盲目重跑同 prompt 导致双跑）；**quarantine 动作集合不包含 kill 远端进程或擦除设备**。
- **Auth-gateway 凭证隔离**：Runner 的 omp `models.yml` 只拿到短期 per-binding gateway token，真实上游 API Key 只存在于 gateway 进程内存（`credentialProvider` 注入）；网关转发前剥离客户端 `Authorization`/`x-api-key`/`cookie` 再注入真实凭证，且绝不把真实 key 回显在响应或日志里；硬预算/模型白名单/客户端断开 abort 上游流必须在网关层强制。

---

## 9. 补充冻结契约：多仓工作区（WorkspaceSet）与 TSP TSX 原生面板（2026-12-28 定稿）

### 9.1 多仓与单仓统一工作区契约（对应 `M0-CON-05`、`M0-WSM-02`、`M0-WSM-03`、`M3-WSM-01`）

- **上层只面向 `WorkspaceSet`**：`{ id, workspaceRoot, modeSummary, repos: BoundRepo[], computeSnapshot(), release() }`；单仓是其 `repos.length === 1` 的特例，底层沿用 `M0-WSM-01` worktree 基础能力。每个仓的隔离模式独立为 `BoundRepo.mode ∈ 'worktree' | 'reflink' | 'in-place' | 'pool'`（允许一个多仓工程内 worktree 与 reflink **混合使用**；`pool` 表示仓位于已申领的目录池槽位内，其 `release` 走槽位两阶段回收而非删目录）。
- **相对布局保持硬规则**：多仓 worktree 聚合时，每个仓的隔离目录必须是 `<任务隔离根>/<repo.relPath>`，**`relPath` 与原工程完全一致**，保证跨仓相对路径源码引用（`../kmp-shared`、Podfile `:path`）指向隔离副本而不串回用户主目录。`relPath` 禁绝对路径与 `..`（DB `UNIQUE(workspace_set_id, rel_path)` 兜底）。
- **分支与基线**：worktree 初始 `git worktree add --detach <dir> <baseSha>`；仅在有提交时建 `wb/<taskSlug>` 分支。`includeBaselineChanges`（默认 true）通过只读导出 `git diff --binary HEAD`（含 staged+unstaged）+ 非忽略 untracked 文件在任务创建时刻**冻结叠加**到隔离副本（超大小阈值文件记入 skipped 清单）；冻结后用户原目录后续改动不影响任务，任务改动不污染原目录。
- **`.git` 指针安全红线（CoW 快照专用）**：`reflink-snapshot`（macOS `cp -Rc` / Linux `cp -a --reflink=auto`）只允许复制 `.git` 为**目录**的普通独立 clone；若 `.git` 是含 `gitdir: ...` 的指针文件（外部 worktree/submodule 链接），**禁止裸 `cp` 导致两个目录共用外部 gitdir/index**——必须回退到为该仓建独立 `git worktree` 或显式重建独立 gitdir。非 CoW 文件系统超过默认 8GB 阈值默认拒绝复制。
- **临时 index 算 treeHash**：计算 per-repo `treeHash` 一律使用环境变量 `GIT_INDEX_FILE=<临时文件>`（`read-tree` + `add -A` + `write-tree` 后删临时文件），**绝不修改仓内真实 `.git/index`**（测试断言字节不变）。
- **多仓代码指纹与 Evidence stale 粒度**：`compositeHash = sha256(按 repoId 排序拼接 "<repoId>\\0<treeHash>\\n")`；`EvidenceScope` 支持 `{ kind: "composite" }`（跨仓联调证据，任一相关仓变即 stale）与 `{ kind: "repos", repoIds: [...] }`（单仓内部测试证据只在该仓 `perRepo` hash 变化时 stale）。
- **原地逃生门 `in-place-locked`**：仅在 `.workbench.yml` 显式配置时启用；通过 `LeaseCoordinator`（`M0-LPB-01`）写 `resource_leases`（`kind='in-place'`、`canonical_path=realpath`）获取独占租约（占用中或路径重叠时报 `WORKTREE_BUSY`），**与目录池槽位共享同一套 realpath 祖先重叠互斥**；启动前创建 `refs/workbench/backup/<task>/<ts>` 备份 ref、`git bundle` 与 CAS patch。**全工作台代码禁止 `git reset --hard`、`git clean`（任何形式）、`git checkout -- .` 丢弃用户文件**。
- **探测只读**：`RepoInventory` 识别 `single-git / multi-git / submodules / repo-manifest / plain`；不跟随 symlink 逃逸 rootDir；`.repo` manifest XML 只读解析 `<project>`，绝不执行 `repo sync`。

### 9.2 `ChangeSet` 跨仓交付契约（对应 `M4-CHS-01`）

- 每个 ChangeSet 有统一 `branchSlug`（各仓任务分支同名 `wb/<branchSlug>`）；**只为 `hasChanges === true` 的仓**生成 commit、安全 push 并调用既有 `ForgeProvider.createOrUpdateDraftMr` 幂等创建/更新 Draft MR（`changeset_mrs` 上 `UNIQUE(changeset_id, repo_id)` 防重）。
- **多 MR 链接矩阵**：在每个 MR 描述内以隐藏 HTML marker `<!-- wb-changeset:<changesetId> -->` 段维护关联 MR 链接、各仓 head 短 sha、CI 状态与拓扑建议合并顺序（原位替换 marker 段，保留用户正文，绝不刷屏追加第二条）。**绝不自动 merge 任何 MR**。
- **聚合 CI 与定向自修**：每个 MR 按其精确 `headSha` 跟踪 pipeline（远端 `sha` 变了则旧 pipeline `superseded`）；`all_green` 要求所有 MR 最新 `headSha` 全绿。某仓代码失败时修复在共享的多仓 `WorkspaceSet` 内进行，但只给该失败仓新 commit/push（未变已绿仓不重新 push、其绿 pipeline 保持有效不重跑）；代码自修硬上限 ≤3 轮，infra 失败只 retry 指定 job 不计代码修复轮数。

### 9.3 TSP TSX 原生面板契约（对应 `M2-TSP-01`、`M2-TSP-02`、`M2-TSP-03`）

- 官方包：`@stencil-hq/tern` 固定 **`"1.0.6"`**（npm latest 已核实、与 Tern 1.0.6 对齐，零运行时依赖）；在 `packages/tsp-panes/tsconfig.json` 内配 `"jsx": "react-jsx", "jsxImportSource": "@stencil-hq/tern"`（不改根 `tsconfig.base.json`）。TS 调用真实 SDK 前必须只读核对安装包 `dist/*.d.ts` 的真实 `OpenOptions`/`Session`/`props` 类型签名。
- `startTspPane` 在 `connect()` 返回 `null`（非 Tern 环境）时返回 `null` 由调用方文本降级，不抛未捕获异常；捕获重复 key `ViewError` 走错误回调。视图遵循 `design.md`：head row + 至多 4 格 `<stats>` + underline `<tabs>` + 单视图全宽 `<table>`（恰好 1 个 grow 列、数字列 `align:'end'` 与 `mono`、`priority` 合理）+ 选中对象 `card` + dock key legend；四态（loading `<skeleton>` / empty `<empty>` / error / success）齐全；不写自定义外观 CSS。
- 进程入口：`wb pane open --kind mission|cockpit|changeset`（`apps/wb/src/commands/pane.ts` 自动发现）与 Luau 模块 `clients/tern-plugin/window/open-cockpit.luau`（由 `M2-PLG-05` 在 `window.luau` 中接入注册，走 `tern new tab`/`tern split` 安全 argv 数组，禁止 shell 拼接）。

---

## 10. 补充冻结契约：目录池（DirectoryPool）、`ftc` 多仓工作区与统一并行互斥（2026-12-28 定稿）

> 完整论证、`ftc` 源码行号证据、配置示例、时序与恢复步骤见专篇 [`../../architecture/directory-pool-and-parallel-mutex.md`](../../architecture/directory-pool-and-parallel-mutex.md)。本节为**强制冻结契约**，对应任务：`M0-CON-05`（扩展）、`M0-WSM-02`（扩展）、`M0-CON-06`、`M0-LPB-01`、`M1-LPB-01`、`M1-LPB-02`、`M3-WSM-01`（修正扩展）、`M3-LPB-01`。

### 10.1 策略枚举与 Project 路由

- `WorkspaceIsolationPolicy = 'auto' | 'worktree' | 'multi-worktree' | 'ftc-worktree' | 'directory-pool' | 'reflink-snapshot' | 'in-place-locked'`（在 `M0-CON-05` `workspace.ts` 唯一定义）；`RepoIsolationMode = 'worktree' | 'reflink' | 'in-place' | 'pool'`。
- **上层只面向 `WorkspaceSet`**：目录池申领成功后由 `PoolWorkspaceProvider`（`packages/workspace/src/pool/pool-workspace-provider.ts`）产出标准 `WorkspaceSet`，其中 `workspaceRoot = slot.canonicalPath`、各仓 `BoundRepo.mode = 'pool'`、`computeSnapshot()` 复用临时 `GIT_INDEX_FILE` 算法产出 `perRepo` 与 `compositeHash`；其 `release()` 映射到目录池两阶段释放（**绝不物理删除槽位目录**）。
- `provider-router.ts`（归 `M3-WSM-01`）保持**纯函数路由**，对 `directory-pool` / `ftc-worktree` 只返回判别计划 `{ strategy: 'directory-pool', poolSelector }` / `{ strategy: 'ftc-worktree' }`，**不在纯函数内 import 池/ftc 执行实现**。显式指定策略的前置条件不满足（如池内 0 个已 admit 槽位）→ 明确报错或排队，**禁止静默降级 `in-place-locked` 去改用户原目录**。

### 10.2 目录池准入与槽位状态机

- 状态枚举（`PoolSlotState`，DB CHECK 同步）：`'admission_pending' | 'available' | 'reserved' | 'active' | 'releasing' | 'quarantined' | 'disabled'`。
- **导入默认不准入**：`importPool` / `wb pool import` 落库一律 `state='admission_pending', enabled=0`；`PoolSelector.ownership` 默认 `'dedicated'`——**只有 `state='available' AND enabled=1 AND drain_after_release=0` 且 ownership 满足 selector 的槽位可申领**（`borrowed` 槽位必须显式 `ownership: 'borrowed' | 'any'` 才进入候选）。任何情况下池耗尽只返回 `WORKTREE_BUSY` + `reasonCode: 'pool_exhausted'`（或按 `maxWaitMs` 有界排队），**绝不回退去抢未准入/`borrowed` 用户目录**。
- 物理槽位约束：`canonical_path = fs.realpathSync.native` 全局唯一；同池任意两槽位 `canonical_path` 互不包含（组件边界判断）；槽位向上祖先目录不得存在 `.futuclient-root`（否则报 `foreign_workspace_root_ancestor`）；`.futuclient-root` 本身必须 `lstat` 普通文件非 symlink。
- 状态转换原子性：`available → reserved` 用条件 UPDATE CAS（`WHERE id=? AND state='available' AND enabled=1 AND drain_after_release=0` 影响行数=1）并在同事务 `fencing_generation += 1`、写 `reserved`；随后的子进程准备（`ftc switch`/脚本）**必须在 DB 写事务外执行**，成功后置 `active` 并写 `current_lease_id`。

### 10.3 两阶段释放与原子提交不变量

- `release` 第一步在 `BEGIN IMMEDIATE` 事务内把槽位转 `'releasing'`、`resource_leases.state = 'releasing'`（保持 `released_at IS NULL`），**不释放宿主锁**——清理全程任何并发 acquire 在 DB 候选查询、部分唯一索引和宿主锁三层都拿不到该槽位。
- **归还可用（或 drain 归还停用）必须是单个事务原子完成**：健康门禁全过后，在同一个 `BEGIN IMMEDIATE` 事务内同时更新 `pool_slots`（`state = drainAfterRelease ? 'disabled' : 'available'`，对应 `enabled`、`drain_after_release=0`、`current_lease_id=NULL`）与 `resource_leases`（`state='released', released_at=now`）；提交之后才释放宿主锁。
- `drain`（用户收回目录自用）：对 `active` 槽位只置 `drain_after_release=1`（`enabled` 保持 1 直到释放事务，但 `drain_after_release=0` 条件已保证新任务不再申领它），不中断正在运行的任务；释放后直接归 `disabled` 而不回 `available`。
- **`quarantined` 永不自动回 `available`**：`reconcileOnStartup`（守护进程重启恢复）对非 `available` 状态遗留槽位**绝不直接清空置 `available`**——先核对原持有进程是否存活（存活则不抢），已死则重走“备份 → 精准还原 → 健康门禁”，任何一步失败落 `quarantined`（`enabled=0`）。`pool.reconcile` 只有重跑备份+还原+健康门禁全过才可回 `available`；`retain` 清理策略归宿 `disabled` 而非 `available`。

### 10.4 `LeaseCoordinator` 四层互斥硬契约（`M0-LPB-01`）

- **L1 主库 `resource_leases`**：多资源 `acquire` 在单个 `BEGIN IMMEDIATE` 同步事务内 all-or-nothing 插入（事务内只做 SQL，禁止子进程/网络/`await`）；依赖 `resource_leases_active_key_unique`（`WHERE released_at IS NULL`）保证同 `resource_key` 最多一条活跃租约；`fencing_token` 按 `resource_key` 取 `MAX+1` 单调递增；`assertValid()` 在清理/还原前核对未释放且 token 一致，不符抛 `STALE_GENERATION`（`reasonCode: fencing_token_mismatch`）。**TTL 过期绝不直接抢断活进程租约**。
- **L2 宿主锁库（`host-lock.ts`）**：`<hostLockDir>/<sha256(resourceKey)>.sqlite`（`hostLockDir` 默认 `~/.workbench/host-locks` 0700，必须本机文件系统禁 NFS/SMB），连接设 `PRAGMA busy_timeout = 0` 后执行 `BEGIN IMMEDIATE` 并**持有事务与连接到租约结束**；任一锁遇 `SQLITE_BUSY` 立即逆序 `ROLLBACK` 释放已抢到的全部锁，不在事件循环 sleep 自旋（配合调用方外部有界排队重试）。
  - 加锁顺序：先把本次全部 `requests` 按 `resourceKey` 字典序排序去重 → 按序非阻塞抢宿主锁 → 全拿到后再进主库事务写租约。释放顺序：主库事务标 `released` 提交 → 释放宿主锁。
  - **锁库文件终身保留绝不 unlink**（进程退出由 OS 释放 fcntl 锁，无陈旧锁问题；unlink 会让两个进程锁不同 inode 导致互斥失效）。
- **L3 `realpath` 祖先重叠互斥**：`canonicalRealpath` 一律 `fs.realpathSync.native`（不存在即抛 `INVALID_INPUT`，不 fallback 字符串拼接）。包含/重叠判定必须用 `path.relative(parent, child)` 且满足 `rel === '' || (rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel))` 的**路径分量边界**比较（`/Git/FutuClient1` 与 `/Git/FutuClient10` 不互斥）。在主库 `BEGIN IMMEDIATE` 事务内对所有 `released_at IS NULL AND canonical_path IS NOT NULL` 的 `dir-slot | project-root | in-place` 租约做两两 `pathsOverlap` 检查；`in-place-locked`（`M3-WSM-01`）**必须使用本接口**，禁止写 `worktrees` 表不存在的 `mode`/`released_at` 列。`git worktree add/remove` 等共享 `.git` common dir 元数据写须外加短时 `git-common-meta` 租约（命令完成即放）。
- **L4 进程/编译/设备/`ftc` 全局状态**：
  - 清理只停 `managed_processes` 与 `lease.meta` 记录的本租约进程/PGID，杀前核对 `process_start_token`（PID 复用防护），先 SIGTERM 宽限后 SIGKILL；**禁 `pkill`/`killall`/按端口杀进程**。
  - 重型编译经 `build-permit` 信号量（`resource_key = 'build-permit:heavy:' + i`，`i ∈ [0, N)`，N 默认 2）非阻塞试槽占位；模拟器设备经既有 `DeviceBroker`（`device_leases`）租约，只用 `ownedByWorkbench` 设备。
  - 跨资源固定获取顺序：**池槽位/`dir-slot` 租约 → `build-permit` → `DeviceBroker` 设备租约**；释放严格逆序，中途异常已拿资源 `finally` 全部释放不泄漏。

### 10.5 `ftc` 原生机制与脚本引导红线（`M1-LPB-02`）

- **env / spawn 硬约束**：`cwd = 工作区 canonical 根`，`env.FTC_WORKSPACE_ROOT = 同一路径`（防向上找错根）；默认**删除 `FTC_CLI_ROOT`** 用工作区自带 `cli/`；`env.FTC_PLAIN = "1"` 且 `stdio: ['ignore','pipe','pipe']`（stdin 非 TTY）；**绝不设 `CI=true`**（`repository_cache.py` 见 CI 非空会禁用 `~/.ftc/repositories` 克隆缓存）；`GIT_TERMINAL_PROMPT = "0"`；`FTC_AGENT_SESSION_ROOT = <stateDir>/ftc-sessions/<slotId>`。所有子进程 `shell: false`、argv 数组、超时 + 输出字节上限。
- **wrapper 参数黑名单**（spawn 前拒绝，抛 `POLICY_DENIED` + `forbidden_ftc_flag`）：`-W`/`--worktree`（含 `=` 形式）、`--last-worktree`、`-S`/`--sandbox`（含 `=` 形式）、`--lab`（含 `=` 形式）、已移除的 `-A`/`--agent`；`-L`/`--cli-latest` 默认禁用（显式授权须先持 `ftc-cli-latest` 租约）。
- **锁文件与 `auto_stash`**：**绝不删除 `.ftc/locks/*.lock`**（它们是长期保留 inode 的 `fcntl.flock` 文件，删除即产生两把并发锁；注意与 `.git/index.lock` 存在性锁区分）。运行生命周期命令前只读检查 `<slot>/.ftc/auto_stash`：存在未恢复记录默认抛 `INFRA_ERROR` + `pending_auto_stash` 并转 `quarantined` 挂 Gate，绝不静默丢弃或让命令卡进交互 `p.select`。
- **操作授权矩阵**：
  - 切已有分支优先 `switch`（恢复登记范围参数以运行时 `ftc switch --help` 实测为准，`--all` 须 help 确认存在才传），**执行前必须完成 `git bundle` 备份**（稳定版切换可能移动分支指针，stash 保不住未推送 commit）；执行后核验各子仓分支与模块范围而非只看根仓。
  - `add` 默认会发布 `config/branch` → 未显式授权 `allowRemoteConfigPublish`（或确认 local-only 参数）抛 `remote_publish_unauthorized`；**严禁把 `create` 当补模块命令**。
  - `create` 定义完整范围且默认建远端分支+发布分支配置 → 仅用于显式授权的新需求分支；`local-only` 时仅当运行时 help 确认支持才加 `--no-push`，不支持则拒绝执行，绝不带远端副作用硬跑。
  - `merge` 不自动 `--force` 丢 `config/branch` 本地提交；冲突保留现场开 Gate，`merge --continue` 按原范围恢复。`ftc push` **永不自动执行**（只能由用户显式发布 Gate 触发；自动代码交付走 ChangeSet 只为 `hasChanges` 仓推 `wb/*` 分支建 Draft MR，不自动 merge）。
  - `~/.ftc/settings.yaml` 等用户级个人偏好默认禁止在池任务中写（抛 `ftc_personal_config_write_denied`），确需写须持 `ftc-user-config` 全局租约并备份恢复原值；`~/.ftc/repositories` 与 `projects/registry.json` 交给 `ftc` 原生 flock 自管，代码不手改。
  - 具体 flag 一律经 `ftc-help-cache.ts` 读取当前 `--help` 探测确认后再拼 argv，不盲传未核实参数。

### 10.6 零破坏备份还原与脚本沙箱红线（`M1-LPB-01` / `M1-LPB-02`）

- **槽内 `gitCommonDir` 红线**：槽内每个 git 仓 `git rev-parse --git-common-dir` realpath 必须位于槽 `canonical_path` 内；若为指向槽外仓库的 worktree gitdir 指针，立即拒绝清理并 `quarantined`（`gitdir_outside_slot`），保护外部仓库索引/HEAD。
- **备份先行且可验证**：释放/覆盖性切换前逐仓生成 `git bundle create <tmp> --branches --tags HEAD` 并 `git bundle verify` 通过（保住未推送 `config/branch` commit、本地 `wb/*` 分支与 detached HEAD），连同 `git diff --binary HEAD`、非忽略 untracked 清单与内容归档（超阈值文件记入 `skippedUnarchived`）写入 CAS（`@wb/artifacts`），并**写 `artifact_links` 挂到任务/租约防 CAS GC 误回收**。备份未成功绝不执行还原清理（直接 `quarantined`）。
- **零破坏还原方式**（静态扫描 `M1-LPB-01` src 文件禁含 `reset --hard`、`git clean`、`checkout -- .` 字符串；verify/代码禁递归强删清场）：
  1. 当前存在未归档新增 untracked（含 `skippedUnarchived` 或 staged 重置后新增的未归档文件）→ **不删**，转 `quarantined`（`unarchived_untracked`）。
  2. tracked 恢复只针对相对 baseline 有差异且已备份的路径清单，用 `git restore --source=<baselineCommit> --worktree --pathspec-from-file=- --pathspec-file-nul`（stdin NUL 分隔路径，或经临时 index 校验后的 `checkout-index --stdin -z` 等价实现）逐路径恢复，不全仓强覆盖。
  3. 只 unlink `archived=true` 且当前内容 sha256 与归档记录一致的非目录文件（`lstat` 检查、父目录 realpath 在仓内），空目录仅非递归 `rmdirSync`（`ENOTEMPTY` 即停）。**保留 `.gitignore` 忽略的 `Pods/`、`build/`、`.gradle/` 等热编译缓存**。
  4. index 对齐用 `git read-tree <baselineCommit>`（执行前确认无活进程持 `.git/index.lock`）；HEAD 用 `git switch --detach <baselineSha>` 回槽位基线；`wb/*` 分支 ref 保留不删（不执行 `git branch -D` 删分支）。
- **健康门禁**：逐仓临时 index 算 treeHash == baseline treeHash + HEAD 符合基线 + 无本租约存活进程（start token 核对）+ 无外部构建锁冲突（`processProbe` seam）+ 无 pending `auto_stash` + 磁盘余量达标，全过才走 §10.3 原子提交。
- **`ScriptBootstrapAdapter`**：脚本路径 realpath 在槽内（绝对路径须在 `allowedExternalScripts` 白名单）+ `sha256` 实时核对（不符抛 `script_sha256_mismatch` 不执行）+ 拒 `sh -c`/`bash -c` 字符串拼接 + `cwd` 组件边界在槽内 + 最小 env 白名单（不整包继承宿主 env）+ `detached` 独立 pgid 并登记 `managed_processes`（pid/pgid/start token）；超时/非零退出/取消 → 核对 start token 后只杀本 pgid，**槽位一律转 `quarantined`（`bootstrap_script_failed`）绝不直接还池**；退出码 0 后还须核验 `.futuclient-root` 与子仓 git 有效且 `gitCommonDir` 在槽内。

### 10.7 `M3-LPB-01` 控制面与 CLI 文件归属（自动发现，不改中心文件）

- `packages/contracts/src/control/pool.ts`（`M3-LPB-01` 独有）：导出 `poolControlSpecs`，类型为 `ControlMethodSpec` 集合：`pool.list`、`pool.import`、`pool.admit`、`pool.disable`、`pool.drain`、`pool.reconcile`、`pool.inspect`。**不改 `control/registry.ts`**（由路由直接挂载 specs，避免与 `DMN-01` 链争用文件）。
- `apps/workbenchd/src/routes/pool.ts`（`M3-LPB-01` 独有）：必须导出 `export function register(router, ctx): void` 供 `router-loader.ts` 自动发现；内部用 `WeakMap` 惰性复用 `PoolRuntime`（`LeaseCoordinator` + `DirectoryPoolBroker` + `FtcWorkspaceAdapter`），stateDir 取自 `ctx` 已有配置字段并做兼容读取，**不改 `composition.ts`**。
- `apps/wb/src/commands/pool.ts`（`M3-LPB-01` 独有）：导出 `command = { name: 'pool', summary, flags, run }` 供 `bin.ts` 自动发现；二级子命令 `list/import/admit/drain/undrain/disable/quarantine/reconcile/inspect` 在文件内解析；`ctx.json` 为 true 时 stdout 只输出合法 JSON。**不改 `bin.ts` 或任何 `package.json`**（新增 `./pool`、`./control/pool` 等 13 个池/工作区子路径已预声明；此后数据管理扩展再增 4 个 `lifecycle/*` 子路径，全量预声明总数为 **392**，以 `plan/package-exports-contract.json` 为准）。

---

## 11. 补充冻结契约：数据生命周期、Artifact 引用收口与安全 GC、Retention、快照备份与恢复（2026-12-28 定稿）

> 完整设计、证明与恢复矩阵见专篇 [`../../architecture/data-management-and-lifecycle.md`](../../architecture/data-management-and-lifecycle.md)，操作命令与演练清单见 [`../runbooks/data-backup-and-recovery.md`](../runbooks/data-backup-and-recovery.md)。对应任务：`M0-STO-01`、`M0-STO-02`、`M0-ART-01`、`M1-LPB-01`（原地扩展）、`M1-DLC-01`（新增生命周期深模块）。

### 11.1 SQL 结构冻结（001_core.sql，28 张逻辑表已实测）

- `events_fts` 与 `events` 同步：任何插入 `events_fts` 必须显式指定 `rowid = events.seq`（`INSERT INTO events_fts(rowid, event_id, thread_id, body) VALUES (?, ?, ?, ?)`）；删除 `events` 由触发器 `events_fts_ad`（`DELETE FROM events_fts WHERE rowid = old.seq`）自动完成，业务代码**不得手写 UPDATE/DELETE `events_fts`**，也不得让 FTS 自分配独立 rowid。`body` 只写**脱敏后白名单摘要文本**（标题/文本 preview），严禁塞工具原始 stdout 或完整 `payload_json`。
- `artifacts` 含 `keep_until INTEGER`（NULL 默认）：对象级最短保护截止线，`now < keep_until` 时即使 0 条 link 也不回收；合并写入只延长不缩短。
- `artifact_links.sha256` 外键保持 **NO ACTION**（不改为 CASCADE）：这是数据库级最后防线——只要还有任何一行指向该 sha 的 link（包括并发刚插入的 link），`DELETE FROM artifacts` 立即抛 FOREIGN KEY 约束错误，业务不得绕过。
- `pool_backups`：`tier ∈ ('rolling','pinned')` 且 `tier='pinned'` 必须 `keep_until IS NULL`（CHECK 强制）；`backup_kind ∈ ('release','acquire-pre','quarantine','manual')`；`pool_slot_id` 外键 NO ACTION（有备份记录的槽位禁止物理删行）；`task_id` 外键 `ON DELETE SET NULL`（删任务不连带删备份元数据）；`cleaned_at` NULL=大对象仍在，非 NULL=已解 links 并回收大对象、仅留 manifest sha 审计。
- `session_bindings` 含可空 `workspace_set_id`、`pool_slot_id`（均 FK `ON DELETE SET NULL`）与索引。`worktrees` 表冻结定位为“可被会话/checkpoint 引用的目录登记行”（非互斥锁）：目录池 admit 与 in-place 申领时 upsert 对应 `root_path` 行并在同事务同步状态，使 `session_bindings.worktree_id` 与 treeHash/checkpoint 接口在池模式下闭环可用；互斥只认 `resource_leases`。

### 11.2 删除纪律与 SSOT 红线

- **运行期与 retention sweeper 严禁 `DELETE FROM tasks` / `DELETE FROM threads`**：实测 `work_units.task_id`、`workspace_sets.task_id`（连带 `workspace_set_repos`）、`gates.task_id` 对 `tasks` 为 `ON DELETE CASCADE`，物理删任务会抹掉审计历史。内容清除（`purge`）默认走软清理：前置无活跃租约检查 → 单事务删该任务 `events`（触发器自动清 FTS）+ 解对应 `artifact_links` + 清上下文/payload → 改写 `tasks.title/objective` 为占位文本并在 `spec_json` 写入 `purgedAt`（`status` 保持原合法终态枚举值不变）。物理硬删 task 仅限已快照备份并人工二次确认的显式运维场景。
- 已释放历史行清理也只允许显式条件：`resource_leases` 仅删 `released_at IS NOT NULL` 且超 90d 行；`managed_processes` 仅删 `ended_at IS NOT NULL` 且超 30d 行。

### 11.3 Artifact 引用收口与可逆 GC（`M0-ART-01` / `M0-STO-02`）

- **引用收口铁律**：任何业务字段/JSON 里保存了需保留的 CAS sha256，就必须在同一事务写对应 `artifact_links` 行（如 `jobs.stdout_sha256`/`stderr_sha256` 更新同事务写 `('job', job.id)` links；`events` 的 `artifactRefs` 与 `outbox` 的 `artifactRefs` 同事务写 `event`/`outbox` links）。outbox 到达终态时不立即解 link（保留至终态 TTL 清理时同事务解 links 再删行），防止刚完成回执引用的产物被提前回收。
- **`owner_kind` 冻结全集与自动反查映射**：内置 9 个单列主键映射（写 `artifact_links` 必须校验 owner_kind 合法）：`task→tasks(id)`、`work_unit→work_units(id)`、`event→events(event_id)`、`outbox→outbox(id)`、`job→jobs(id)`、`session_binding→session_bindings(id)`、`pool_backup→pool_backups(id)`、`workspace_set→workspace_sets(id)`、`checkpoint→checkpoints(id)`。后续迁移表（如 003 的 `evidence→verification_evidence(id)`）通过 GC 注册映射扩展且**宿主表在 `sqlite_master` 存在时**才纳入自动对账。未注册 owner_kind 或宿主表尚未迁移者在对账时**一律跳过保留，绝不盲删其 links**。
- **`M0-STO-02` 不依赖 `@wb/artifacts`**：`artifact_links` 在 `001_core.sql` 归 storage 所有，`M0-STO-02` 在写 event/outbox 的同一事务内直接用参数化 SQL（owner_kind 固定字面量 `'event'`/`'outbox'`，与上表冻结常量一致）写 links，保持 `M0-STO-02` 与 `M0-ART-01` 可并行、不拉长关键路径。
- **GC 只认 `artifact_links` + `keep_until` + `graceMs`**：默认 `graceMs = 900000`（15 分钟，下限 1 分钟）；禁止在 GC 中 `LIKE '%sha%'` 扫业务 JSON 或依赖 `ref_count`（`workbench-architecture.md` 两处“引用计数”旧文案已统一修正为可达性链接）。孤儿 link 对账用 `NOT EXISTS` 小批短事务只删孤儿 link 行。
- **可逆文件隔离流程（禁止未 COMMIT 先 unlink）**：① 候选查询（无 link 且 `keep_until` 已过/NULL 且 `created_at < now - graceMs`）→ ② 先将文件同卷原子 `rename` 到 `<casRoot>/.gc-trash/<sha>` → ③ 开 `BEGIN IMMEDIATE` 短事务 `DELETE FROM artifacts WHERE sha256=?`：若并发新 link 触发外键 NO ACTION 失败或其他异常 → `ROLLBACK` 并把 trash 文件 **rename 回原路径**（计 restored）；只有 **COMMIT 成功后**才 `unlink` trash 文件 → ④ 启动时 `recoverGcTrash()` 按“DB 有行→rename 还原、DB 无行→unlink trash”自愈（覆盖四格崩溃矩阵，见专篇 §5.4）。CAS 目录 0700、所有文件 0600。
- 池滚动备份默认 `rollingTtlMs = 7d`、每槽位保留最近 `rollingKeepCount = 3` 份，解 links 后标 `pool_backups.cleaned_at` 并保留 manifest sha 审计；`pinned` 备份与 **`quarantined` 槽位的最新一份恢复备份**不被自动清理；`pool.inspect` 必须如实输出 `blobAvailable: cleanedAt === null`（已回收 blob 的备份显示不可直接恢复，不谎称可恢复）。

### 11.4 Retention、连续前缀裁剪与水位（`M1-DLC-01`）

- `DEFAULT_LIFECYCLE_POLICY` 冻结默认值：`outboxDoneTtlMs=7d`、`outboxFailedTtlMs=14d`、`inboxDedupTtlMs=30d`（下限 7d）、`commandReceiptTtlMs=30d`（仅终态且无未完成 outbox）、`hotEventsTtlMs=14d`（仅归档 cutoff 非直删 TTL）、`batchRows=1000`。所有写操作在独立短事务分批执行（无跨 await 事务、无在事务内写 gzip/拷文件）；支持 `dryRun: true` 零写入预览。
- **连续前缀不变量**：热库 `events` 保留的 `seq` 集合恒为连续区间 `[oldestAvailableSeq, maxSeq]`，只删已落盘冷归档的最小 seq 连续前缀，**不留中间空洞**（否则游标 `afterSeq` 在洞之前的订阅者会静默漏事件而不触发 `oldestAvailableSeq` 检查）。`oldest_available_seq` 存 `meta` 键 `'storage.oldest_available_seq'`（初值 1，只增不减）。
- 线程边界保护：非豁免 thread 的 `context_boundary_seq` 之前的上下文事件绝不裁；**仅**当 thread 所属任务已终态、`thread_heads.updated_at` 超 `threadBoundaryIdleMs`（默认 14d）且无活跃 `session_bindings` 时，才在归档 manifest 记录后豁免其阻塞。归档先写 `.jsonl.gz`（gzip sha256 记录到原子发布的 `.manifest.json`）后，在单事务内确认起始游标未变再删 `events`、解 event links、推进 `meta` 游标。`pageEvents` 游标小于 `oldestAvailableSeq - 1` 时抛 `VERSION_CONFLICT` + `reasonCode: 'history_archived'`（M5 直接映射 `snapshot_required`）。
- **容量水位默认值**：`casHighBytes = 20 GiB`、`casLowBytes = 12 GiB`（迟滞回差防抖动）、`warnFreeDiskBytes = 40 GiB`、`minFreeDiskBytes = 20 GiB`；可用空间用 `fs.statfsSync`（`bavail * bsize`）。`critical`（低于 `minFreeDiskBytes`）时拒绝非关键大 artifact 写入并降级摘要（不阻断核心小事件/租约事务）；绝不通过强删活跃/pinned 引用来腾水位。

### 11.5 一致性快照与恢复净化（`M1-DLC-01`）

- **快照绝不用 `cp` 拷活库主文件**：用参数化 `VACUUM INTO ?`（已在 Node 24 实测）导出一致性 DB 到同卷 `.staging-<id>`，打开导出库校验 `integrity_check`/`foreign_key_check` 并导出当时 `artifacts` manifest；拷贝窗口通过 `cas-backup-gc` 租约**只暂停 GC、不暂停业务写入**，manifest 内 CAS 文件以 clonefile（macOS `cp -c`，回退普通复制）拷贝并核对 sha256（默认全量）；写 `snapshot.json` 后原子 rename 为 `snap-<id>` 并原子更新 `latest.json`。代数轮换默认保留最近 `3` 代，且只清理严格在 `outDir` realpath 内、名为 `snap-*` 且含合法 `snapshot.json` 的自建目录。
- **恢复只写全新空目标目录**（非空立即拒绝，绝不原地覆盖活库）：除完整性、CAS sha 与 `schema_migrations`/`min_reader_version` 兼容校验外，必须在**目标副本**单事务内做状态净化：
  - `session_bindings`：所有 `active_writer_key` 置 NULL，非终态 `status` 改 `'restored_needs_reconcile'`；
  - `outbox`：所有 `status='leased'` 重置为 `pending, lease_owner=NULL, lease_expires_at=NULL`；
  - `pool_slots`：所有 `state IN ('reserved','active','releasing')` 改 `state='quarantined', enabled=0`（交 reconcile 恢复，绝不直接回 available）；
  - `resource_leases`：所有 `released_at IS NULL` 行标 `state='released', released_at=now`。

### 11.6 文件归属与分层红线（`M1-DLC-01`）

- `M1-DLC-01` 独有 6 个新文件：`packages/storage/src/lifecycle/{retention,watermarks,backup,restore-verify}.ts`、`packages/storage/test/{lifecycle-retention,backup-restore}.test.ts`。**不改任何 `package.json`、迁移 SQL、`control/registry.ts`、`composition.ts`、`commands/*.ts`**（4 个新模块子路径 `./lifecycle/*` 已在 `plan/package-exports-contract.json` 预声明，全量 392）。后续 `data.*` RPC 与 `wb data` CLI 由对应里程碑 `DMN` 任务按既有自动发现规则挂载。
- **依赖方向红线**：`@wb/storage` 源码不得 import `@wb/workspace` 或 `@wb/artifacts`（pool 滚动保留 SQL 在 storage 内基于 `pool_backups` 表实现，解 links 通过构造函数注入的 `unlinkOwnerInTx` 端口回调由组装层接入）。池专篇 §11.2 任务统计按本轮总账更新为 153。
