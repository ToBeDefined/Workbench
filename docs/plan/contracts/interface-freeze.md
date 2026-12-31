# Workstation 接口与跨任务契约冻结（Interface Freeze）

> **地位**：所有并行任务执行前的共同契约基线。各任务卡 `interfaces` 字段与本文冲突时，**以任务卡 ID 所属流的所有者规则 + 本文全局不变量为准**；发现矛盾不要私自改他人文件，按 `implementation-plan.md` 升级给集成者处理。
> **配套文档**：
> - 主架构：[`../../architecture/workstation-architecture.md`](../../architecture/workstation-architecture.md)
> - UI 与 TSP 原生界面设计：[`../../architecture/ui-stack-and-tsp.md`](../../architecture/ui-stack-and-tsp.md)
> - 执行手册：[`../implementation-plan.md`](../implementation-plan.md)
> - 本地验证 runbook：[`../runbooks/local-verification-and-spikes.md`](../runbooks/local-verification-and-spikes.md)

---

## 1. Monorepo、包命名、exports 与分层依赖契约

### 1.1 Workspace 与工具链
- Node **`>=24.0.0`**（开发基准 Node 24.19，内置 `node:sqlite` 可直接用），包管理 **pnpm**（单一根 `pnpm-lock.yaml`），语言 TypeScript（`strict`, `module: "NodeNext"`, `target: "ES2023"`, `verbatimModuleSyntax: true`, `exactOptionalPropertyTypes: true`）。根 `package.json` 保持 `"type": "module"`。
- `pnpm-workspace.yaml` 的 `packages` 必须包含三项：`packages/*`、`apps/*`、`clients/*`（`M0-ENG-01` 负责；缺 `clients/*` 会导致 `@workstation/tern-plugin` 不被识别为 workspace 包）。
- 日常开发运行方式：源码运行 `tsx` / `vitest`（通过 `exports` 的 `source` 条件直接读 `.ts`，免先 `tsc` 编译全仓），生产入口 `node dist/...`。
- **锁文件纪律**：`pnpm-lock.yaml` 不属于任何任务 `files`；任务 worktree 内禁止把 `pnpm-lock.yaml` 的冲突 diff 提交进 merge（详见 `implementation-plan.md` §4.3）。

### 1.2 `package.json` `exports` 规范（无巨型 barrel）
每个 `@workstation/*` 包（由该包脚手架任务在 `package.json` 中一次性预声明公共子路径）：
```json
{
  "name": "@workstation/example",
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
- **禁止维护巨型 `src/index.ts` barrel** 把所有模块揉在一起导出（避免并行修改同一文件 + 循环依赖 + tree-shaking 失效）；按领域子路径导出（如 `@workstation/contracts/task`、`@workstation/workspace/tree`）。
- 跨包 import **只能 import 对方 `exports` 声明的公共子路径**，禁止深链 `@workstation/xxx/src/internal/foo.ts`。
- **`package.json` 修改权与预声明 `exports`（关键并行保障）**：
  - 普通并行特性任务**绝不修改任何 `package.json` / `tsconfig.json`**（只往 `src/` 写自己 `files` 声明的新文件）。
  - 允许改某包 `package.json` 的只有：① 该包的**脚手架创建任务**；② 对该 `package.json` 拥有明确 `files` 所有权的 **`DMN` 组合根链任务**（如 `apps/workstationd/package.json` 归 `M0-DMN-01`→…→`M5-DMN-01` 有序链，用于追加 workspace `dependencies` 字段，追加时不得删改既有 `exports`）；③ `M5-PRO-01` 给 `packages/protocol/package.json` 加 `ws`（依赖 `M0-PRO-01` 有序）。
  - **预声明子路径数据源：`plan/package-exports-contract.json`**（已生成并随计划入库，从全部 154 个任务的显式 `files` 静态提取了 **37 个包的 419 个**非 test 公共子路径（全部包目录均以精确文件声明所有权、零 `/**` 包目录特例），含 `.ts` 与 `.tsx`——包含后续里程碑才创建的 `control/session.ts`、`forge.ts`、`wss-server.ts`、`mission-pane.tsx` 等）。`new-package.mjs` 创建包时自动把该包全部预声明子路径写进 `exports`（`./<sub>` → `{ types:'./dist/<sub>.d.ts', source:'./src/<sub>.ts', default:'./dist/<sub>.js' }`；`.tsx` 源文件对应 `./src/<sub>.tsx` 与 `./dist/<sub>.js` 同理映射，由 `sync-package-exports.mjs` 按实际后缀生成）。
  - 这样既保证 `exports` 是**显式子路径清单（无通配暴露私有实现）**，又保证未来才实现的文件从 scaffold 完成那一刻起就具备合法 exports——后续同包任务只创建对应文件，**永不改 `package.json` 加 exports**。需要手动核对或修复时由 scaffold/`DMN` 任务（仅对 `files` 里拥有的那个包）运行 `node scripts/sync-package-exports.mjs --only <pkgDir>`（只改该包 `package.json` 的 `exports` 字段）；`node scripts/sync-package-exports.mjs --check` 校验当前已存在的包全部符合契约。
  - **禁止用包级 `/**` 目录所有权绕过 `package.json`/`exports` 预声明**（历史 8 个 `/**` 包已全部展开为精确 `package.json`、`tsconfig.json` 与 `src` 文件清单，由 `scripts/plan/audit-architecture.mjs` 强制检查每个含 TS 源码的目录都有显式 `package.json`/`tsconfig.json` 归属）。各包 `package.json` 的 `name` 与目录映射以 `plan/package-layers.json` 为准（例如 `packages/web-remote` 包名 `@workstation/web-remote`、公共入口 `@workstation/web-remote/server`；`packages/web-server` 包名 `@workstation/web-server`、导出 `./server`/`./routes`/`./auth` 供 M5 复用；`clients/web` 包名为 **`@workstation/web-client`**、`private: true` 纯静态浏览器 JS 不产生 Node 子路径 exports）。
  - 若计划外新增了需要被**其他包** import 的新文件：先由主控集成者把子路径加进 `plan/package-exports-contract.json` 并由合法持有该 `package.json` 的任务同步 `exports`；**同包内部**文件互相 import 不需要走 `exports`，直接用相对路径 `./sub.js` 即可。

- **`source` 条件解析与相对 import 后缀（防 `dist` 未编译报错）**：
  - `tsconfig.base.json` 配 `"customConditions": ["source"]`；根 `vitest.config.ts` 配 `resolve: { conditions: ['source'] }`（均由 `M0-ENG-01` 建立，两个配置缺一不可：否则 `tsc` 或 `vitest` 会走 `default` 指向 `./dist/*.js`，在未提前 build 的干净 worktree 里报模块不存在）。
  - 包内部相对 import 统一写 **`.js` 后缀**（如 `src/a.ts` 中 `import { x } from './b.js'` 指向 `src/b.ts`），符合 `module: "NodeNext"` ESM 规则，`tsc` 编译到 `dist` 后 Node 无需重写路径直接运行。
  - `apps/workstationd` 与 `apps/workstation` 的 `src/commands/*`、`src/routes/*` 走目录自动发现，未放进 `exports` contract（外部不要跨包深链 commands/routes；入口导出文件如 `composition.ts`、`run-service.ts` 已在 contract 内）。

### 1.3 分层依赖红线（`scripts/check-import-boundaries.mjs` 检查）
- `packages/contracts`：**零内部 `@workstation/*` 依赖**（只允许 `zod` 与 Node 纯类型/内置模块；绝不 import `@workstation/protocol` 或 `@workstation/storage`）。
- `packages/kernel`、`packages/policy`：只依赖 `@workstation/contracts` 与纯工具，不 import runtime/IO/子进程模块（TaskKernel 纯函数、零 I/O）。
- `packages/runtime-*` / `packages/orchestration` / `packages/workflow`：不 import `apps/*`；不反向依赖 `apps/workstationd`。
- **跨包并行解耦用结构化 Port（依赖倒置 DIP）**：功能模块 A 需要功能模块 B 的能力但 B 尚未合入（或不希望声明硬包依赖）时，在 A 自己的文件里定义最小结构化接口（如 `GateServicePort`、`TreeHasher`、`ArtifactTransferPort`、`EventLogReader`），构造函数注入；只有该里程碑的 **`DMN` 组合根任务**在 `apps/workstationd` 里 import 两边具体实现并装配。
- 任何 `packages/*` 与 `clients/*` **禁止 import `apps/*` 内部源码**。`clients/web` 浏览器代码连 Node 内置模块也不能在运行路径 import（纯浏览器 `.js` ESM）。
- **逐包精确层归属唯一数据源：`plan/package-layers.json`**（39 个包/客户端目录 → `npmName`/`layer`/`allowedDependencies` 显式白名单，已验证图无环；供 `scripts/lib/package-map.mjs` 直接读取生成规则，禁止在脚本里另写一套硬编码）：`@workstation/contracts` 零内部依赖；`@workstation/kernel`/`@workstation/policy` 仅依赖 `@workstation/contracts`；**`@workstation/storage` 仅依赖 `@workstation/contracts`**（不依赖 `workspace`/`artifacts`）；`@workstation/artifacts` 仅依赖 `@workstation/contracts`；`@workstation/testkit` 标 `testOnly: true` **只能被测试文件（`test/` 或 `*.test.ts`）import**，生产 `src` 引用即违规；`apps/*` 组合根可 import 内部 `@workstation/*` 公共子路径（不得 import `clients/*` 或其他 `apps/*`）；`clients/web` 浏览器运行时零 `@wb` import（路径一致性由静态对齐测试保证）。`node scripts/plan/audit-architecture.mjs` 在计划期检查映射/预声明/归属并在代码实现后自动扫描 `src/**/*.ts` import 白名单。

### 1.4 已分配的核心包名
- `@workstation/contracts`、`@workstation/protocol`、`@workstation/storage`、`@workstation/kernel`、`@workstation/policy`、`@workstation/artifacts`、`@workstation/workspace`、`@workstation/context`、`@workstation/orchestration`、`@workstation/workflow`、`@workstation/devices`、`@workstation/ui-driver`、`@workstation/forge-gitlab` 等（以各任务 `packages` 字段为准）。
- 应用与客户端：`@workstation/workstationd`（`apps/workstationd`）、`@workstation/workstation`（`apps/workstation`）、`@workstation/workstation-runner`（`apps/workstation-runner`）、`@workstation/tern-plugin`（`clients/tern-plugin`）、`@workstation/runner-remote`（`packages/runner-remote`）、`@workstation/web-remote`（`packages/web-remote`）、`@workstation/web-client`（`clients/web`）、`@workstation/tsp-panes`（`packages/tsp-panes`，官方 `@stencil-hq/tern` TSX 原生面板包）；浏览器端包名统一为 **`@workstation/web-client`**（`clients/web`，不再使用旧的无 `@wb` 前缀别名）。全量 39 个包目录映射见 `plan/package-layers.json`（`M0-ENG-01.files` 已包含）。

---

## 2. SQL 迁移文件唯一负责人与数据库不变量

### 2.1 迁移文件分配表（文件名数字序 = `schema_migrations.version`）
| 迁移文件 | version | 唯一负责创建/写入该文件的任务 | 包含的表 / 对象 |
| --- | ---: | --- | --- |
| `packages/storage/migrations/001_core.sql` | 1 | 计划已预置并通过 `node:sqlite` 实测；`M0-STO-01` 集成校验（禁止改名/重排既有列语义） | **28 张逻辑表/虚拟表**（不含 FTS5 自动创建的 5 张 shadow 表）：`schema_migrations`, `meta`, `command_receipts`, `tasks`, `threads`, `events`, `events_fts` (FTS5), `thread_heads`, `work_units`, `outbox`, `inbox_dedup`, `artifacts`（含 `keep_until` 列）, `artifact_links`, `worktrees`, `checkpoints`, `session_bindings`（含 `workspace_set_id`/`pool_slot_id` 可空外键）, `prompt_deliveries`, `gates`, `jobs`, `managed_processes`，多仓扩展 4 张 `workspace_sets`, `workspace_set_repos`, `changesets`, `changeset_mrs`，以及目录池/互斥/备份扩展 4 张：**`directory_pools`, `pool_slots`, `resource_leases`, `pool_backups`**；另含触发器 **`events_fts_ad`**（`AFTER DELETE ON events` 按 `rowid=old.seq` 同步删除 FTS） |
| `packages/storage/migrations/002_context.sql` | 2 | **`M1-CTX-01`** | `context_blocks`（UNIQUE(thread_id, kind, version)）、`adr_records`、`hypothesis_records`、`artifact_annotations` 等 Context 域表 |
| `packages/storage/migrations/003_workflow_verification.sql` | 3 | **`M3-STO-01`**（**独占 M3 全部新增主库 DDL**，其他 M3 任务不得自行新建迁移文件改主库表结构） | `devices`、`device_leases`（含 `fencing_token`、`owned_by_workstation_snapshot`，部分唯一索引保证同设备最多一条 active/releasing 租约）、`verification_evidence`、`review_findings`（UNIQUE(task_id, dedupe_key)）、`workflow_runs`、`workflow_node_attempts`、`workflow_timers`、`workflow_outputs` |
| `packages/storage/migrations/004_forge.sql` | 4 | **`M4-GLB-02`** | `forge_cache(kind, cache_key, head_sha, payload_json, fetched_at, expires_at, PK(kind, cache_key))` 及 M4 域缓存表 |
| `packages/storage/migrations/005_remote.sql` | 5 | **计划已预置并通过 `node:sqlite` 实测**；**`M5-SEC-02`** 负责集成 `runMigrations` 账本校验与 `migration-005.test.ts`（11 张表结构不改；后续业务任务只写 DML 不改 DDL） | 共 **11 张表**：`principals`、`pairing_invites`、`remote_sessions`、`ws_tickets`、`dpop_replay_proofs`、`webauthn_credentials`、`remote_resource_owners`、`remote_object_grants`、`remote_runners`（status 含 `online/draining/quarantined/offline/reconciling`）、`remote_audit_log`（含 `prev_hash`/`entry_hash` 哈希链列）、`distributed_leases`（供 `M5-SCH-02` 读写）。无 FK 指向 006+ 表，`principals`/`remote_sessions` FK 为 `NO ACTION` 禁止物理删（只能 `revoked_at` 软撤销）；详见 §13.2 |

### 2.2 迁移与 SQL 编写纪律
1. **迁移框架行为**（`M0-STO-01`）：按文件名数字升序；每个迁移在单个 `BEGIN IMMEDIATE ... COMMIT` 同步事务中执行并写入 sha256 checksum；已应用版本 checksum 不符或 `min_reader_version` 高于当前版本 → **拒绝启动且绝不删库**；迁移前后跑 `PRAGMA quick_check`；执行迁移连接 `PRAGMA foreign_keys = ON`。
2. **命名与类型**：表/列 `snake_case`；主键 TEXT（UUIDv7/ULID 等可排序 ID）；时间戳 INTEGER 毫秒；JSON 统一 TEXT 列经 `@workstation/storage` 的 `stringifyJson` 编码，**不直接绑定裸 JS 对象为 SQL 参数**；**无外键指向更晚版本迁移才创建的表**（避免跨里程碑打开低版本子集时报错）。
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
   - `ownedByWorkstation === true` 必须**同时满足**：名称以 `WS-`（iOS 模拟器）或 `ws_`（Android AVD）开头 **且** 存在于本工作台创建的 `devices` 表中。名字像但非本工作台创建的一律 `false`。
   - 任何 boot/tap/install/shutdown/delete/erase 前必须校验目标 UDID 属于当前持有的租约且 `ownedByWorkstation` 为 true；测试绝不触碰运行前已存在的用户设备（如本机正在运行的 `iPhone 17 Pro Max`）。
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
| `control/core.ts` | `M0-CON-04` | Core 系统/健康/任务基础方法 specs + 唯一 Web 路由字面量源 `WEB_API_ROUTES` |
| `control/registry.ts` | `M0-CON-04` 创建；**只有** `M0-CON-04` → `M1-DMN-01` → `M2-DMN-01` → `M3-DMN-01` → `M4-DMN-01` → `M5-DMN-01` 依次修改 | `composeControlSpecs(groups)` 合并各域分组并检测重名（重名报错/抛异常） |
| `control/session.ts` | `M1-ORC-01`（`M1-DMN-01` 负责注册进 `registry.ts`） | session/thread/switchDriver RPC specs |
| `control/gates.ts` | `M2-POL-03`（`M2-DMN-01` 注册） | gates list/resolve/cancel RPC specs |
| `control/verify.ts` | `M3-CON-01`（`M3-DMN-01` 注册） | verify/device/workflow RPC specs |
| `control/forge.ts` | `M4-CON-01`（`M4-DMN-01` 注册） | mr/pipeline/diff/capability RPC specs |
| `control/remote.ts` | `M5-SEC-02`（`M5-DMN-01` 注册） | `remote` 命名空间 RPC specs、`REMOTE_SCOPES`（14 项）、`DEFAULT_REMOTE_SCOPES`、`REMOTE_WEB_ROUTES`（`WEB_API_ROUTES` 别名）、`REMOTE_SECURITY_ROUTES`（独立 7 键安全路由）、`remoteApiPath`、`remoteSecurityApiPath`、`REMOTE_ALLOWED_METHODS`、`REMOTE_FORBIDDEN_METHOD_PATTERNS`、`isRemoteMethodAllowed`、`assertRemoteMethodAllowed` |
| `control/pool.ts` | `M3-LPB-01`（**M3-DMN-01** 通过 `dependsOn` 在 `M3-LPB-01` 之后合入 `registry.ts`） | `pool.list/import/admit/disable/drain/reconcile/inspect` specs |
| `control/data.ts` | `M1-DLC-01`（**M3-DMN-01** 通过 `dependsOn` 在 `M1-DLC-01` 之后合入 `registry.ts`） | `data.status/sweep/archive/backup/verifyRestore/purge` specs |

- 契约文件统一遵循 `M0-CON-04` 类型：`ControlMethodSpec { name, request: ZodType, response: ZodType, requiredScope: string, kind: 'query' | 'command' | 'subscription' }`。
- `WireEnvelope`（`M0-CON-04`）：`{ v: 1, connectionId, epoch, seq, type: 'cmd' | 'res' | 'evt' | 'ack' | 'ping' | 'pong', id?, method?, replyTo?, traceparent?, body }`。`epoch` 在同一服务进程生命周期内不变，进程重启产生新 `epoch`（客户端据此触发 `snapshot_required` 或重新拉快照，见 `M5-PRO-02`）。

### 6.2 `workstationd` 路由自动发现
- `apps/workstationd/src/router-loader.ts`（`M0-DMN-01`）提供 `loadRouteModules(dir)`：**按文件名排序**动态 import 目录内 `.ts`/`.js` 非 test 文件，每个模块必须导出 `export function register(router, ctx): void`。
- **`ControlRouter` 唯一注册契约（`router.register(spec, handler)`）**：`router` 实现的 `register(spec, handler)` 是挂载业务 handler 的**唯一合法方式**——router 内部维护 `Map<name, { spec, handler }>`，每次请求严格执行：`CallerScope` 鉴权（缺 `spec.requiredScope` 抛 `POLICY_DENIED`）→ `spec.request.parse`（Zod 失败映射 `-32602` + `INVALID_INPUT`/`INVALID_PARAMS`）→ `handler` → `spec.response.parse`；方法名重复 `register` 立即抛错启动失败。路由文件**禁止绕开 `router.register(spec, handler)` 直接往底层传输挂裸函数**（否则 scope 或 schema 校验会旁路）。
- **启动方法集一致性自检**：`workstationd` 启动在所有 `loadRouteModules` 完成后断言 `router.methods()`（排序方法名数组）与 `composeControlSpecs(registry)` 的方法全集**完全相等**（只在一边存在的任何 method 都导致启动失败并打印差异）。因此特性任务创建 `control/<domain>.ts` specs 且本任务不改 `registry.ts` 时，**必须存在显式依赖它的下游 `DMN-01` 把该 specs 组加进 `registry.ts`**（已由 `audit-architecture.mjs` 做 DAG 下游可达检查强制保证）。
- 文件命名按里程碑/域隔离（`core.ts`、`session.ts`、`gates.ts`、`bridge.ts`、`verify.ts`、`forge.ts`、`capabilities.ts`、`remote.ts`），互不修改他人路由文件；**只有各里程碑 `DMN-01` 任务能改 `apps/workstationd/src/composition.ts` 与 `apps/workstationd/package.json`**。
- `ctx` 扩展向后兼容：后续 `DMN` 往 `ctx` 上新增可选/新增字段时必须保证既有 `core.ts` 等路由解构字段不缺失。冻结组合根注入字段：`M3-DMN-01` 在 `composition.ts` 注入 `ctx.pool`（全局共享的单个 PoolRuntime：LeaseCoordinator + DirectoryPoolBroker + FtcWorkspaceAdapter，**禁止路由文件内各自 new 多实例**）与 `ctx.lifecycle`（生命周期深模块方法集合，供 `routes/data.ts` 调用）。

### 6.3 `workstation` CLI 命令自动发现
- `apps/workstation/src/bin.ts`（`M0-CLI-01`）启动时扫描 `apps/workstation/src/commands/` 下命令模块，同名命令报错并以非零退出。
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
- 子命令（如 `workstation remote pair`、`workstation runner status`）在各自单文件 `commands/<name>.ts` 内部解析二级子命令（参数 `args._` 或 `cli-kit` 位置参数），**禁止为同一顶层命令拆多个同名 `command.name` 文件**（会触发同名报错）。
- 特性任务**绝不修改 `apps/workstation/src/bin.ts` 或 `apps/workstation/package.json`**（除 `M0-CLI-01` 与各里程碑 `DMN-01`）。

---

## 7. Tern 插件契约冻结（基于 Tern 1.0.6 实测与官方 `longrun` 示例）

完整实测背景见 [`../../architecture/ui-stack-and-tsp.md`](../../architecture/ui-stack-and-tsp.md) §2.1 与 §5。这里冻结可编码契约：

### 7.1 `plugin.toml`（只归 `M2-PLG-01` 修改，此后任何任务不改）
- 顶层：`schema = 1`（整数）、`id = "workstation"`、`name = "Workstation"`、`version = "0.1.0"`、`description`、`host = "host.luau"`（只用 `host`，不再写 `service`）、`window = "window.luau"`。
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
    click "button.workstation-approve-btn"
    wait 500
    shot after-click
    ```
    实测确认：① `ui.el(key, parentKey, tag)` 在 `mount` 与 `update` 中重复调用是 **keyed upsert**（幂等更新同一 key 节点，`blocks.md` "Updating a leaf keeps its node and interaction state"），因此 `mount`/`update` 可共用同一个幂等 `draw(ui, model)` 函数；② `ui.classes(key, "cls-a cls-b")` 支持空格分隔多 class，渲染进 `layout.json` 的 CSS `path`（如 `section.workstation-mission-root.workstation-state-clicked`）；③ `click "<CSS selector>"` 是合法 scenario 命令（`harness.md`），点击触发 bundle `event` → `ui.send` → host `event` → `model` 更新全链路真实生效；④ 断言脚本解析 `out/<scenario>/<shot>.layout.json` 的 `elements` 数组，断言存在 `e.path` 含 `div.plugin-mount` 且含目标 class/后缀（如 `workstation-state-clicked`）且 `e.visible === true`、`e.rect[2] > 0` 的元素（`layout.json` 元素条目含 `path, rect, visible` 与样式属性，**不含文本字符串字段**，所以不要用文本匹配 `layout.json`）。

---

## 8. 远程协议、鉴权与 Web HTTP API 冻结（M5）

### 8.1 Scope 与身份（2026-12-28 远程安全加严定稿）
- `REMOTE_SCOPES`（14 项）：保留原 9 项 `gate:read`、`gate:resolve`、`task:read`、`task:submit`、`task:control`、`runner:enroll`、`runner:dispatch`、`admin:pair`、`admin:runner`，新增 5 项 `evidence:read`、`gate:resolve:high`、`task:steer`、`task:interrupt`、`runner:read`。
- **默认只读基线（安全加严，取代旧默认）**：`DEFAULT_REMOTE_SCOPES = ['gate:read', 'task:read', 'evidence:read']`——新配对/新远程 Web 会话默认**不再**授予 `gate:resolve`。权限判定精确匹配语义 scope 集合（禁 `*`/`all` omnibus scope，不按 role 名分支）；`task:control` 仅作存量兼容别名在鉴权时展开为 `task:steer` + `task:interrupt`，新签发写细粒度 scope；`gate:resolve` 仅允许 `riskClass ∈ {low, medium}` 的 Gate，`riskClass = high` 必须 `gate:resolve:high` **且**近 5 分钟 Passkey UV step-up。
- 设备密钥：Ed25519（每台主机独立 keypair，SPKI 导出，`fingerprint = sha256(spkiDer)` hex 前 32 字符）；challenge 签名消息固定域分隔串 `workstation-auth-v1\n<role>\n<audience>\n<nonce>\n<exp>`；`audience` 用户/设备为 `'workstation-control'`、Runner 为 `'runner:'+runnerId`（跨 audience 拒绝）；challenge 默认且最大有效期 ≤120s 且服务端 nonce 单次消费后作废（防重放）。
- 私钥只存本机 0600（目录 0700，tmp+fsync+rename）或系统 Keychain，**绝不写日志、绝不入 DB、绝不进 pairing URL、绝不作为 RPC 参数传出**。
- 邀请码与 Passkey/step-up/撤销传播的完整冻结规则见 **§13.3 / §13.4**。

### 8.2 Web HTTP 路由（`WEB_API_ROUTES` 单点定义于 `M0-CON-04` `control/core.ts`；`REMOTE_WEB_ROUTES` 为其别名）
| 键 | 方法 + 路径 | 所需 scope | 说明 |
| --- | --- | --- | --- |
| `exchange` | `POST /api/v1/session/exchange` | 无（用一次性 invite token） | body `{ token }`；原子消费 invite；返回 HttpOnly Cookie + JSON `{ principalId, scopes, csrfToken }` |
| `gates` | `GET /api/v1/gates` | `gate:read` | 列出可见 open gates |
| `gateResolve` | `POST /api/v1/gates/:id/resolve` | `gate:resolve`（low/medium）；`gate:resolve:high` + step-up（high） | 必填 `X-CSRF-Token` 与 `Idempotency-Key` header；body `{ choice, note?, expectedRevision? }`（`.strict()`）；**actorPrincipalId 只取 session**；先过 BOLA 归属 |
| `tasks` | `GET /api/v1/tasks` | `task:read` | 任务摘要列表 |
| `taskCreate` | `POST /api/v1/tasks` | `task:submit` | 提交任务（服务端硬 cap 预算上限） |
| `taskEvidence` | `GET /api/v1/tasks/:id/evidence` | `evidence:read`（含 BOLA 任务归属校验） | 证据元数据与受控访问路径（安全加严：证据含截图/日志，不再只用 `task:read`） |
| `events` | `GET /api/v1/events` | `task:read` | SSE 流，支持 `Last-Event-ID`/cursor 续传与 15s keepalive |

- 安全头与 cookie（安全加严）：① **M2 本机 `web-server`**（loopback TCP）默认 cookie `workstation_session`（`HttpOnly; Path=/; SameSite=Strict`，仅 loopback 本地无 TLS 时无 `Secure`）；② **M5 `web-remote` 生产/HTTPS** 固定为 `__Host-workstation_session=<token>; Secure; HttpOnly; Path=/; SameSite=Strict`（无 `Domain`，`__Host-` 前缀防子域 cookie tossing），仅 `allowInsecureLoopbackCookie===true` 且 Host 与 bind 均 loopback 的本地测试才用 `workstation_local_session=<token>; HttpOnly; Path=/; SameSite=Strict`（绝不发不带 Secure 的 `__Host-` cookie）；③ 非 GET/HEAD 必须同时满足：`X-CSRF-Token`（sha256 与 DB `csrf_secret_hash` `timingSafeEqual`）+ **`Origin` 必须存在且精确等于 `publicOrigin`/已验证 loopback origin（`Origin: null` 一律 403，缺失 Origin 也 403）** + **`Content-Type: application/json`（否则 415）**；④ 所有响应带完整 CSP（含 `frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'`）+ `X-Frame-Options: DENY` + `X-Content-Type-Options: nosniff` + `Referrer-Policy: no-referrer` + `Cache-Control: no-store`（HTTPS 加 HSTS）；⑤ **Host 精确含端口白名单**（防 DNS rebinding，绝不按 `User-Agent` 判断）；⑥ 入口先剥 `X-Forwarded-*`/`Tailscale-*` 等头，仅对 `trustedProxyCidrs`（默认空 `[]`）内直连来源采信转发 IP/scheme，Tailscale 身份头不作认证依据；⑦ CSRF 原始 token 前端存内存/`sessionStorage`，禁 `localStorage`。完整冻结串见 §13.4。
- 前端 pairing 链接：`https://<host>/#t=<inviteToken>`（token 在 URL **fragment** 而非 query——浏览器不会把 fragment 发给服务器或放进 Referer）；`main.js` 启动第一件事读出 token 后立刻 `history.replaceState(null, '', location.pathname + location.search)` 抹掉地址栏 fragment，再 POST exchange。
- **前后端单前端与路由同源**：M2 `packages/web-server`（仅暴露 `exchange`/`gates`/`gateResolve`/`tasks` 子集路由）与 M5 `packages/web-remote`（暴露全部已授权路由并叠加 `REMOTE_SCOPES`）**共用同一套零依赖浏览器前端 `clients/web`（`@workstation/web-client`）与同一组路径字符串**：`REMOTE_WEB_ROUTES` 在 `M5-SEC-02` 中直接引用/别名 `WEB_API_ROUTES`（7 键名与上表 1:1 一致：`exchange/gates/gateResolve/tasks/taskCreate/taskEvidence/events`），禁止另写一份不同路径。`clients/web/src/api.js` 导出 `WEB_API_PATHS` 字面量对象（浏览器纯 `.js` 不 import `.ts`，由源码静态对齐测试保证 `WEB_API_PATHS` 与 `WEB_API_ROUTES`/`REMOTE_WEB_ROUTES` 路径字符串逐字相等）。**安全专用 7 个端点放在独立常量 `REMOTE_SECURITY_ROUTES`**（见 §13.5），不加入 `WEB_API_ROUTES`/`REMOTE_WEB_ROUTES`/`WEB_API_PATHS` 以免破坏 7 键集合相等断言；若前端安全面板调用，另导出 `WEB_SECURITY_PATHS` 单独核对。`packages/web-server` 与 `packages/web-remote` 均通过白名单静态托管 `clients/web`（不内嵌 HTML/JS 字符串）并复用 `@workstation/web-server/auth` 的 cookie/CSRF/fragment exchange 实现。

### 8.3 远程 Runner 与放置/租约不变量
- **出站连接**：Runner 只发起出站 WSS 连接（穿越 NAT，不开公网入站端口），TLS 证书校验必须开启（测试自签 CA 显式传 `ca`，严禁 `rejectUnauthorized:false` 或 `NODE_TLS_REJECT_UNAUTHORIZED=0`）。
- **幂等执行**：Runner 本地 `runner_command_receipts` 对 `commandId` 去重；同 id 同 payload hash 已完成直接回缓存结果，同 id 不同 hash 抛 `IDEMPOTENCY_CONFLICT`；fencingToken 小于已见最大值返回 `STALE_GENERATION`（重启后 fence 状态仍持久有效）。
- **游标同步**：重连携带 `{ epoch, seq }` cursor；epoch 不匹配或游标早于服务端保留水位 → `snapshot_required` + 新快照；客户端按 seq 去重（`<= lastAppliedSeq` 丢弃，跳号触发 gap fill）。
- **放置安全**：`PlacementRequirement.allowLocalFallback` **默认 `false`**；远端指定平台（如 `ios` + `darwin`）无可用 Runner 时排队或明确报错，**绝不静默回退到本机执行**。`quarantined`/`draining`/`offline`/`reconciling` 状态 Runner 不被分配新任务。
- **quarantine 非破坏原则**：设备/Runner 失联进入 quarantine 只停止派新任务、把 in-flight 标 `interrupted_unknown`（不盲目重跑同 prompt 导致双跑）；**quarantine 动作集合不包含 kill 远端进程或擦除设备**。
- **Auth-gateway 凭证隔离**：Runner 的 omp `models.yml` 只拿到短期 per-binding gateway token，真实上游 API Key 只存在于 gateway 进程内存（`credentialProvider` 注入）；网关转发前剥离客户端 `Authorization`/`x-api-key`/`cookie` 再注入真实凭证，且绝不把真实 key 回显在响应或日志里；硬预算/模型白名单/客户端断开 abort 上游流必须在网关层强制。安全加严（§13.8）：`upstreamBaseUrl` 只取 Runner 本地受信配置，禁客户端 `baseUrl`/`x-base-url`/`apiBase` 参数或 header 覆盖；origin 精确白名单 + 固定路径白名单（拒 `//` 绝对路径与绝对形式 request-target）+ 跨 origin redirect 不跟随；上游错误/流式 chunk 做真 key 子串扫描替换 `[REDACTED]`。
- **Runner 双向零信任补充（冻结细则见 §13.8）**：Runner 只接受 `aud === 'runner:'+ownRunnerId` 凭证（拒 `aud='workstation-control'` 用户 token passthrough）；Runner 本地执行白名单 `RUNNER_ALLOWED_METHODS`（6 个 `session.*`）+ 不可被远端关闭的本地 PolicyEngine + `realpath` 限制在本地 `allowedProjectRoots` 内（路径段边界比较，禁字符串 `startsWith`）；spawn 子进程 env 剔除 `SSH_AUTH_SOCK`/`SSH_AGENT_PID`/`NODE_OPTIONS`/`GIT_CONFIG_*`/`LD_PRELOAD`/`DYLD_*` 等；所有 git 命令固定带 `-c core.hooksPath=/dev/null -c protocol.ext.allow=never -c protocol.file.allow=user` + `GIT_TERMINAL_PROMPT=0`；SSH 引导强制 `ForwardAgent=no`、token 走 0600 `--enroll-token-file` 不进 argv。

---

## 9. 补充冻结契约：多仓工作区（WorkspaceSet）与 TSP TSX 原生面板（2026-12-28 定稿）

### 9.1 多仓与单仓统一工作区契约（对应 `M0-CON-05`、`M0-WSM-02`、`M0-WSM-03`、`M3-WSM-01`）

- **上层只面向 `WorkspaceSet`**：`{ id, workspaceRoot, modeSummary, repos: BoundRepo[], computeSnapshot(), release() }`；单仓是其 `repos.length === 1` 的特例，底层沿用 `M0-WSM-01` worktree 基础能力。每个仓的隔离模式独立为 `BoundRepo.mode ∈ 'worktree' | 'reflink' | 'in-place' | 'pool'`（允许一个多仓工程内 worktree 与 reflink **混合使用**；`pool` 表示仓位于已申领的目录池槽位内，其 `release` 走槽位两阶段回收而非删目录）。
- **相对布局保持硬规则**：多仓 worktree 聚合时，每个仓的隔离目录必须是 `<任务隔离根>/<repo.relPath>`，**`relPath` 与原工程完全一致**，保证跨仓相对路径源码引用（`../kmp-shared`、Podfile `:path`）指向隔离副本而不串回用户主目录。`relPath` 禁绝对路径与 `..`（DB `UNIQUE(workspace_set_id, rel_path)` 兜底）。
- **分支与基线**：worktree 初始 `git worktree add --detach <dir> <baseSha>`；仅在有提交时建 `workstation/<taskSlug>` 分支。`includeBaselineChanges`（默认 true）通过只读导出 `git diff --binary HEAD`（含 staged+unstaged）+ 非忽略 untracked 文件在任务创建时刻**冻结叠加**到隔离副本（超大小阈值文件记入 skipped 清单）；冻结后用户原目录后续改动不影响任务，任务改动不污染原目录。
- **`.git` 指针安全红线（CoW 快照专用）**：`reflink-snapshot`（macOS `cp -Rc` / Linux `cp -a --reflink=auto`）只允许复制 `.git` 为**目录**的普通独立 clone；若 `.git` 是含 `gitdir: ...` 的指针文件（外部 worktree/submodule 链接），**禁止裸 `cp` 导致两个目录共用外部 gitdir/index**——必须回退到为该仓建独立 `git worktree` 或显式重建独立 gitdir。非 CoW 文件系统超过默认 8GB 阈值默认拒绝复制。
- **临时 index 算 treeHash**：计算 per-repo `treeHash` 一律使用环境变量 `GIT_INDEX_FILE=<临时文件>`（`read-tree` + `add -A` + `write-tree` 后删临时文件），**绝不修改仓内真实 `.git/index`**（测试断言字节不变）。
- **多仓代码指纹与 Evidence stale 粒度**：`compositeHash = sha256(按 repoId 排序拼接 "<repoId>\\0<treeHash>\\n")`；`EvidenceScope` 支持 `{ kind: "composite" }`（跨仓联调证据，任一相关仓变即 stale）与 `{ kind: "repos", repoIds: [...] }`（单仓内部测试证据只在该仓 `perRepo` hash 变化时 stale）。
- **原地逃生门 `in-place-locked`**：仅在 `.workstation.yml` 显式配置时启用；通过 `LeaseCoordinator`（`M0-LPB-01`）写 `resource_leases`（`kind='in-place'`、`canonical_path=realpath`）获取独占租约（占用中或路径重叠时报 `WORKTREE_BUSY`），**与目录池槽位共享同一套 realpath 祖先重叠互斥**；启动前创建 `refs/workstation/backup/<task>/<ts>` 备份 ref、`git bundle` 与 CAS patch。**全工作台代码禁止 `git reset --hard`、`git clean`（任何形式）、`git checkout -- .` 丢弃用户文件**。
- **探测只读**：`RepoInventory` 识别 `single-git / multi-git / submodules / repo-manifest / plain`；不跟随 symlink 逃逸 rootDir；`.repo` manifest XML 只读解析 `<project>`，绝不执行 `repo sync`。

### 9.2 `ChangeSet` 跨仓交付契约（对应 `M4-CHS-01`）

- 每个 ChangeSet 有统一 `branchSlug`（各仓任务分支同名 `workstation/<branchSlug>`）；**只为 `hasChanges === true` 的仓**生成 commit、安全 push 并调用既有 `ForgeProvider.createOrUpdateDraftMr` 幂等创建/更新 Draft MR（`changeset_mrs` 上 `UNIQUE(changeset_id, repo_id)` 防重）。
- **多 MR 链接矩阵**：在每个 MR 描述内以隐藏 HTML marker `<!-- workstation-changeset:<changesetId> -->` 段维护关联 MR 链接、各仓 head 短 sha、CI 状态与拓扑建议合并顺序（原位替换 marker 段，保留用户正文，绝不刷屏追加第二条）。**绝不自动 merge 任何 MR**。
- **聚合 CI 与定向自修**：每个 MR 按其精确 `headSha` 跟踪 pipeline（远端 `sha` 变了则旧 pipeline `superseded`）；`all_green` 要求所有 MR 最新 `headSha` 全绿。某仓代码失败时修复在共享的多仓 `WorkspaceSet` 内进行，但只给该失败仓新 commit/push（未变已绿仓不重新 push、其绿 pipeline 保持有效不重跑）；代码自修硬上限 ≤3 轮，infra 失败只 retry 指定 job 不计代码修复轮数。

### 9.3 TSP TSX 原生面板契约（对应 `M2-TSP-01`、`M2-TSP-02`、`M2-TSP-03`）

- 官方包：`@stencil-hq/tern` 固定 **`"1.0.6"`**（npm latest 已核实、与 Tern 1.0.6 对齐，零运行时依赖）；在 `packages/tsp-panes/tsconfig.json` 内配 `"jsx": "react-jsx", "jsxImportSource": "@stencil-hq/tern"`（不改根 `tsconfig.base.json`）。TS 调用真实 SDK 前必须只读核对安装包 `dist/*.d.ts` 的真实 `OpenOptions`/`Session`/`props` 类型签名。
- `startTspPane` 在 `connect()` 返回 `null`（非 Tern 环境）时返回 `null` 由调用方文本降级，不抛未捕获异常；捕获重复 key `ViewError` 走错误回调。视图遵循 `design.md`：head row + 至多 4 格 `<stats>` + underline `<tabs>` + 单视图全宽 `<table>`（恰好 1 个 grow 列、数字列 `align:'end'` 与 `mono`、`priority` 合理）+ 选中对象 `card` + dock key legend；四态（loading `<skeleton>` / empty `<empty>` / error / success）齐全；不写自定义外观 CSS。
- 进程入口：`workstation pane open --kind mission|cockpit|changeset`（`apps/workstation/src/commands/pane.ts` 自动发现）（`--kind` 在 M2 为 `mission|cockpit|changeset`，由有序后续任务 `M3-LPB-01` 在 `apps/workstation/src/commands/pane.ts` 中扩展加入 `pool` 并新建 `packages/tsp-panes/src/pool-pane.tsx`/`pool-view-model.ts`）与 Luau 模块 `clients/tern-plugin/window/open-cockpit.luau`（由 `M2-PLG-05` 在 `window.luau` 中接入注册，走 `tern new tab`/`tern split` 安全 argv 数组，禁止 shell 拼接）。

---

## 10. 补充冻结契约：目录池（DirectoryPool）、`ftc` 多仓工作区与统一并行互斥（2026-12-28 定稿）

> 完整论证、`ftc` 源码行号证据、配置示例、时序与恢复步骤见专篇 [`../../architecture/directory-pool-and-parallel-mutex.md`](../../architecture/directory-pool-and-parallel-mutex.md)。本节为**强制冻结契约**，对应任务：`M0-CON-05`（扩展）、`M0-WSM-02`（扩展）、`M0-CON-06`、`M0-LPB-01`、`M1-LPB-01`、`M1-LPB-02`、`M3-WSM-01`（修正扩展）、`M3-LPB-01`。

### 10.1 策略枚举与 Project 路由

- `WorkspaceIsolationPolicy = 'auto' | 'worktree' | 'multi-worktree' | 'ftc-worktree' | 'directory-pool' | 'reflink-snapshot' | 'in-place-locked'`（在 `M0-CON-05` `workspace.ts` 唯一定义）；`RepoIsolationMode = 'worktree' | 'reflink' | 'in-place' | 'pool'`。
- **上层只面向 `WorkspaceSet`**：目录池申领成功后由 `PoolWorkspaceProvider`（`packages/workspace/src/pool/pool-workspace-provider.ts`）产出标准 `WorkspaceSet`，其中 `workspaceRoot = slot.canonicalPath`、各仓 `BoundRepo.mode = 'pool'`、`computeSnapshot()` 复用临时 `GIT_INDEX_FILE` 算法产出 `perRepo` 与 `compositeHash`；其 `release()` 映射到目录池两阶段释放（**绝不物理删除槽位目录**）。
- `provider-router.ts`（归 `M3-WSM-01`）保持**纯函数路由**，对 `directory-pool` / `ftc-worktree` 只返回判别计划 `{ strategy: 'directory-pool', poolSelector }` / `{ strategy: 'ftc-worktree' }`，**不在纯函数内 import 池/ftc 执行实现**。显式指定策略的前置条件不满足（如池内 0 个已 admit 槽位）→ 明确报错或排队，**禁止静默降级 `in-place-locked` 去改用户原目录**。

### 10.2 目录池准入与槽位状态机

- 状态枚举（`PoolSlotState`，DB CHECK 同步）：`'admission_pending' | 'available' | 'reserved' | 'active' | 'releasing' | 'quarantined' | 'disabled'`。
- **导入默认不准入**：`importPool` / `workstation pool import` 落库一律 `state='admission_pending', enabled=0`；`PoolSelector.ownership` 默认 `'dedicated'`——**只有 `state='available' AND enabled=1 AND drain_after_release=0` 且 ownership 满足 selector 的槽位可申领**（`borrowed` 槽位必须显式 `ownership: 'borrowed' | 'any'` 才进入候选）。任何情况下池耗尽只返回 `WORKTREE_BUSY` + `reasonCode: 'pool_exhausted'`（或按 `maxWaitMs` 有界排队），**绝不回退去抢未准入/`borrowed` 用户目录**。
- 物理槽位约束：`canonical_path = fs.realpathSync.native` 全局唯一；同池任意两槽位 `canonical_path` 互不包含（组件边界判断）；槽位向上祖先目录不得存在 `.futuclient-root`（否则报 `foreign_workspace_root_ancestor`）；`.futuclient-root` 本身必须 `lstat` 普通文件非 symlink。
- 状态转换原子性：`available → reserved` 用条件 UPDATE CAS（`WHERE id=? AND state='available' AND enabled=1 AND drain_after_release=0` 影响行数=1）并在同事务 `fencing_generation += 1`、写 `reserved`；随后的子进程准备（`ftc switch`/脚本）**必须在 DB 写事务外执行**，成功后置 `active` 并写 `current_lease_id`。

### 10.3 两阶段释放与原子提交不变量

- `release` 第一步在 `BEGIN IMMEDIATE` 事务内把槽位转 `'releasing'`、`resource_leases.state = 'releasing'`（保持 `released_at IS NULL`），**不释放宿主锁**——清理全程任何并发 acquire 在 DB 候选查询、部分唯一索引和宿主锁三层都拿不到该槽位。
- **归还可用（或 drain 归还停用）必须是单个事务原子完成**：健康门禁全过后，在同一个 `BEGIN IMMEDIATE` 事务内同时更新 `pool_slots`（`state = drainAfterRelease ? 'disabled' : 'available'`，对应 `enabled`、`drain_after_release=0`、`current_lease_id=NULL`）与 `resource_leases`（`state='released', released_at=now`）；提交之后才释放宿主锁。
- `drain`（用户收回目录自用）：对 `active` 槽位只置 `drain_after_release=1`（`enabled` 保持 1 直到释放事务，但 `drain_after_release=0` 条件已保证新任务不再申领它），不中断正在运行的任务；释放后直接归 `disabled` 而不回 `available`。
- **`quarantined` 永不自动回 `available`**：`reconcileOnStartup`（守护进程重启恢复）对非 `available` 状态遗留槽位**绝不直接清空置 `available`**——先核对原持有进程是否存活（存活则不抢），已死则重走“备份 → 精准还原 → 健康门禁”，任何一步失败落 `quarantined`（`enabled=0`）。`pool.reconcile` 只有重跑备份+还原+健康门禁全过才可回 `available`；`retain` 清理策略归宿 `disabled` 而非 `available`。

### 10.4 `LeaseCoordinator` 四层互斥硬契约（`M0-LPB-01`）

- **L1 主库 `resource_leases`**：多资源 `acquire` 在单个 `BEGIN IMMEDIATE` 同步事务内 all-or-nothing 插入（事务内只做 SQL，禁止子进程/网络/`await`）；依赖 `resource_leases_active_key_unique`（`WHERE released_at IS NULL`）保证同 `resource_key` 最多一条活跃租约；`fencing_token` 按 `resource_key` 取 `MAX+1` 单调递增；`assertValid()` 在清理/还原前核对未释放且 token 一致，不符抛 `STALE_GENERATION`（`reasonCode: fencing_token_mismatch`）。**TTL 过期绝不直接抢断活进程租约**。
- **L2 宿主锁库（`host-lock.ts`）**：`<hostLockDir>/<sha256(resourceKey)>.sqlite`（`hostLockDir` 默认 `~/.workstation/host-locks` 0700，必须本机文件系统禁 NFS/SMB），连接设 `PRAGMA busy_timeout = 0` 后执行 `BEGIN IMMEDIATE` 并**持有事务与连接到租约结束**；任一锁遇 `SQLITE_BUSY` 立即逆序 `ROLLBACK` 释放已抢到的全部锁，不在事件循环 sleep 自旋（配合调用方外部有界排队重试）。
  - 加锁顺序：先把本次全部 `requests` 按 `resourceKey` 字典序排序去重 → 按序非阻塞抢宿主锁 → 全拿到后再进主库事务写租约。释放顺序：主库事务标 `released` 提交 → 释放宿主锁。
  - **锁库文件终身保留绝不 unlink**（进程退出由 OS 释放 fcntl 锁，无陈旧锁问题；unlink 会让两个进程锁不同 inode 导致互斥失效）。
- **L3 `realpath` 祖先重叠互斥**：`canonicalRealpath` 一律 `fs.realpathSync.native`（不存在即抛 `INVALID_INPUT`，不 fallback 字符串拼接）。包含/重叠判定必须用 `path.relative(parent, child)` 且满足 `rel === '' || (rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel))` 的**路径分量边界**比较（`/Git/FutuClient1` 与 `/Git/FutuClient10` 不互斥）。在主库 `BEGIN IMMEDIATE` 事务内对所有 `released_at IS NULL AND canonical_path IS NOT NULL` 的 `dir-slot | project-root | in-place` 租约做两两 `pathsOverlap` 检查；`in-place-locked`（`M3-WSM-01`）**必须使用本接口**，禁止写 `worktrees` 表不存在的 `mode`/`released_at` 列。`git worktree add/remove` 等共享 `.git` common dir 元数据写须外加短时 `git-common-meta` 租约（命令完成即放）。
- **L4 进程/编译/设备/`ftc` 全局状态**：
  - 清理只停 `managed_processes` 与 `lease.meta` 记录的本租约进程/PGID，杀前核对 `process_start_token`（PID 复用防护），先 SIGTERM 宽限后 SIGKILL；**禁 `pkill`/`killall`/按端口杀进程**。
  - 重型编译经 `build-permit` 信号量（`resource_key = 'build-permit:heavy:' + i`，`i ∈ [0, N)`，N 默认 2）非阻塞试槽占位；模拟器设备经既有 `DeviceBroker`（`device_leases`）租约，只用 `ownedByWorkstation` 设备。
  - 跨资源固定获取顺序：**池槽位/`dir-slot` 租约 → `build-permit` → `DeviceBroker` 设备租约**；释放严格逆序，中途异常已拿资源 `finally` 全部释放不泄漏。

### 10.5 `ftc` 原生机制与脚本引导红线（`M1-LPB-02`）

- **env / spawn 硬约束**：`cwd = 工作区 canonical 根`，`env.FTC_WORKSPACE_ROOT = 同一路径`（防向上找错根）；默认**删除 `FTC_CLI_ROOT`** 用工作区自带 `cli/`；`env.FTC_PLAIN = "1"` 且 `stdio: ['ignore','pipe','pipe']`（stdin 非 TTY）；**绝不设 `CI=true`**（`repository_cache.py` 见 CI 非空会禁用 `~/.ftc/repositories` 克隆缓存）；`GIT_TERMINAL_PROMPT = "0"`；`FTC_AGENT_SESSION_ROOT = <stateDir>/ftc-sessions/<slotId>`。所有子进程 `shell: false`、argv 数组、超时 + 输出字节上限。
- **wrapper 参数黑名单**（spawn 前拒绝，抛 `POLICY_DENIED` + `forbidden_ftc_flag`）：`-W`/`--worktree`（含 `=` 形式）、`--last-worktree`、`-S`/`--sandbox`（含 `=` 形式）、`--lab`（含 `=` 形式）、已移除的 `-A`/`--agent`；`-L`/`--cli-latest` 默认禁用（显式授权须先持 `ftc-cli-latest` 租约）。
- **锁文件与 `auto_stash`**：**绝不删除 `.ftc/locks/*.lock`**（它们是长期保留 inode 的 `fcntl.flock` 文件，删除即产生两把并发锁；注意与 `.git/index.lock` 存在性锁区分）。运行生命周期命令前只读检查 `<slot>/.ftc/auto_stash`：存在未恢复记录默认抛 `INFRA_ERROR` + `pending_auto_stash` 并转 `quarantined` 挂 Gate，绝不静默丢弃或让命令卡进交互 `p.select`。
- **操作授权矩阵**：
  - 切已有分支优先 `switch`（恢复登记范围参数以运行时 `ftc switch --help` 实测为准，`--all` 须 help 确认存在才传），**执行前必须完成 `git bundle` 备份**（稳定版切换可能移动分支指针，stash 保不住未推送 commit）；执行后核验各子仓分支与模块范围而非只看根仓。
  - `add` 默认会发布 `config/branch` → 未显式授权 `allowRemoteConfigPublish`（或确认 local-only 参数）抛 `remote_publish_unauthorized`；**严禁把 `create` 当补模块命令**。
  - `create` 定义完整范围且默认建远端分支+发布分支配置 → 仅用于显式授权的新需求分支；`local-only` 时仅当运行时 help 确认支持才加 `--no-push`，不支持则拒绝执行，绝不带远端副作用硬跑。
  - `merge` 不自动 `--force` 丢 `config/branch` 本地提交；冲突保留现场开 Gate，`merge --continue` 按原范围恢复。`ftc push` **永不自动执行**（只能由用户显式发布 Gate 触发；自动代码交付走 ChangeSet 只为 `hasChanges` 仓推 `workstation/*` 分支建 Draft MR，不自动 merge）。
  - `~/.ftc/settings.yaml` 等用户级个人偏好默认禁止在池任务中写（抛 `ftc_personal_config_write_denied`），确需写须持 `ftc-user-config` 全局租约并备份恢复原值；`~/.ftc/repositories` 与 `projects/registry.json` 交给 `ftc` 原生 flock 自管，代码不手改。
  - 具体 flag 一律经 `ftc-help-cache.ts` 读取当前 `--help` 探测确认后再拼 argv，不盲传未核实参数。

### 10.6 零破坏备份还原与脚本沙箱红线（`M1-LPB-01` / `M1-LPB-02`）

- **槽内 `gitCommonDir` 红线**：槽内每个 git 仓 `git rev-parse --git-common-dir` realpath 必须位于槽 `canonical_path` 内；若为指向槽外仓库的 worktree gitdir 指针，立即拒绝清理并 `quarantined`（`gitdir_outside_slot`），保护外部仓库索引/HEAD。
- **备份先行且可验证（按需增量 bundle）**：释放/覆盖性切换前逐仓先只读 `git rev-list HEAD --not --remotes`——**无未推送 commit 的仓不打 bundle**（`needsBundle=false` 记 commit sha 与基线，未提交修改由 patch 保护）；**有未推送 commit 的仓只打增量 bundle**（`git bundle create <tmp> HEAD --not --remotes`）并 `git bundle verify` 通过，manifest 记录 `prerequisiteShas[]`（恢复前先验证前提基线对象在本地存在），连同 `git diff --binary HEAD`、非忽略 untracked 清单与内容归档（超阈值文件记入 `skippedUnarchived`）写入 CAS（`@workstation/artifacts`），写 `pool_backups` 行并**同事务写 `artifact_links`（`owner_kind="pool_backup"`）防 CAS GC 误回收**。备份未成功绝不执行还原清理（直接 `quarantined`）。
- **零破坏还原方式**（静态扫描 `M1-LPB-01` src 文件禁含 `reset --hard`、`git clean`、`checkout -- .` 字符串；verify/代码禁递归强删清场）：
  1. 当前存在未归档新增 untracked（含 `skippedUnarchived` 或 staged 重置后新增的未归档文件）→ **不删**，转 `quarantined`（`unarchived_untracked`）。
  2. tracked 恢复只针对相对 baseline 有差异且已备份的路径清单，用 `git restore --source=<baselineCommit> --worktree --pathspec-from-file=- --pathspec-file-nul`（stdin NUL 分隔路径，或经临时 index 校验后的 `checkout-index --stdin -z` 等价实现）逐路径恢复，不全仓强覆盖。
  3. 只 unlink `archived=true` 且当前内容 sha256 与归档记录一致的非目录文件（`lstat` 检查、父目录 realpath 在仓内），空目录仅非递归 `rmdirSync`（`ENOTEMPTY` 即停）。**保留 `.gitignore` 忽略的 `Pods/`、`build/`、`.gradle/` 等热编译缓存**。
  4. index 对齐用 `git read-tree <baselineCommit>`（执行前确认无活进程持 `.git/index.lock`）；HEAD 用 `git switch --detach <baselineSha>` 回槽位基线；`workstation/*` 分支 ref 保留不删（不执行 `git branch -D` 删分支）。
- **健康门禁**：逐仓临时 index 算 treeHash == baseline treeHash + HEAD 符合基线 + 无本租约存活进程（start token 核对）+ 无外部构建锁冲突（`processProbe` seam）+ 无 pending `auto_stash` + 磁盘余量达标，全过才走 §10.3 原子提交。
- **`ScriptBootstrapAdapter`**：脚本路径 realpath 在槽内（绝对路径须在 `allowedExternalScripts` 白名单）+ `sha256` 实时核对（不符抛 `script_sha256_mismatch` 不执行）+ 拒 `sh -c`/`bash -c` 字符串拼接 + `cwd` 组件边界在槽内 + 最小 env 白名单（不整包继承宿主 env）+ `detached` 独立 pgid 并登记 `managed_processes`（pid/pgid/start token）；超时/非零退出/取消 → 核对 start token 后只杀本 pgid，**槽位一律转 `quarantined`（`bootstrap_script_failed`）绝不直接还池**；退出码 0 后还须核验 `.futuclient-root` 与子仓 git 有效且 `gitCommonDir` 在槽内。

### 10.7 `M3-LPB-01` 控制面与 CLI 文件归属（自动发现，不改中心文件）

- `packages/contracts/src/control/pool.ts`（`M3-LPB-01` 独有）：导出 `poolControlSpecs`，类型为 `ControlMethodSpec` 集合：`pool.list`、`pool.import`、`pool.admit`、`pool.disable`、`pool.drain`、`pool.reconcile`、`pool.inspect`。**不改 `control/registry.ts`**（由路由直接挂载 specs，避免与 `DMN-01` 链争用文件）。
- `apps/workstationd/src/routes/pool.ts`（`M3-LPB-01` 独有）：必须导出 `export function register(router, ctx): void` 供 `router-loader.ts` 自动发现；对 `poolControlSpecs` 每项调用 **`router.register(spec, handler)`**，handler 调用组合根注入的 **`ctx.pool`**（由 `M3-DMN-01` 在 `composition.ts` 创建的全局唯一 PoolRuntime，本文件不改 `composition.ts`、不自建多实例）；池 TSX 面板 UI 文件（`pool-pane.tsx`/`pool-view-model.ts`）也在 `M3-LPB-01.files` 内显式归属。
- `apps/workstation/src/commands/pool.ts`（`M3-LPB-01` 独有）：导出 `command = { name: 'pool', summary, flags, run }` 供 `bin.ts` 自动发现；二级子命令 `list/import/admit/drain/undrain/disable/quarantine/reconcile/inspect` 在文件内解析；`ctx.json` 为 true 时 stdout 只输出合法 JSON。**不改 `bin.ts` 或任何 `package.json`**（新增 `./pool`、`./control/pool` 等 13 个池/工作区子路径已预声明；此后数据管理扩展再增 4 个 `lifecycle/*` 子路径，`pool-pane` 等 UI 子路径也已预声明；全量预声明总数为 **37 个包 419 个子路径**，以 `plan/package-exports-contract.json` 为准）。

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
- **`M0-STO-02` 不依赖 `@workstation/artifacts`**：`artifact_links` 在 `001_core.sql` 归 storage 所有，`M0-STO-02` 在写 event/outbox 的同一事务内直接用参数化 SQL（owner_kind 固定字面量 `'event'`/`'outbox'`，与上表冻结常量一致）写 links，保持 `M0-STO-02` 与 `M0-ART-01` 可并行、不拉长关键路径。
- **GC 只认 `artifact_links` + `keep_until` + `graceMs`**：默认 `graceMs = 900000`（15 分钟，下限 1 分钟）；禁止在 GC 中 `LIKE '%sha%'` 扫业务 JSON 或依赖 `ref_count`（`workstation-architecture.md` 两处“引用计数”旧文案已统一修正为可达性链接）。孤儿 link 对账用 `NOT EXISTS` 小批短事务只删孤儿 link 行。
- **可逆文件隔离流程（禁止未 COMMIT 先 unlink）**：① 候选查询（无 link 且 `keep_until` 已过/NULL 且 `created_at < now - graceMs`）→ ② 先将文件同卷原子 `rename` 到 `<casRoot>/.gc-trash/<sha>` → ③ 开 `BEGIN IMMEDIATE` 短事务 `DELETE FROM artifacts WHERE sha256=?`：若并发新 link 触发外键 NO ACTION 失败或其他异常 → `ROLLBACK` 并把 trash 文件 **rename 回原路径**（计 restored）；只有 **COMMIT 成功后**才 `unlink` trash 文件 → ④ 启动时 `recoverGcTrash()` 按“DB 有行→rename 还原、DB 无行→unlink trash”自愈（覆盖四格崩溃矩阵，见专篇 §5.4）。CAS 目录 0700、所有文件 0600。
- 池滚动备份默认 `rollingTtlMs = 7d`、每槽位保留最近 `rollingKeepCount = 3` 份，解 links 后标 `pool_backups.cleaned_at` 并保留 manifest sha 审计；`pinned` 备份与 **`quarantined` 槽位的最新一份恢复备份**不被自动清理；`pool.inspect` 必须如实输出 `blobAvailable: cleanedAt === null`（已回收 blob 的备份显示不可直接恢复，不谎称可恢复）。

### 11.4 Retention、连续前缀裁剪与水位（`M1-DLC-01`）

- **热事件双触发裁剪**：默认 `hotEventsTtlMs = 14d` 之外，冻结体积/行数上限 `hotEventsMaxBytes = 3 GiB`（`3 * 1024^3`）与 `hotEventsMaxRows = 1_500_000`——时间或体积/行数**任一先到**即触发有界冷归档裁剪（连续前缀与 `context_boundary_seq` 保护规则不变；若边界挡住无法降到阈值以下只告警不越界强删）。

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

- `M1-DLC-01`（size **L**，4 WU）独有 **9 个新文件**：`packages/storage/src/lifecycle/{retention,watermarks,backup,restore-verify}.ts`、`packages/storage/test/{lifecycle-retention,backup-restore}.test.ts`，以及控制面三件套 `packages/contracts/src/control/data.ts`（`dataControlSpecs`：`data.status/sweep/archive/backup/verifyRestore/purge`）、`apps/workstationd/src/routes/data.ts`（导出 `register(router, ctx)` 用 `router.register(spec, handler)` 注册、调 `ctx.lifecycle`）、`apps/workstation/src/commands/data.ts`（导出 `command.name = "data"`，子命令 `status/sweep/archive/backup/verify-restore/purge`，走 UDS RPC 不直连 DB，`purge` 必须带 `--yes`）。**不改任何 `package.json`、迁移 SQL、`control/registry.ts`、`composition.ts`、`bin.ts`**；`dataControlSpecs` 由 `M3-DMN-01`（显式依赖 `M1-DLC-01`）合入 `registry.ts` 并通过启动方法集一致性自检。
- **依赖方向红线**：`@workstation/storage` 源码不得 import `@workstation/workspace` 或 `@workstation/artifacts`（pool 滚动保留 SQL 在 storage 内基于 `pool_backups` 表实现，解 links 通过构造函数注入的 `unlinkOwnerInTx` 端口回调由组装层接入）。池专篇 §11.2 任务统计按本轮总账更新为 154。

---

## 12. 架构一致性收口与性能稳定性冻结契约（2026-12-28 定稿）

> 本节收口多轮专项叠加产生的接缝漂移与巨表/性能稳定性隐患。配套只读机器审计脚本：`scripts/plan/audit-architecture.mjs`。

### 12.1 六处跨文档接缝最终结论

| 接缝 | 唯一冻结结论 | 机器保障 |
| --- | --- | --- |
| 仓库配置文件命名与 Schema | 唯一文件 **`.workstation.yml`**（仓库根）+ 唯一私有覆盖 `~/.workstation/projects/<hash>/project.yaml`。顶层放 `ProjectWorkspaceSpec` 字段，`ProjectProfile` 放可选顶层 **`profile`** mapping 段；M0 `M0-WSM-02` 白名单放行并原样透传 `profile`，M3 `M3-PRF-01`（`merge.ts`）Zod 校验合并；禁静默降级 `in-place-locked`；发现旧无点前缀配置名报错提示迁移 | `audit-architecture.mjs` 旧读取指令正则 + `M3-PRF-01`/`M0-WSM-02` 测试 |
| 包 `package.json` / `tsconfig.json` / `exports` 归属 | 全 Backlog **0 个包级 `/**` 目录所有权特例**；每个含 TS 源码的包目录都有任务显式持有 `package.json` 与 `tsconfig.json`；预声明契约覆盖 **37 包 / 419 子路径**（`clients/web` 为纯浏览器 `.js` 无 TS 子路径） | `audit-architecture.mjs` 逐包检查 + 跨包 `@workstation/*/...` 子路径引用 ⊆ 预声明契约 + 生成物一致性 |
| 池面板与 `data.*` 控制面落地 | 池 UI 落地为 **TSX TSP 面板** `packages/tsp-panes/src/pool-pane.tsx` + 纯函数 `pool-view-model.ts`（归 `M3-LPB-01`），`workstation pane open --kind pool` 由 `M3-LPB-01` 在 `apps/workstation/src/commands/pane.ts` 扩展（显式 `dependsOn` `M2-TSP-03`）。`data.*` RPC specs/`routes/data.ts`/`workstation data` CLI 归 `M1-DLC-01`；`poolControlSpecs` 与 `dataControlSpecs` 由 `M3-DMN-01`（显式 `dependsOn` 二者）合入 `registry.ts` 并在 `composition.ts` 注入 `ctx.pool`/`ctx.lifecycle` | `audit-architecture.mjs` UI 设计稿归属表 + Control specs 下游 `registry.ts` 可达检查 |
| RPC 鉴权与路由表单一性 | 唯一注册入口 **`router.register(spec, handler)`**（强制 requiredScope 鉴权 → request Zod → handler → response Zod + 重名抛错）；启动断言 `router.methods()` 与 `registry` 方法全集完全相等 | `M0-DMN-01`/`M0-CON-04` 接口冻结 + 契约测试 |
| Web 审批前端与 API 路径 | 唯一零依赖纯 `.js` ESM 前端 **`clients/web`（`@workstation/web-client`）**，无 React/Vite；唯一路径字面量源 **`WEB_API_ROUTES`**（`M0-CON-04` `control/core.ts`），`REMOTE_WEB_ROUTES` 为其别名；M2 `web-server` 与 M5 `web-remote` 共用同一 `clients/web` 静态托管和 `@workstation/web-server/auth` 认证助手 | `M2-WEB-01`/`M5-WUI-01`/`M5-WAP-01` parity 测试 + 主文档选型表冻结 |
| 包名与层映射 | 任务 `packages` 字段只准填 `plan/package-layers.json` 中的 `npmName`（全部 `@workstation/*`，含 `@workstation/web-client`）或根包 `@workstation/root`；层规则只认 `plan/package-layers.json`；Rust sidecar 帧协议唯一格式为 **4 字节 LE 长度 + UTF-8 JSON（≤16 MiB，大文件传路径）**；目录树无旧的独立 sidecar-client 包目录 | `audit-architecture.mjs` 包名白名单、层 DAG 无环、源码 import 扫描与主文档残留标记检查 |

### 12.2 索引与查询零全表扫（已落入预置 `001_core.sql` 并实测）

- 新增 8 个性能索引（与已有 `outbox_poll` 等并存）：`outbox_live_pending (lane, not_before) WHERE status='pending'`、`outbox_live_leased (lane, lease_expires_at) WHERE status='leased'`、`outbox_status_updated (status, updated_at)`（不用 3-of-4 IN 部分索引——实测 SQLite 部分索引蕴含推导会退回 SCAN）、`inbox_dedup_received (received_at)`、`command_receipts_status_updated (status, updated_at) WHERE status IN ('committed','failed')`、`managed_processes_ended (ended_at) WHERE ended_at IS NOT NULL`、`resource_leases_released (released_at) WHERE released_at IS NOT NULL`、`artifacts_created (created_at)`。
- `events_fts` 的 `thread_id` 改为 **FTS 可索引列**（去掉 `UNINDEXED`；`event_id` 仍 UNINDEXED），按线程搜索用列过滤短语 `thread_id : "<id>" AND (<query>)`（含连字符/下划线 ID 已在 `node:sqlite` 实测精确命中）。
- **Outbox 轮询禁 OR**：`claimOutbox` 拆成 pending 领取与 leased 过期回收两条独立预编译查询（分别命中两个 live 部分索引）在同一事务内执行合并，禁止 OR 合并查询（实测退化为全表 SCAN）。TTL 清理查询同样必须命中上述索引。
- **EXPLAIN 测试硬规则**：普通 B-tree 表热查询/轮询/TTL/GC SQL 的 `EXPLAIN QUERY PLAN` 必须含 `SEARCH` 且**不含任何表 `SCAN`**；`events_fts` 查询 SQL 必须含 `events_fts MATCH` 且计划匹配 `/VIRTUAL TABLE INDEX \d+:M/`（`M` 表示 MATCH 约束下推）。其中 001 的 12 条用例已固化进 `audit-architecture.mjs`（与 005 的 8 条及后续 006/RunService 热查询共 24 条一并检查）。

### 12.3 主线程同步数据库纪律与 SLO 统一

- **单写者进程**：主库 `workstation.db` 只由 `workstationd` 读写打开；`workstation` CLI 与外部工具只走 UDS RPC（不直连写主库）。
- **锁等待不卡事件循环**：主库 `busy_timeout = 100`（`M0-STO-01` 与 Runner 本地库 `M5-RUN-01` 同样从 5000 改为 **100**）——进程内写天然单线程串行，跨连接短暂锁在 100ms 内失败交由调用方异步 `setTimeout` 退避重试，禁止主线程在 SQLite busy handler 里睡 5 秒。
- **SLO 统一**：主线程常规单命令事务 **p95 ≤ 3ms、p99 ≤ 10ms**（CI 硬门槛 p95 ≤ 5ms 防机器噪声误杀，目标按 p95 ≤ 3ms 优化）；慢事务 >10ms 自动记日志；本机实测基线（events+FTS+head+outbox 同事务）p50=0.07ms / p95=0.12ms / p99=1.47ms。
- **FTS 与 worker**：打开库设 FTS `automerge = 2` 减小前台合并块，worker 定期增量 merge；**`DatabaseSync` 实例禁止跨 `worker_thread` 传递共享**——每个 worker 必须以 DB 路径自行 `new DatabaseSync(path)` 独立开连接；checkpoint 连接不持长读快照。单事务内 event 写入 ≤500 条，单条 outbox 内联 payload ≤256 KiB（超限存 CAS 并写 links）。
- **禁止在线全库 VACUUM**（约 2× 磁盘需求 + 长写锁）；日常靠热表裁剪后 freelist 复用维持物理大小平台期，需要物理缩容用低峰 `VACUUM INTO` 快照替换。

### 12.4 背压、容量与过载稳定性护栏

- **订阅缓冲硬上限**：单 UDS/WSS 订阅连接待推送缓冲上限 **2,000 事件或 4 MiB**（先到为准），慢消费者超限发送 `snapshot_required` 并断开/清理该订阅缓冲（`M0-DMN-01` 与 `M5-PRO-02` 强制实现测试）。
- **Outbox 退避与上限**：可重试失败 `not_before` 指数退避（1s→2s→…→**60s 封顶**）；单 lane `pending` >5,000 告警（不阻塞独立 cancel/control lane）。
- **守护进程自监控与过载熔断**：周期采集 event-loop lag、RSS、打开 FD、活跃 binding/Job、未应答 pending RPC 数并在 `workstation doctor` 输出；当 **pending RPC >5,000** 或持续 event-loop lag p99 >500ms 进入过载保护：拒新 session/新任务（`INFRA_ERROR` + `reasonCode: "daemon_overloaded"` + `retryable: true`），**cancel/control 命令始终放行**。agent 子进程退出 reject 全部 pending Promise 并清理未响应请求表。
- **逻辑表外慢增长项**：`checkpoints` 改每任务单链头 ref（`M0-WSM-01`）后，`checkpoints` 表行与 git 隐藏链头 ref 仅对“活跃任务、被证据引用或 pinned”长期保留；终态超 90d 且无引用的链删单条链头 ref（CAS 保护不碰并发）供 `git gc` 回收。

### 12.5 池释放与增量 bundle 性能冻结

池备份先查未推送 commit（`git rev-list HEAD --not --remotes`）：**无未推送 commit 的仓 `needsBundle=false` 不打 bundle**（patch + untracked 归档 + 记 commit sha 即可还原）；有未推送 commit 的仓只打 `HEAD --not --remotes` 增量 bundle（verify 后记录 `prerequisiteShas`）。清理还原前必须验证 manifest 中的 prerequisites 在本地仓对象库存在（不存在则拒绝清理进 quarantine，绝不带缺口覆盖）。已写入 `M1-LPB-01` 与数据/池专篇。

### 12.6 CI 门禁顺序

提交或大规模派工前按顺序执行（全部零第三方依赖 Node 脚本）：
1. `node scripts/plan/validate-and-render.mjs --self-test` 与 `--check`（DAG、里程碑依赖方向、无序文件所有权、生成文档新鲜度）。
2. `node scripts/plan/audit-architecture.mjs`（§12 全部机器可检项 + SQL `EXPLAIN` 零全表扫）。
3. `node scripts/design/validate-design.mjs`（流程图几何与 mockup 结构、任务 ID 真实存在）。
4. 改 HTML 时 `node scripts/design/verify-html.mjs`（隔离临时 profile 真实 Chrome E2E，零外网请求断言）。
---

## 13. 远程控制安全冻结契约（安全第一，2026-12-28 定稿）

> 本节与 §8 共同构成 M5 远程与本机 TCP Web 安全的**最高冻结契约**；若旧文字与本节冲突（例如旧默认 scope 含 `gate:resolve`、旧 cookie 名 `workstation_session` 用于 M5 生产、旧 evidence 只需 `task:read`），**以本节与已更新后的 §8 为准**。
> 完整论证、威胁模型、STRIDE/攻击树与代码示例见 [`../../architecture/remote-security-architecture.md`](../../architecture/remote-security-architecture.md)（C1–C12 控制编号一致）；一手证据见 [`../../research/remote-security-and-control-research.md`](../../research/remote-security-and-control-research.md)；运维应急与离线校验脚本见 [`../runbooks/remote-security-operations.md`](../runbooks/remote-security-operations.md)。
> **真实 Backlog 基线**：**154 个任务 / 355 WU（`S/M/L = 9 / 117 / 28`）**，全局关键路径 **53 WU（18 任务，链不变）**；预声明 exports 契约 **37 个包 / 419 个子路径**；`audit-architecture.mjs` 检查 001+005 共 39 张逻辑表与 **24 条 SQL `EXPLAIN QUERY PLAN` 零全表扫（001 12 + 005 8 + 006 热查询 4）**。

### 13.1 C1–C12 控制编号与暴露面 fail-closed（C1）

| 编号 | 名称 | 核心红线一句话 |
| --- | --- | --- |
| **C1** | Fail-closed 暴露面与监听门禁 | `assertSecureRemoteExposure` 统一启动/reload 门禁；TCP 禁 `auth none`、`funnel` 硬拒、`serve` 仍需自身认证、非 loopback 强制 TLS1.3 |
| **C2** | 浏览器入口与 HTTP 防滥用防线 | Host 精确含端口白名单、Origin/CSRF/JSON Content-Type/CSP/`__Host-` cookie、转发头剥离、限流与 5 次失败封 15min（loopback TCP 不豁免）、禁 User-Agent 判定 |
| **C3** | 强身份与抗钓鱼认证 | 32B 一次性邀请（≤10min、活跃≤4、attempts≤5、原子消费、模糊错误）、每主机独立 Ed25519 challenge（audience+role 域分隔、nonce ≤120s 单次）、WebAuthn Passkey（UV、challenge ≤2min 单次、signCount 防克隆） |
| **C4** | 发送者约束、一次性 WSS Ticket 与 TLS | DPoP RFC 9449 §4.3 十二条全验后原子写重放表；`ws_tickets` ≤30s 单次消费；URL 禁长期 token；TLS1.3 禁 `rejectUnauthorized:false` |
| **C5** | 最小 Scope、ABAC、Step-up、BOLA 与 BOPLA | 默认只读三件套、高危 gate ABAC + step-up（≤5min 绑 session+action）、`authz_version` 变更旧 session 失效且 ≤5s 断 SSE/WSS、Account 级 BOLA（跨账号 404 防枚举、无主资源仅本机认领）、`.strict()` 与 DTO 白名单与预算/项目白名单 |
| **C6** | 远程方法面收敛 | `REMOTE_ALLOWED_METHODS` 9 项 default-deny + `REMOTE_FORBIDDEN_METHOD_PATTERNS` 双保险；禁 shell/任意文件写/改 `cliPath` 配置/stdio 注册/改暴露配置/自动 merge；统一 `router.register(spec, handler)` 与 `router.methods() === registry` 自检 |
| **C7** | 跨机 Runner 双向零信任与执行隔离 | `aud='runner:<id>'` 与用户 token 隔离（禁 token passthrough）、`RUNNER_ALLOWED_METHODS`、本地 Policy、`allowedProjectRoots` realpath 围栏、剔除 `SSH_AUTH_SOCK`/`NODE_OPTIONS`/`GIT_CONFIG_*`、git hooks/ext 关闭 |
| **C8** | 凭证代理与跨机 Bundle 安全 | auth-gateway 锁死上游 origin 防 `baseUrl` 劫持与凭证回显；bundle 流式解压防 tar bomb（≤2GiB/≤5万文件/单文件 ≤256MiB）与 symlink/硬链接/PAX path 逃逸 |
| **C9** | 出站 SSRF 守卫 | `new URL` 规范化 + `net.isIP`/`net.BlockList`（含 `::/96` 但不加 `::ffff:0:0/96`）+ DNS `all:true` 全验 + pinned `lookup` 防 TOCTOU + 手动 redirect ≤3 跳复检 + `maxBytes` ≤5MiB / `timeoutMs` ≤15s |
| **C10** | 防篡改审计哈希链与 fail-closed | `remote_audit_log` 12 字段含显式 `id` canonicalJson + `prev_hash` SHA-256 链在 `BEGIN IMMEDIATE` 内原子成链；深度脱敏；high-risk 审计失败拒绝执行；支持归档锚点续验 |
| **C11** | 数据最小化、密钥生命周期与表容量控制 | 11 表索引化 TTL 分批清理（`purgeExpiredAuthRows` 每 60s ≤1000 行×50 批小事务）；审计热表 90 天归档锚点续链；私钥不入 DB/不进备份；推送默认 Hide previews；禁同源未沙箱 HTML 预览 |
| **C12** | 漏洞边界治理、安全测试门禁与锁版 | 漏洞 vs 已知非目标 triage 表；C1–C12 单测/集成/离线混沌 E2E 必过；`jose@6.3.1`、`@simplewebauthn/server@14.2.1` 精确锁版 |

**`assertSecureRemoteExposure(config)` 签名（`M5-WAP-01` 导出，`M5-DMN-01` 启动/reload 调用）**：

```ts
export function assertSecureRemoteExposure(config: {
  bindHost: string;
  unixSocketPath?: string;
  tls?: unknown;
  publicOrigin?: string;
  authMode: string;
  tailscaleMode?: 'off' | 'serve' | 'funnel';
}): void; // 违规抛错：FUNNEL_FORBIDDEN / INSECURE_EXPOSURE_REFUSED / TLS_REQUIRED_FOR_REMOTE
```

判定顺序固定：① `tailscaleMode === 'funnel'` → 抛 `FUNNEL_FORBIDDEN`；② `unixSocketPath` 非空（UDS）→ 允许 `local-owner`（外层强制父目录 0700、socket 0600）；③ TCP 且 `authMode === 'none'` → 抛 `INSECURE_EXPOSURE_REFUSED`（loopback TCP 也不豁免）；④ `tailscaleMode === 'serve'` 要求 `publicOrigin` 为 `https://` 且不豁免任何 session 校验；⑤ `bindHost` 非 loopback 或 `publicOrigin` host 非 loopback → 必须有 `tls`（`minVersion: 'TLSv1.3'`）或（非空 `trustedProxyCidrs` + `https://` `publicOrigin`），且 `publicOrigin` 必须 `https://`（仅纯 loopback 且 `allowInsecureLoopbackCookie === true` 例外）。

默认值冻结：`web-remote` 默认不启动（需 `remote.enabled: true` 或 `WORKSTATION_REMOTE_WEB_ENABLED=1`）；默认 `bindHost='127.0.0.1'`、`tailscaleMode='off'`、`trustedProxyCidrs=[]`、`authMode='pair-invite'`（推荐配 WebAuthn 后开启 Passkey）。

### 13.2 `005_remote.sql` 11 张表与迁移纪律

- 文件 `packages/storage/migrations/005_remote.sql` 已由计划预置并通过 Node v24.19.0 `node:sqlite` 在 `001_core.sql` 之上实测（`BEGIN IMMEDIATE` 重复执行幂等、`foreign_key_check` 0 违规、`integrity_check` = `ok`、邀请码与 ticket 条件 UPDATE 第二次 `changes=0`、8 条查询 `EXPLAIN` 全部 `SEARCH`）。`M5-SEC-02` 负责接入 `runMigrations` 账本与 `migration-005.test.ts` 集成校验；所有业务任务**禁止 `CREATE TABLE IF NOT EXISTS` 绕过迁移账本**。
- 11 张表清单（逻辑表总数 28 + 11 = **39**）与关键索引：
  1. `principals`：PK `id`，`account_id`（索引 `principals_account`），`kind CHECK IN ('device','runner','service','human')`，`public_key_fingerprint UNIQUE`，`public_key_jwk_json`，`credential_kinds_json` 默认 `'[]'`，`scopes_json` 默认 `'[]'`，`authz_version INTEGER NOT NULL DEFAULT 1 CHECK (>=1)`，`revocation_epoch INTEGER NOT NULL DEFAULT 0`，`last_authenticated_at`，`revoked_at`；部分索引 `(kind) WHERE revoked_at IS NULL`。
  2. `pairing_invites`：PK `token_hash`，`created_by REFERENCES principals(id)`，`account_id`，`kind_for CHECK IN ('device','human') DEFAULT 'device'`（Runner enroll 邀请 `kind_for='device'` 且 `default_scopes_json='["runner:enroll"]'`，由 Web `session/exchange` 显式拒兑），`default_scopes_json`，`expires_at`，`attempt_count` 默认 0，`max_attempts` 默认 5，`used_at`，`used_by`，`revoked_at`，`created_ip_prefix`，`created_at`；部分索引 `pairing_invites_live_expiry(expires_at) WHERE used_at IS NULL AND revoked_at IS NULL`，索引 `(created_by, created_at DESC)`。
  3. `remote_sessions`：PK `id`，`principal_id FK`，`account_id`，`token_hash UNIQUE`，`csrf_secret_hash`，`cnf_jkt`（DPoP JWK thumbprint），`auth_method CHECK IN ('pair-invite','webauthn','device-challenge','step-up-webauthn','local-owner')`，`authz_version`，`scopes_json`，`auth_time`，`last_step_up_at`，`step_up_method`，`expires_at`，`idle_expires_at`，`last_seen_at`，`revoked_at`，`created_at`；部分索引 `remote_sessions_active_exp(expires_at)`、`remote_sessions_active_idle(idle_expires_at)`（均 `WHERE revoked_at IS NULL`）、`cnf_jkt`，普通索引 `principal_id`。
  4. `ws_tickets`：PK `ticket_hash`，`principal_id FK`，`session_id REFERENCES remote_sessions(id)`，`cnf_jkt`，`scopes_json`，`expires_at`（≤30s），`used_at`，`created_at`；部分索引 `ws_tickets_live_exp(expires_at) WHERE used_at IS NULL`、索引 `session_id`。
  5. `dpop_replay_proofs`：PK `replay_key`，`expires_at`；索引 `dpop_replay_expiry(expires_at)`。
  6. `webauthn_credentials`：PK `credential_id`（base64url），`principal_id FK`，`public_key_jwk_json`（统一存 `{"format":"cose","alg":<int>,"coseBase64url":"..."}` JSON 文本），`sign_count DEFAULT 0 CHECK (>=0)`，`transports_json`，`aaguid`（仅展示不作授权依据），`created_at`，`last_used_at`，`revoked_at`；部分索引 `(principal_id) WHERE revoked_at IS NULL`。
  7. `remote_resource_owners`：PK `(resource_kind, resource_id)`（`resource_kind IN ('task','gate','evidence','thread','session_binding')`），`owner_account_id`，`created_at`；索引 `(owner_account_id, resource_kind)`；**无外键指向 `tasks`**。
  8. `remote_object_grants`：PK `(resource_kind, resource_id, grantee_account_id)`，`scopes_json`，`expires_at`，`created_by`，`created_at`；索引 `(grantee_account_id, resource_kind)`。
  9. `remote_runners`：PK `principal_id FK`，`labels_json`，`capabilities_json`，`endpoint_info_json`，`allowed_projects_json`，`runner_generation`，`status CHECK IN ('online','draining','quarantined','offline','reconciling')`，`last_heartbeat_at`，`last_seq`，`epoch`，`updated_at`；索引 `(status, last_heartbeat_at)`。
  10. `remote_audit_log`：`id INTEGER PRIMARY KEY AUTOINCREMENT`，`ts`，`actor_principal_id`，`actor_account_id`，`auth_method`，`remote_ip`，`risk_class CHECK IN ('low','medium','high') DEFAULT 'low'`，`action`，`target_kind`，`target_id`，`outcome CHECK IN ('allow','deny','error')`，`detail_json`，`prev_hash`，`entry_hash`；索引 `(ts)`、`(actor_principal_id, ts)`、部分索引 `(risk_class, ts) WHERE outcome != 'allow'`。
  11. `distributed_leases`：PK `resource_key`，`holder_principal`，`holder_generation`，`fencing_token`，`state`，`expires_at`，`updated_at`（归 `M5-SCH-02`，与本机 `resource_leases` 分离）；索引 `expires_at`。

### 13.3 C3 配对邀请与设备 challenge / WebAuthn 冻结参数

- **邀请码**：`randomBytes(32).toString('base64url')`；URL 仅放 fragment `#t=<token>`，前端 `history.replaceState` 立即抹除；DB 只存 `sha256(token)` hex；`MAX_INVITE_TTL_MS = 600_000`（10 分钟硬上限）；单 `created_by` 活跃（`used_at IS NULL AND revoked_at IS NULL AND expires_at > now`）邀请数 **< 4 才允许再建**（即上限 4）；`max_attempts = 5`；创建时 `requestedScopes ⊆ creator.scopes`。
- **原子消费 SQL（必须检查 `changes === 1`）**：

```sql
UPDATE pairing_invites
   SET used_at = ?, used_by = ?
 WHERE token_hash = ?
   AND used_at IS NULL
   AND revoked_at IS NULL
   AND expires_at > ?
   AND attempt_count < max_attempts;
```

  失败计数 SQL：`UPDATE pairing_invites SET attempt_count = attempt_count + 1 WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL AND attempt_count < max_attempts`。
  在同一 `BEGIN IMMEDIATE` 事务内先校验创建者 `principals.revoked_at IS NULL` 且 `invite.default_scopes_json` 每个 scope 仍 ⊆ 创建者当前 `scopes_json`（创建者被撤销或降权时未消费邀请同步失效）；`session/exchange` 另拒 `default_scopes_json` 含 `runner:enroll` 的 Runner 专用邀请。
  所有失败统一抛 `INVITE_INVALID_OR_EXPIRED`（HTTP 401 相同响应体），未知 token 做 dummy sha256 防计时枚举。消费与建 principal/session 同事务提交或回滚。
- **Web `session/exchange` 结果**：session token `randomBytes(32)`（DB 只存 sha256）；新 session scopes = `invite.default_scopes_json`（未显式指定时为 `DEFAULT_REMOTE_SCOPES`）∩ 邀请允许范围，**绝不读 exchange body 里的 scopes**（body schema 只有 `{ token }`）；session 绝对 TTL ≤ 8h、idle TTL ≤ 15min（纯只读 session 可配 idle ≤ 1h）；节流更新 `last_seen_at`/`idle_expires_at`（距上次 >30s 才写库）。
- **设备 Ed25519 challenge**：签名串 `workstation-auth-v1\n<role>\n<audience>\n<nonce>\n<exp>`；`role` ∈ `control-device | runner | human-browser`；`audience` ∈ `'workstation-control'` 或 `'runner:'+runnerId`；`ttlMs` ≤ `120_000`；nonce 为 32B 随机，服务端缓存原子删除保证单次使用。
- **WebAuthn**：`@simplewebauthn/server@14.2.1`；`rpID` 纯域名无端口/scheme，`expectedOrigins` 精确 origin 字符串全等（禁通配/startsWith）；challenge 由服务端生成并按 `challengeKey`（绑 session+purpose）存储，TTL ≤ `120_000`ms，`finish*` 原子取出即删；注册校验 `origin`/`rpIdHash`/`UP`（`attestationType: 'none'` 默认）；step-up 强制 `userVerification: 'required'`（UV=1）。**`signCount` 防克隆**：`signCount > 0 || newCounter > 0` 时必须 `newCounter > signCount`，否则拒绝并立即把该 `credential_id` 行 `revoked_at` 置位 + 写 `riskClass:'high'` 审计；两者皆 0 允许并记录。绑定新 Passkey（`webauthn/register/options` 与 `verify`）对非 `uds-owner` 远程请求强制要求已有近 5min UV step-up 或本机 owner 批准。

### 13.4 C2 HTTP/浏览器安全矩阵与限流封禁冻结表

- **中间件固定顺序**：剥伪造头（`X-Forwarded-*`/`Forwarded`/`X-Real-IP`/`Tailscale-*`，仅 `remoteAddress ∈ trustedProxyCidrs` 时采信代理 IP/scheme，`trustedProxyCidrs` 默认 `[]`）→ **Host 精确含端口白名单**（`Host` 单值、小写归一、缺省端口按 scheme 补齐后与 `allowedHosts` 全等比对，禁后缀匹配，缺失或不符 400/403 + `Connection: close`）→ 限流/封禁检查 → session 有效性（`revoked_at IS NULL`、`expires_at > now`、`idle_expires_at > now`、`principals.revoked_at IS NULL`、`session.authz_version = principals.authz_version`）→ 非 GET/HEAD 强制 `Origin` 存在且精确等于期望 origin（拒 `null`、拒缺失；有 `Sec-Fetch-Site` 时 `cross-site` 拒）→ 除 `exchange` 外强制 `X-CSRF-Token` 哈希 `timingSafeEqual` 比对与 mutation `Idempotency-Key`（长度 8..128，服务端键 `sha256(principalId + ':' + key)`）→ 非 GET/HEAD 强制 `Content-Type` media type 精确为 `application/json`（否则 415）→ body ≤ 256KiB（超出 413 并断 socket）→ DPoP/step-up → scope + 动态 payload scope → BOLA/BOPLA → handler → 审计。
- **公开免 session 路径白名单**：仅静态公开登录资源（`/`、`index.html`、`styles.css`、白名单 `/src/*.js`）与 `POST /api/v1/session/exchange`；其余 `/api/v1/*` 全部要求有效 session。
- **Cookie 精确串**：
  - 生产/HTTPS：`__Host-workstation_session=<token>; Secure; HttpOnly; Path=/; SameSite=Strict`（禁 `Domain`）。
  - 仅 `allowInsecureLoopbackCookie===true` 且 loopback 本地测试：`workstation_local_session=<token>; HttpOnly; Path=/; SameSite=Strict`（绝不输出无 `Secure` 的 `__Host-` cookie）。
  - M2 本机 `web-server` loopback 默认：`workstation_session=<token>; HttpOnly; Path=/; SameSite=Strict`。`buildSessionCookie` 遇 `__Host-` 前缀强制带 `Secure; Path=/`。
- **安全响应头精确 CSP**（`M2-WEB-01` 与 `M5-WAP-01` 同源）：

```text
default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'
```

  并带 `X-Frame-Options: DENY`、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer`、`Cache-Control: no-store`（HTTPS 另加 `Strict-Transport-Security: max-age=31536000; includeSubDomains` 与 `Cross-Origin-Opener-Policy: same-origin`）。禁跨源 CORS 放行头；不在同源渲染未沙箱 HTML（一律 `textContent` 转义；如未来预览须独立沙箱 origin 或 `<iframe sandbox="">` 且无 `allow-same-origin`）。
- **禁 `User-Agent` 信任分支**（测试静态扫描源码）；`Origin`/`CSRF`/`Host` 失败 TCP 连 loopback 一样限流封禁。
- **`REMOTE_RATE_LIMITS` 冻结数值表（`M5-RAT-01`）**：

| 键/动作 | 维度 | 默认阈值 | 触发结果 |
| --- | --- | --- | --- |
| 握手/challenge | `ip` | 20/min，burst 5；未认证并发每 IP ≤16；握手超时 5s | 429 / WSS close；超时 terminate |
| `session/exchange` 速率 | `ip` | 10/min，burst 5 | 429 + `Retry-After` |
| `session/exchange` 连续失败封禁（`AuthFailureTracker`） | `ip`（含 `127.0.0.1`） | 连续失败 ≥5 次封 15min（`now + 900_000`），成功清零 | 封禁期 429；UDS `channelKind==='uds-owner'` 显式豁免（绝不按 IP 判 owner） |
| 密码备选模式（显式开启才可用） | 全局+IP | bcrypt cost=12、≤72B；3 次失败后 500ms→5s 指数退避；并发验证 2、队列 16 | 满队列直接 429；改密立即 `authz_version+1` 断旧连 |
| `gate:resolve` | `principal`+`session` | 60/min，burst 20 | 429 |
| `task:submit` | `principal` | 10/min，burst 3 | 429 |
| `task:steer` / `task:interrupt` | `principal` | 30/min，burst 10 | 429 |
| WSS 入站 | `connectionId` | 100 msg/s、burst 500、单帧 ≤ `1_048_576`（1 MiB） | 超大小 close 1009，超速 close 1008 |
| `SubscriptionBudget` 出站 | `connId` / `principal` | 60s ≤20MB 或 ≤2000 帧；每 principal 并发订阅 ≤8 | `throttle` 或 `disconnect` |
| Runner 入站遥测 / 单任务上传 | `runner` / `task` | 200 msg/s burst 1000 / 累计 ≤5 GiB 可配 | 限速或配额拒绝 |

### 13.5 C4 DPoP 十二条、一次性 WSS Ticket 与独立安全路由

- **DPoP（`M5-SEC-03` `packages/web-remote/src/dpop.ts`）**：用 `jose@6.3.1` 严格实现 RFC 9449 §4.3 十二条 MUST：① `DPoP` header 恰好 1 个（`extractSingleDpopHeader` 拒数组/逗号拼接多值）；② 单格式良好 compact JWS；③ 必需 claims `jti`（非空 ≤128）、`htm`、`htu`、`iat`（整数秒）；④ `typ === 'dpop+jwt'`；⑤ `alg` 白名单**仅 `ES256`、`EdDSA`**（拒 `none`、`HS256/384/512`）且与 JWK 类型匹配；⑥ `jose.importJWK` 公钥验签通过；⑦ `jwk` 不得含 `d`/`p`/`q`/`dp`/`dq`/`qi`/`oth` 私钥成员；⑧ `htm` 大写后与请求 method 全等；⑨ `htu` 剥 query/fragment 并规范化 scheme/host/默认端口/pathname 后与期望 URL 全等（期望 origin 取 `expectedOrigins` 白名单或已过 Host 白名单的 origin，**绝不盲信原始 `Host` header**）；⑩ 配置 `nonceProvider` 时 `nonce` 匹配并单次消费；⑪ `iat` 窗口 `[now - 60_000, now + 30_000]`；⑫ 传 `accessToken` 时 `ath === base64url(sha256(accessToken))` 且若给 `expectedJkt` 则 `jkt === expectedJkt`。DPoP 只做 sender-constraining，**必须同时校验 `remote_sessions` 有效**，不可单独当身份认证。
- **重放原子消费顺序（先验后消费，防预烧 `jti`）**：十二条全部通过后才执行：

```sql
INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?);
-- replay_key = base64url(sha256(jkt + ':' + jti))，expires_at = now + iatMaxAgeMs + maxClockSkewMs（默认 now + 90_000）
```

  捕获唯一约束冲突（`SQLITE_CONSTRAINT_PRIMARYKEY`/`SQLITE_CONSTRAINT_UNIQUE`）抛 `DpopError('replay')`；禁用 `INSERT OR REPLACE` 与先插后验。所有 `DpopError` 对外统一 401 + `WWW-Authenticate: DPoP error="invalid_token"`，具体 `code` 只进内部审计。
- **一次性 `ws_tickets`**：由已认证 session（需 DPoP 若绑定 `cnfJkt`）调 `POST /api/v1/security/ws-ticket` 铸 32B ticket（DB 存 `ticket_hash`），TTL ≤ `30_000`ms；WSS 升级经子协议/header 提交（推荐子协议，不放在 URL query；`URL` query 中 `token=` 不作认证凭证）；原子消费 SQL：

```sql
UPDATE ws_tickets SET used_at = ? WHERE ticket_hash = ? AND used_at IS NULL AND expires_at > ?;
```

  `changes===1` 后再查关联 `remote_sessions`/`principals` 未撤销且 `authz_version` 一致才允许升级；升级不授予额外权限，后续每条消息仍查 scope/白名单/BOLA。Runner 走 `/ws/runner` Ed25519 challenge（`audience='runner:<runnerId>'`），不用 `ws_tickets`。
- **`REMOTE_SECURITY_ROUTES`（`M5-SEC-02` 导出，独立于 `WEB_API_ROUTES`）**：

| 键 | 方法 + 路径 | 保护要求与说明 |
| --- | --- | --- |
| `wsTicket` | `POST /api/v1/security/ws-ticket` | 有效 session + CSRF/Origin + DPoP（若绑 `cnfJkt`）→ 返回 `{ ticket, expiresAt }` |
| `stepUpChallenge` | `POST /api/v1/security/step-up/challenge` | 有效 session → 返回 WebAuthn assertion options（`userVerification: 'required'`），challenge ≤2min 单次 |
| `stepUpVerify` | `POST /api/v1/security/step-up/verify` | 验证 assertion（UV+origin+challenge 单次+signCount）→ 更新 `last_step_up_at` 并返回 ≤5min step-up token |
| `webauthnRegisterOptions` | `POST /api/v1/security/webauthn/register/options` | 远程请求需近 5min UV step-up 或本机 owner 批准；返回注册 options |
| `webauthnRegisterVerify` | `POST /api/v1/security/webauthn/register/verify` | 校验后写 `webauthn_credentials`（COSE 公钥 JSON），记 `high` risk 审计 |
| `sessions` | `GET /api/v1/security/sessions` | 只返回 `principal_id === session.principalId` 的本主体会话列表（DTO 白名单） |
| `sessionRevoke` | `DELETE /api/v1/security/sessions/:id` | 只能撤销本 `principal_id` 的 session（跨 principal 返回 404）；立即生效并 ≤5s 断 SSE/WSS |

  配套 `remoteSecurityApiPath(kind, params?)`（参数 `encodeURIComponent`）。`remoteControlSpecs` 9 个 RPC spec 与 `REMOTE_ALLOWED_METHODS` 集合一一对应；测试断言 `REMOTE_WEB_ROUTES` 与 `WEB_API_ROUTES` 深相等、`REMOTE_SECURITY_ROUTES` 键不与 `WEB_API_ROUTES` 重叠。

### 13.6 C5 Scope、Step-up、撤权传播、BOLA 与 BOPLA 冻结规则

- **Scope 展开与矩阵**：`task:control` 鉴权时展开为 `task:steer` + `task:interrupt`；无 `*` 通配；`grantScopes` 请求 scopes ⊆ 调用者 scopes。
- **Gate 审批 ABAC**：`riskClass`（服务端 gate 属性，非 body 字段）为 `low`/`medium` 需 `gate:resolve`；`high` 需 `gate:resolve:high` 且 `authVerifierPort.assertStepUp` 通过；先过 BOLA 再执行；`actorPrincipalId` 永远取 `session.principalId`。
- **Step-up（`M5-SEC-03` `step-up.ts`）**：常量 `STEP_UP_WINDOW_MS = 300_000`（5min 硬上限）；`assertRecentStepUp` 要求 `session.last_step_up_at` 非空且 `now - last_step_up_at ∈ [-30_000, min(maxAgeMs, 300_000)]`；`last_step_up_at` 只由 Passkey UV 验证成功写入（邀请码兑换不写）。`issueStepUpToken` 用进程内存 `randomBytes(32)` 密钥做 HMAC-SHA256（重启即失效），payload 含 `{ sessionId, principalId, actionKey, iat, exp }` 且 `exp - iat ≤ 300_000`，验证用 `timingSafeEqual` 且 `sessionId`/`principalId`/`actionKey` 精确全等（防跨 session/跨动作搬运）。
- **改权与撤销传播**：`grantScopes`（`admin:pair` + step-up，禁 `targetPrincipalId === actorPrincipalId`）更新 `principals.scopes_json` 并 `authz_version + 1`；旧 session 因 `session.authz_version ≠ principal.authz_version` 下次请求立即 401，且服务端通过内部撤销广播 + ≤2s 兜底轮询保证活跃 SSE/WSS **≤5 秒**内关闭。`principals.revoked_at` 同理立即全失效。`remote.device.revoke` 撤他人设备需 step-up；`sessionRevoke` 撤自己 session 只需本人 session 认证。
- **BOLA（`ResourceAclPort`）**：有效权限 = `session.scopes` 过接口 scope ∧ 对象可见性（`remote_resource_owners.owner_account_id === session.accountId` OR 有效未过期 `remote_object_grants` 且 grant `scopes_json` 覆盖动作 scope）。**跨账号访问统一返回与真不存在逐字节一致的 404**（同时写 `outcome='deny', risk_class='medium'` 审计，防枚举）。列表在 SQL `WHERE` 层按账号过滤（禁全量查出内存 filter）；SSE/`remote.sync.subscribe` 事件流同样按 `resourceAcl` 过滤，无归属全局系统事件只发 `local-owner`。**无主资源只允许 `channelKind==='uds-owner'` 惰性认领**写归属，远程请求返回 404 且不写归属。证据类访问先经 Domain Port 解析所属 `taskId` 并按 `task` 归属鉴权（避免每个 artifact 一行撑大 owner 表）。归属只写冗余 `owner_account_id` 主键点查。
- **BOPLA**：所有请求 body/query 与 RPC request Zod **`.strict()`**；`POST /api/v1/tasks` 仅接受 `{ title, objective, projectRef, constraints?, budget? }`，`projectRef` 必须在服务端 `allowedProjectRefs` 白名单（拒裸路径），预算按 `serverBudgetCeiling` 夹紧并返回 `appliedBudget`；响应一律手工 DTO 白名单投影，**禁 `...row` 展开 DB 行**，测试断言不含内部绝对路径。

### 13.7 C6 远程方法面白名单与 Router 纪律

- `REMOTE_ALLOWED_METHODS`（`M5-SEC-02` 导出）精确等于以下 9 个字面量：`['remote.invite.create', 'remote.invite.revoke', 'remote.device.list', 'remote.device.revoke', 'remote.principal.grantScopes', 'remote.runner.list', 'remote.runner.quarantine', 'remote.runner.resume', 'remote.sync.subscribe']`（测试断言与 `remoteControlSpecs` 方法名集合相等）。`remote.invite.create` 额外强制 scopes ⊆ creator；`grantScopes`、`runner.quarantine`、`runner.resume` 额外强制 step-up；`runner.list` 需 `runner:read`；`remote.sync.subscribe` 需 `task:read`。
- `REMOTE_FORBIDDEN_METHOD_PATTERNS` 双保险正则数组（即使误加白名单也拒）：终端/shell/exec/spawn、`fs.write/delete/rm` 等写删、`config.apply/set/patch/write`、`cliPath`/`binaryPath`、改监听/`funnel`/`serve`/`auth.mode`、自动 merge/force-push、`pool.import`/`pool.admit`/`data.purge`/`data.backup`/`data.sweep` 等本机治理操作。`isRemoteMethodAllowed(method)` = `method ∈ REMOTE_ALLOWED_METHODS` 且不命中任何 `REMOTE_FORBIDDEN_METHOD_PATTERNS`；`assertRemoteMethodAllowed` 违规抛错。
- 远程 WSS `cmd` 调用未在白名单内的 `method` 一律拒绝（错误码 `METHOD_NOT_ALLOWED_FOR_REMOTE`），**绝不透传给内部 `ControlRouter`**；HTTP `/api/v1/*` 无通用 method 透传，只调注入 Domain Port。本机 `uds-owner` 豁免 `REMOTE_ALLOWED_METHODS` 但仍有 `requiredScope` 与 Zod 校验。所有 RPC 仍只通过 **`router.register(spec, handler)`** 挂载，启动自检 `router.methods()` 与 `registry` 方法集一致（见 §6.2/§12）。

### 13.8 C7 Runner 双向零信任与 C8 凭证代理 / Bundle 参数冻结

- **Runner audience**：Runner 只接受 `aud === 'runner:'+ownRunnerId`（或一次性 enroll audience 专用握手）的凭证；`aud='workstation-control'` 用户 Web token 在 Runner 一律拒绝（禁 token passthrough）。Control WSS 连接强制 TLS 校验 + pin CA/指纹，指纹非预期变化抛 `PEER_IDENTITY_CHANGED` 拒发签名/凭证。
- **`RUNNER_ALLOWED_METHODS`（`M5-RUN-03` 导出）**：`['session.open', 'session.send', 'session.interrupt', 'session.request', 'session.respond', 'session.close']`——除此之外一律拒。Runner 本地独立执行 PolicyEngine（远端参数不能关 Policy 或抬高自动批准级别）。
- **路径 realpath 围栏**：`allowedProjectRoots` 本地配置（禁 `/` 与纯 home 根），全部转 canonical realpath；目标路径用“最近已存在祖先 `realpath` + 剩余相对段”解析后经 `path.relative` 段边界判定包含（`rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel))`），拒 symlink 逃逸。
- **子进程 env 白名单**：不从 `process.env` 全量继承；显式剔除/永不放行 `SSH_AUTH_SOCK`、`SSH_AGENT_PID`、`NODE_OPTIONS`、`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_*`/`GIT_CONFIG_VALUE_*`、`LD_PRELOAD`、`DYLD_INSERT_LIBRARIES`、`DYLD_LIBRARY_PATH`、`BASH_ENV`、`PYTHONSTARTUP` 及未显式配置的代理变量；git 远端凭证用任务隔离 `GIT_ASKPASS`/`http.extraHeader` 临时注入，`GIT_CONFIG_GLOBAL` 指向受控最小配置，`GIT_TERMINAL_PROMPT=0`、`GIT_CONFIG_NOSYSTEM=1`。
- **git 命令固定安全参数**：`git -c core.hooksPath=/dev/null -c protocol.ext.allow=never -c protocol.file.allow=user -c core.fsmonitor=false ...`（防 `.git/hooks` 与 `ext::` 投毒）；项目脚本批准按完整命令文本 + digest，执行前最后重算比对。SSH 引导强制 `-o ForwardAgent=no -o StrictHostKeyChecking=yes`，enroll secret 用 0600 `--enroll-token-file` 传递（不进 argv，消费后即删）。
- **auth-gateway（`M5-XFR-03`）**：`upstreamBaseUrl` 只来自本地配置且 origin ∈ `allowedUpstreamOrigins`；客户端 body/header 的 `baseUrl`/`x-base-url`/`apiBase` 等一律忽略或 400；出站 path 白名单（如 `/v1/messages`/`/v1/chat/completions`/`/v1/responses`），拒 `//` 与绝对 request-target；`redirect: 'manual'` 不跟随跨 origin；剥入站 `Authorization`/`x-api-key`/`proxy-authorization`/`cookie`/`host`/`origin` 后注入真 key；上游响应流做真 key 子串滑窗替换 `[REDACTED]` 且不转发 `set-cookie`；`maxConcurrency` 默认 4（队列 ≤16）、`requestTimeoutMs` 默认 `120_000`、客户端断开 abort 上游。
- **WorkspaceBundle 导入（`M5-XFR-01`）**：默认 `maxFileBytes = 268_435_456`（256MiB）、`maxTotalBytes = 2_147_483_648`（2GiB）、`maxFiles = 50_000`；流式解析 tar，typeflag 仅允许 `'0'`/`'\0'`/`'5'`，**拒绝软/硬链接（typeflag `1`/`2`）、设备/FIFO 及 PAX path/linkpath 覆盖扩展头**；拒绝对路径、`..` 段、反斜杠、盘符、NUL；写文件 `'wx'` 且权限 `0o600 & mode`（目录 `0o700`，屏蔽 setuid/setgid 位）；目标目录由 Runner 调度器在 `allowedProjectRoots` 下生成（非远程直接传任意路径）；解压字节实时计数超限立即中止并清理本次临时产物；最后校验 manifest `sha256` 与 `computeTreeHash`。

### 13.9 C9 出站 SSRF 守卫冻结规则（`M5-SEC-03` `ssrf-guard.ts`）

- 导出 `createDefaultBlockList()`、`assertSafeOutboundUrl(rawUrl, opts?)`、`createPinnedLookup(pinned)`、`safeOutboundFetch(rawUrl, init?)`（只用 `node:url`/`node:net`/`node:dns/promises`/`node:http`/`node:https`，零新增依赖）。
- **BlockList 实测冻结配置（Node v24.19.0 实测结论）**：
  - IPv4 `addSubnet(..., 'ipv4')`：`0.0.0.0/8`、`10.0.0.0/8`、`100.64.0.0/10`、`127.0.0.0/8`、`169.254.0.0/16`、`172.16.0.0/12`、`192.0.0.0/24`、`192.168.0.0/16`、`198.18.0.0/15`、`224.0.0.0/4`、`240.0.0.0/4`。
  - IPv6 `addSubnet(..., 'ipv6')`：`::/96`（覆盖 `::` 与 IPv4-compatible `::7f00:1` 等——实测 BlockList 不自动解映射该形式，`::/96` 可拦且不碰 `::ffff:` 段）、`fc00::/7`、`fe80::/10`、`ff00::/8`。
  - **绝不加 `::ffff:0:0/96` 整段**：BlockList 内建对 `::ffff:` 自动解映射（不配该段时 `::ffff:127.0.0.1` 命中 IPv4 `127/8` 返回 `true`、公网 `::ffff:8.8.8.8` 返回 `false`）；实测加了 `::ffff:0:0/96` 会把公网 `::ffff:8.8.8.8` 也拦成 `true`。
- **URL/DNS/连接流程**：`new URL` 规范化（自动归一 `0x7f000001`、整数、八进制）；默认仅 `https:`（`http:` 只在 `allowHttpLoopback===true` 且解析 IP 全 loopback 时允许）；拒 `file:`/`gopher:`/`data:`/`javascript:`；`url.hostname` 去 `[]` 后 `net.isIP` 判 IP 直接查 BlockList，域名查 `dnsLookup(host, { all: true, verbatim: true })` 全部记录任一命中 BlockList 或空记录即拒；`allowlistHosts` 仅支持精确小写全等或带前导点的后缀（`host === d` 或 `host.endsWith('.' + d)`，禁裸 `endsWith(d)`），只豁免私网拦截不豁免协议限制；建连必须用 `http(s).request` 的 `lookup: createPinnedLookup(pinnedAddresses)`（不重查 DNS 防 TOCTOU）且 `servername` 保留域名做 SNI/证书验证；手动处理 301/302/303/307/308（≤3 跳，每跳重新全量校验，非 loopback 禁 https→http 降级，跨 origin 剥凭证头）；响应流超 `maxBytes`（默认 5MiB）立即 destroy，总超时 `timeoutMs`（默认 15s）abort。

### 13.10 C10 审计哈希链精确公式、脱敏与 fail-closed

- **哈希链算法（`M5-RAT-01` `AuditLogger`，已在 `node:sqlite` 实测脚本核对）**：在 `BEGIN IMMEDIATE` 内读尾行 `SELECT id, entry_hash FROM remote_audit_log ORDER BY id DESC LIMIT 1`：无行则 `id = 1`、`prev_hash = '0'.repeat(64)`；有行则 `id = last.id + 1`、`prev_hash = last.entry_hash`（表被归档清空后首行从 `<stateDir>/audit-chain-anchor.json` 读取 `nextExpectedId`/`prevHash` 衔接）。`detail_json = canonicalJson(redactAuditDetail(entry.detail ?? {}))`（**canonical 后的 JSON 字符串原文**）。构造 12 键 `payload = { id, ts, actor_principal_id, actor_account_id, auth_method, remote_ip, risk_class, action, target_kind, target_id, outcome, detail_json }`（缺省键一律 `null`，`risk_class` 默认 `'low'`），`canonicalJson` 对键按码元字典序递归排序、无空白、UTF-8；`entry_hash = sha256Hex(prev_hash + '\n' + canonicalJson(payload))`；显式带 `id` INSERT 14 列后提交。
- **脱敏 `redactAuditDetail`**：键名小写去 `_`/`-` 后含 `token|secret|password|passwd|authorization|cookie|dpop|proof|privatekey|spki|credential|csrftoken|apikey|sessionid` → `'[REDACTED]'`；字符串形似 JWT（`eyJ...` 三段）、含 `-----BEGIN ` 或 `workstation-gw-` 前缀长 token 同样替换 `'[REDACTED]'`；`http(s)://` 字符串剥 query 只留 `origin + pathname`；单字符串 ≤512 字符、数组 ≤50 项、深度 ≤6、循环引用保护；脱敏异常 fallback 固定 `'{"redactionError":true}'` 绝不回退写原文。
- **fail-closed**：`riskClass === 'high'` mutation 在审计写失败时**中止业务执行**（`runAuditedMutation` 同事务或先落意图审计）；deny/只读审计失败降级为指标计数 + stderr 摘要（不阻塞拒绝动作与普通只读可用性）。审计只记 mutation/认证/越权/管理/证据下载事件，普通轮询 GET 与 SSE 每帧不逐行写（防表膨胀）。
- 导出 `verifyAuditChain(db, { fromId?, toId? }?)` 在线校验；Runbook §6 提供支持 `--anchor-file`/`--anchor-id`+`--anchor-hash` 的零依赖只读离线脚本（已实测改行 exit 3、删行 exit 2、干净 exit 0）。

### 13.11 C11 生命周期清理归属与周期（闭环无主表零遗留）

- **`purgeExpiredAuthRows(now?)`（归 `M5-SEC-03` 实现）**：清理过期 `dpop_replay_proofs`、过期 `ws_tickets`、终结超 24h 的 `pairing_invites`，以及过期/撤销超 7 天的 `remote_sessions`（**清理过期 session 前同事务先删这些 session 关联的 `ws_tickets`** 以满足 `ws_tickets.session_id` FK `NO ACTION`）。全部用 `DELETE ... WHERE rowid IN (SELECT rowid ... WHERE <索引列条件> LIMIT 1000)` 分批小事务，每张表单次调用最多 50 批（≤5 万行/次），单轮耗时受控不卡主线程。
- **调度归属（`M5-DMN-01`）**：在 `remote-composition.ts` 注册每 **60 秒**执行一次的周期任务（`setInterval` 调 `.unref()`，启动后约 5s 先跑一次），退出时清理句柄。测试断言清理 SQL `EXPLAIN QUERY PLAN` 无 `SCAN `。
- **`remote_audit_log` 归档（热表默认保留 90 天）**：超期先导出 `.jsonl.gz` 到冷存储并记录 `archiveSha256` 与最后一条 `(archivedThroughId, lastArchivedEntryHash)` 写入 `audit-chain-anchor.json`，再按主键 `WHERE id IN (SELECT id FROM remote_audit_log WHERE id <= ? LIMIT 5000)` 小批删除；在线下一行通过锚点文件续链不断链。
- 私钥目录 `keys/` **不进默认数据快照备份**；推送通知默认不含任务标题/代码详情（Hide previews）。

### 13.12 C12 依赖锁版、文件所有权与组合根注入职责

- **第三方依赖精确锁版（`M5-WAP-01` 独占 `packages/web-remote/package.json` 与 `tsconfig.json`）**：`"dependencies"` 含 `"@workstation/contracts": "workspace:*"`、`"@workstation/web-server": "workspace:*"`、`"jose": "6.3.1"`、`"@simplewebauthn/server": "14.2.1"`（精确版本，不用 `^`/`~`）。
- **`exports` 预声明**：`plan/package-exports-contract.json` 中 `packages/web-remote` 含 8 个子路径 `./server`、`./router`、`./session`、`./handlers`（`M5-WAP-01` 4 个 src）与 `./dpop`、`./webauthn`、`./step-up`、`./ssrf-guard`（`M5-SEC-03` 4 个 src），`M5-WAP-01` 建 `package.json` 时一次性全部写入。
- **`M5-SEC-03` 精确 `files`（6 个，不碰 `M5-WAP-01` 文件）**：
  - `packages/web-remote/src/dpop.ts`、`packages/web-remote/src/webauthn.ts`、`packages/web-remote/src/step-up.ts`、`packages/web-remote/src/ssrf-guard.ts`
  - `packages/web-remote/test/dpop-stepup.test.ts`、`packages/web-remote/test/ssrf-webauthn.test.ts`
  - `M5-SEC-03` `dependsOn: ['M5-SEC-01', 'M5-SEC-02', 'M5-RAT-01', 'M5-WAP-01']`，`size: 'L'`（3 个 checkpoints），`priority: 'P0'`，`packages: ['@workstation/web-remote']`，`gateKind: 'unit'`；只用 `jose`/`@simplewebauthn/server`/Node 内置模块与最小结构化 `SqliteDbLike` 接口，不 import `@workstation/storage`/`@workstation/protocol`（`web-remote` 层依赖白名单保持 `['@workstation/contracts', '@workstation/web-server']` 不变）。
- **解耦与组合根接线（DIP）**：`M5-WAP-01` 的 4 个 `src/*.ts` 不 import `M5-SEC-03` 文件——通过 `AuthVerifierPort`（`verifyDpop`、`assertStepUp`）、`SecurityOpsPort`（7 个安全端点实现）与 `ResourceAclPort` 构造注入解耦；**`M5-DMN-01`（`dependsOn` 已含 `'M5-SEC-03'`）在 `apps/workstationd/src/remote-composition.ts` 统一 import `@workstation/web-remote/dpop`、`/webauthn`、`/step-up`、`/ssrf-guard` 与 `@workstation/web-remote/server` 组装上述 Port 实现并注入 `startRemoteWebServer`**，启动先调 `assertSecureRemoteExposure` 再注册 `purgeExpiredAuthRows` 周期清理。
- **本机与远程共用纪律**：`M2-WEB-01`（`packages/web-server`）实现同源 Host/Origin/CSRF/CSP/loopback 失败限流与禁 UA 判定，并让 `requireCookieAndCsrf`/`buildSessionCookie` 支持可选 `cookieName` 参数；M5 远程安全改动不改变本机 UDS `local-owner` 流畅体验，也不绕过 `M2-POL-03` `resolveGate` 幂等审批状态机与 `M5-SCH-02` fencing 账本。

## 14. M0 后性能与流式硬化补充冻结（2026-12-28）

- **Control 方法集扩展**：`coreControlSpecs`（同步进入 `registry` 与 `workstationd` 路由自检）新增第 12 个方法 **`live.subscribe`**（`local:read` scope，`kind: 'subscription'`）。其余 11 个核心方法的请求/响应 schema 不变。
- **Live-only 流式帧不变量**：`LiveStreamFrame`（`@workstation/contracts/control/core` 的 `LiveStreamFrameSchema`）只允许 3 种 `kind`：`message_delta`、`tool_progress`、`gap`；公共字段仅 `bindingId`/`occurredAt`/`runId?`，**不得携带账本 `seq`**。`message_delta`/`tool_progress` **永不写 `events` 表、永不进 `project`**；持久化与断线补拉仍唯一走 `events.subscribe`。
- **LiveStreamHub 资源与背压红线**：默认窗口 **35ms** 合并（30–50ms 区间内），窗口 timer `.unref()` 且空闲无 timer；单订阅默认上限 **256 帧 / 256 KiB**，队尾同流键可二次合并；超限丢旧帧并发 `gap` 控制帧通知客户端重拉快照；取消订阅、UDS 客户端断连、daemon `stop()` 必须释放缓冲并使订阅计数归零。
- **增量投影与热查询索引**：`006_hot_query_indexes.sql` 固定使用 **版本 6**（2/3/4/5 分别为 `002_context`/`003_workflow_verification`/`004_forge`/`005_remote` 预留），只含 `session_bindings_task_updated` 与 `worktrees_owner_updated` 两个索引（0 新表、逻辑表仍为 39）。运行期 `tasks` SQL 投影只写脏 taskId（启动重建除外）；`RunService` 重复 SQL 统一走 `prepared()` 语句缓存。`audit-architecture.mjs` EXPLAIN 门禁总用例数为 **24 条**。
- **Rust 形态收口**：M3–M5 **只构建 `workstation-native-worker` sidecar，不构建 NAPI `.node` addon**，`pnpm-workspace.yaml` `allowBuilds` 不新增原生编译包例外；sidecar 帧仍固定 4 字节 LE 长度 + UTF-8 JSON（≤16 MiB，大文件传路径）。
- **Luau bridge 资源红线**：`workstation bridge stdio` 每个 Tern host 插件上下文 **最多 1 个实例**，1 条 UDS 连接多路复用全部 block 订阅；推送 Luau 的单次 `model` / `save()` payload **≤ 64 KiB**；bridge stdin EOF 时只能自行清理退出，绝不关闭 Core 或 agent 子进程。
- **质量门禁基线**：`node scripts/ci/run-local-gates.mjs --with-integration` 固定包含第 9 步 **`m0-e2e-crash-recovery`**（运行 `node test-e2e/m0/run-all.mjs`，超时 ≤ 180s，离线零 token），`--self-test` 校验该步骤接线存在；主线程事务 CI 硬门保持 **p95 ≤ 5ms / p99 ≤ 10ms**（SLO 目标 p95 ≤ 3ms 不变）。

## 15. Super-agent 自主验收与自修复域契约冻结（2026-12-28）

> 完整设计见 [`../../architecture/super-agent-autonomy-design.md`](../../architecture/super-agent-autonomy-design.md)（§1–§10 为当前直接落地实现，§11–§14 为 M1–M5 冻结 Port 接口与红线）。本节冻结跨层接口字面量，后续实现不得私改命名或语义。

- **新增持久化 `DomainEventType`（追加到 `DOMAIN_EVENT_TYPES`，共 8 个，均正常写 `events` 账本并带 `seq`）**：`hypothesis_recorded`、`hypothesis_updated`、`decision_recorded`、`plan_activated`、`plan_patched`、`verification_started`、`verification_completed`、`outcome_reported`。`message_delta`/`tool_progress` 仍只属于 `live.subscribe`，**绝不进 `DOMAIN_EVENT_TYPES` 或 `events` 表**。`checkpoint_restored` 与 `prompt_queued` 为既有枚举，直接复用。
- **Kernel 新命令（`COMMAND_TYPES` 由 10 个扩为 15 个）**：`hypothesis.record`、`hypothesis.resolve`、`decision.record`、`plan.propose`、`plan.patch`。所有新命令为纯函数决策（`node:*` 禁入 `@workstation/kernel`），走 `finish` 执行 `project` + `checkInvariants`；`plan.patch` 采用 `expectedPlanVersion` CAS（不匹配返回 `ok:false` + `VERSION_CONFLICT` / `reasonCode='plan_version_conflict'`，输入 state 引用不变），失败不修改输入 state；写路径冲突按稳定排序自动补 `dependsOn` 且不引入新环；非 Kernel/Planner 角色不得绕过 `decide` 直接改 `workUnits`。
- **KernelState 新 Map（纯 JSON 可序列化、反序列化对老数据默认空 Map）**：`hypotheses`、`decisions`、`plans`；`plan` 单元复用 `@workstation/contracts/plan` 的 `WorkUnit`/`WorkUnitSpecSchema`/`findDependencyCycle`/`canTransitionWorkUnitStatus`。
- **Policy 扩展**：`PolicyRequestSchema` 增加可选 `protectedPaths: string[]` 与 `role`（`'writer'|'scout'|'planner'|'critic'|'verifier'|'test_author'`）；R0 规则 `ruleId: 'protected-path-guard'`（`reasonCode: 'protected_path_write_forbidden'`）优先级高于一切写 auto-allow，但只读访问不误伤；纯函数 `triageFailure` 与 `detectTestTampering` 定义于 `packages/policy/src/triage.ts` 并经既有子路径 `@workstation/policy/engine` re-export，**`@workstation/policy` 不得 import `@workstation/native-bridge` 或 `node:*` IO**。
- **可信验收不变量**：任务只有在 `acceptanceContract` 必需 criteria（命令类由 Core 的 `JobRunner` 跑出 exit code，人工类经绑定 `actionDigest` 的 gate）或默认探测 oracle 通过 `evaluateAcceptanceGate`（证据 `treeHash` 等于验收后 worktree treeHash）后才允许 `run.reconcileResult` outcome `'completed'`；settle 到验收完成之间 task 状态为 `'verifying'`；`protectedPaths` 基线 sha256 不符或 `detectTestTampering` 命中时判 `anti_cheat_rejected`，字节级恢复保护文件并转 `paused_human`，**禁止自动重试篡改**。无 oracle 且未显式要求验收（或 `metadata.verifyOnSettle === false`）时走 `skipped_no_oracle` 兼容路径。
- **交账与审批安全**：Host tools `workstation_outcome_report` 与 `workstation_hypothesis_record`（`loadMode: 'essential'`）经 `HostToolBridge` 提供；`workstation_outcome_report` 的自报内容必须与 `git diff` 交叉核对且不能替代 Core 验收。`GateRecord` 支持可选 `actionDigest`（持久化于 `gate_opened` 事件 payload 与内存投影），`gate.resolve` 请求可带 `actionDigest`，二者同时存在且不一致时拒绝并抛 `VERSION_CONFLICT`（`reasonCode: 'gate_action_digest_mismatch'`），gate 保持 `open`。
- **插话模式**：`prompt.submit` 请求新增 `mode: 'auto' | 'steer' | 'interrupt'`（默认 `'auto'`）；`prompt.submit` 响应 `status` 可为 `'accepted'`/`'queued'`/`'steered'`。显式 turn `interrupt` 触发的收尾 `session_settled` 必须被抑制验收；`auto` 排队插话在 settle 后合并投递且未投递完成前不得把 run 标 `done`。
- **Backlog 与迁移纪律**：154 任务正式基线保持不变；设计文档 §12 的 3 张 M1 候选补充卡（`M1-ACC-01`/`M1-HYP-01`/`M1-ORC-02`）在统一 re-baseline 时再加入 `plan/tasks/M1.json`。新表/列迁移号从 **版本 7** 起或并入已归属的预留迁移文件（`002`/`003`），不得占用/改动 `001`、`002`–`006` 既有编号。
- **验收前防作弊执行顺序补充**：`AutonomySupervisor` 在运行任何验收命令之前先查 `protectedPaths` 基线哈希（违规字节级还原保护文件）、再扫描 `git diff baseSha` 的 `detectTestTampering`（非保护路径如 `package.json` test script 篡改同样拦截）；任一命中即 `anti_cheat_rejected` + run `paused`（task `paused_human`）且不自动重试，验收 Job 执行数为 0。
