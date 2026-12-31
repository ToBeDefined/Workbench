# 数据管理、生命周期与备份恢复详细设计（Data Management & Lifecycle）

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **日期与基准**：2026-12-28。本篇补齐此前数据管理中“写路径事务正确性”之外缺失的**数据全生命周期治理**（存多久、占多少盘、怎么安全回收、怎么一致性备份、恢复后怎么对账），并修正核对源码/SQLite 实测发现的 4 处具体模型漏洞。
> **已在本机 Node 24.19 实测验证**（测试脚本运行后已清理，未触碰任何真实 `~/.workstation`）：
> - 修订后 `packages/storage/migrations/001_core.sql` 共 **28 张逻辑表/虚拟表**（不含 FTS5 shadow 表），在 `BEGIN IMMEDIATE ... COMMIT` 迁移事务内执行 + 重复执行幂等，`PRAGMA integrity_check` = `ok`、`foreign_key_check` 为空、外键执行确实开启。
> - `events_fts_ad` 触发器：显式以 `rowid = events.seq` 写入 FTS 后，`DELETE FROM events` 自动删除对应 FTS 行。
> - `artifact_links.sha256` 外键默认 **NO ACTION**：存在 link 时 `DELETE FROM artifacts` 实测抛 `FOREIGN KEY constraint failed`（DB 级防误删兜底）。
> - `pool_backups` 的 `CHECK`（pinned 不允许带 `keep_until`、`backup_kind` 枚举）、`task_id` 删除 `ON DELETE SET NULL`（备份元数据不随任务删除而丢）、`pool_slot_id` 删除 NO ACTION（有备份历史的槽位禁止物理删行）全部实测符合预期。
> - `session_bindings` 新增 `workspace_set_id` / `pool_slot_id` 外键（引用同文件稍后创建的表——SQLite forward reference 建表与运行期 DML 实测正常），父行删除时 `ON DELETE SET NULL` 实测生效；同时实测确认 `workspace_sets.task_id` 是 **`ON DELETE CASCADE`**（直接物理删 `tasks` 行会连带删掉工作区历史！——据此把“禁止运行期/清理器直接物理 DELETE `tasks`”写为硬红线）。
> - Node 24 `node:sqlite` **`VACUUM INTO ?` 参数绑定可用**；`fs.statfsSync(path)` 内置可用（`bavail * bsize` 直接得到非 root 可用字节，零 `df` 子进程）。

---

## 一、核心原则（七条总纲）

1. **单一权威源（SSOT）分层**：持久权威状态只在 SQLite 主库（Control DB）与不可变 CAS 文件树中；内存索引、UI 状态、ThrottledOutputHub 流都是可重建投影；`.plan-state.json` 只是 Backlog 开发调度辅助状态，不是运行时权威数据。
2. **元数据绝不写入工作区目录**：DB、WAL、日志、截图、spool、CAS、bundle、临时 index 全部在 `~/.workstation/`（或 Runner 本地 stateDir）下，绝不写进被测 worktree/池槽位（防止污染 `treeHash` 导致证据永远 stale，见 `workstation-architecture.md` §0）。槽位内热编译缓存（`Pods/`、`build/`）属于用户/工程缓存，由池基线规则保留。
3. **写路径原子、副作用外置**：`event + projection + thread_heads + events_fts + receipt + outbox + artifact_links` 在**同一个同步 `BEGIN IMMEDIATE` 事务**内提交（`inTransaction` 禁 `await`/禁 Promise）；所有外部副作用（网络、子进程、模型调用）走 Outbox，事务外执行。
4. **大对象不可变、外置 CAS，引用收口一张表**：任何要长期保护的大字节内容（日志、diff 大文本、bundle、patch、截图、xcresult、归档包）放 CAS；**只要业务上还需要它活着，就必须在 `artifact_links` 有一行对应的引用记录**（或在途写入尚未提交 link 的窗口受 `artifacts.keep_until` / `graceMs` 保护）。GC 只看 `artifact_links` + `artifacts.keep_until` + `graceMs`，**绝不解析业务 JSON 列或拿 `LIKE` 扫文本、绝不用易漂移的 `ref_count` 计数器**。
5. **先归档/备份并验证，后删除**：热事件裁剪前必须先写出 gzip JSONL 冷归档与 sha256 manifest 并落盘 fsync；槽位覆盖前必须先完成 `git bundle verify` 与 CAS 备份；CAS 文件删除必须先原子隔离到 `.gc-trash` 且数据库提交成功后才真正 unlink。
6. **清理与回收解耦、永不自杀式级联**：业务清理器只负责“解除引用/标记过期”（删对应 `artifact_links` 或标 `cleaned_at`），CAS 大对象字节回收统一由 CAS GC 异步执行。日常运行与 retention **绝不直接 `DELETE FROM tasks` 或 `DELETE FROM threads`**（见 §3.3 级联矩阵：直接删 task 会经 `ON DELETE CASCADE` 连带抹掉 `work_units`、`workspace_sets`/`workspace_set_repos`、`gates` 等审计历史）。
7. **权限最小化与敏感数据不进明文检索/日志**：DB 目录/CAS 目录/快照目录/锁目录 `0700`，DB/WAL/SHM/CAS 对象/导出 manifest/快照文件 `0600`；`SecretRef` 只在 Job 启动环境注入瞬间解析；`events_fts.body` 只写脱敏后的白名单摘要文本。

---

## 二、数据存储位置全景与目录布局

### 2.1 本机 Control + Runner 同机默认布局（`~/.workstation/`，权限 `0700`）

```text
~/.workstation/
├── workstation.db                     # 主库（0600）— 权威事件账本 + 投影 + 租约 + CAS 元数据
├── workstation.db-wal / -shm          # WAL / SHM（0600，随 SQLite 自动管理；绝不手工拷走主库而漏掉 WAL）
├── artifacts/                       # CAS 根目录（0700）
│   ├── <aa>/<bb>/<sha256hex>        # 正式不可变对象（0600，rename 原子写入）
│   ├── .gc-trash/<sha256hex>        # GC 可逆隔离暂存（同文件系统 rename，提交成功才 unlink；启动自愈）
│   └── tmp/<uuid>.tmp               # putStream 在途临时文件（0600，崩溃后按 24h TTL 清理）
├── spool/<jobId>/{stdout,stderr}    # JobRunner 在途日志流（0600，完成后 stream 进 CAS 并清理/按 TTL 清理）
├── archive/events/                  # 冷归档事件文件 events-<from>-<to>.jsonl.gz + .manifest.json（0600，已 fsync）
├── snapshots/                       # 一致性快照备份（0700）：snap-<id>/{workstation.db, artifacts/, snapshot.json, artifacts-manifest.json} + latest.json
├── derived-data/<slotId>/           # 各池槽位独立 Xcode DerivedData（跨任务热缓存、跨槽位隔离；不属于 CAS）
├── ftc-sessions/<slotId>/           # 按槽隔离的 FTC_AGENT_SESSION_ROOT（ftc -T PTY 会话记录）
├── host-locks/<sha256>.sqlite       # LeaseCoordinator 纯锁库（只借 SQLite 文件锁、不建业务表、永不 unlink）
├── locks/                           # 进程级锁/维护标记文件（不随意 unlink）
├── projects/<hash>/project.yaml     # 本机私有项目配置覆盖（可含本地敏感配置；不进仓库，0600）
└── config/                          # 本机全局配置（非敏感生命周期 policy 覆盖；secret 本体用 SecretRef 外部后端）
```

**外部目录（不在 `~/.workstation` 内，但与数据管理强相关）**：
- **工作区目录**：linked worktrees（`<stateDir>/tasks/<taskId>/workstation` 或配置的 worktree 根下）、目录池槽位（如 `/Users/tbd/Git/FutuPool/A1`）、`ftc-worktree` worktree。生命周期由 `worktrees` / `workspace_sets` / `pool_slots` 登记管理，不在主库 `~/.workstation` 内做文件级备份。
- **Git 隐藏 refs**：`refs/workstation/checkpoints/...`、`refs/workstation/backup/...`、`refs/workstation/pool-keep/...`（只新增不覆盖；清理规则见 §7.4）。
- **omp 原生 session JSONL 与 artifact 目录**：由 omp 自己管理在其 session 目录；工作台只读 tail（只读观察模式）或在独占租约下驱动，跨机迁移只走官方 `omp session pack/unpack`（`M5-XFR-02`），绝不手工改 JSONL 内部结构。

---

## 三、表级 SSOT、外键与删除行为矩阵

### 3.1 `001_core.sql` 28 张逻辑表归属与生命周期表

> 说明：`INSERT/UPDATE` 主责列出的模块为**唯一业务写入方**（其他模块需要变更时调其接口或在组装层注入回调，不私自直写别人表的语义字段）。表与表之间“能否物理 DELETE”严格按本表执行。

| 表 | 职责与主键/唯一键 | 业务写入主责 | 关键外键与实测 `ON DELETE` 行为 | 运行期物理 DELETE 规则与默认保留 |
| --- | --- | --- | --- | --- |
| `schema_migrations` | 迁移账本（`version` PK，`checksum`） | `M0-STO-01` `runMigrations` | 无 | **永不 DELETE/UPDATE**；迁移失败整事务回滚 |
| `meta` | 元数据 KV（`key` PK）：存 `storage.oldest_available_seq`（初值 1 单调不减）、`lifecycle.last_gc_at` 等 | storage / lifecycle 模块 | 无 | 仅覆盖写 value；不随意删 `storage.*` 键 |
| `command_receipts` | 命令幂等回执（`command_id` PK，`payload_hash`） | `M0-STO-02` `receipts.ts` | 无 | retention 仅删 `status ∈ (committed, failed)` 且超 `30d`、且无未完成 outbox 的行（默认 `commandReceiptTtlMs = 30d`） |
| `tasks` | 任务主表（`id` PK，`status` 文本无 CHECK） | `TaskKernel` / 事件投影 | 被子表大量引用（见 §3.3） | **运行期与 retention 绝不 DELETE**；`purge` 走 §10 软清理（改写内容字段保留审计壳） |
| `threads` | 会话线程（`id` PK） | 投影 / SessionService | `task_id → tasks(id) ON DELETE SET NULL`；`parent_thread_id` SET NULL | 同 `tasks`，不单独物理删；只随 purge 清理内容字段 |
| `events` | append-only 事件账本（`seq` PK AUTOINCREMENT，`event_id` UNIQUE，`dedupe_key` 部分唯一） | `M0-STO-02` `EventStore` | `thread_id → threads(id) ON DELETE SET NULL` | **只允许 `M1-DLC-01` 在冷归档成功后按连续前缀裁剪**；触发器同步清 FTS |
| `events_fts` (FTS5) | 全文检索索引（`rowid = events.seq`，`event_id`/`thread_id` UNINDEXED，`body`） | `M0-STO-02`（只插）+ DB 触发器 `events_fts_ad`（删） | 触发器 `AFTER DELETE ON events` 自动 `DELETE FROM events_fts WHERE rowid = old.seq` | 代码**绝不手写 UPDATE/DELETE `events_fts`**；插入只写脱敏白名单摘要，显式 `rowid = seq` |
| `thread_heads` | 每 thread 序号游标（`thread_id` PK，`last_seq`、`context_boundary_seq`） | `M0-STO-02` / ContextFabric 推进边界 | `thread_id → threads(id) ON DELETE CASCADE` | 不单独删；`context_boundary_seq` 是热事件裁剪的安全护栏 |
| `work_units` | 工作单元节点（`id` PK） | TaskKernel / 投影 | `task_id → tasks(id) ON DELETE CASCADE`；`parent_id` SET NULL | 运行期不物理删；终态任务的 `work_units` 保留作审计 |
| `outbox` | 事务性发件箱（`id` PK，`dedupe_key` UNIQUE） | `M0-STO-02` `outbox.ts` + OutboxDispatcher | 无 SQL 外键；引用 artifact 必须同事务写 `artifact_links('outbox', id)` | retention 按终态 TTL 清理（done/cancelled/orphaned `7d`、failed `14d`），**同事务先解 `outbox` owner links 再删行** |
| `inbox_dedup` | 外部回调去重（PK `(source, external_id)`） | `M0-STO-02` `inbox.ts` | 无 | retention 按 `received_at` 清理（默认 `30d`，**下限强制 ≥7d**，须大于来源平台最大重试/迟到窗口） |
| `artifacts` | CAS 对象元数据（`sha256` PK，`bytes`、`rel_path`、`keep_until`） | `M0-ART-01` `cas.ts` | 被 `artifact_links.sha256` 以 **NO ACTION** 引用（实测有 link 时删它必抛 FK 错） | 只由 `M0-ART-01` 可逆 GC 删除 |
| `artifact_links` | CAS 引用表（PK `(sha256, owner_kind, owner_id)`） | 各业务在同一事务通过 `linkArtifactsInTx` / 冻结参数化 SQL 写入 | `sha256 → artifacts(sha256)` **NO ACTION**；`owner_id` 多态无外键 | 随 owner 业务行删除**同事务解 link**；遗漏由孤儿 link 对账器按 9 类白名单清理 |
| `worktrees` | 可引用工作目录登记行（`id` PK，`root_path` UNIQUE） | WorkspaceManager / PoolBroker（目录登记 upsert） | 被 `session_bindings.worktree_id`（SET NULL）、`checkpoints.worktree_id`（CASCADE）引用 | 行保留作历史锚点；释放时改 `status='released'` / `'available'`，不随意物理 DELETE（避免级联删 `checkpoints`） |
| `checkpoints` | 代码快照索引（`id` PK，`tree_oid`、`ref_name`） | WorkspaceManager | `worktree_id → worktrees(id) ON DELETE CASCADE` | 运行期不删；长期隐藏 ref 清理见 §7.4（先确认无回滚/证据引用再 archive 清理） |
| `session_bindings` | Harness 会话绑定与写者租约（`id` PK，`active_writer_key` 部分唯一） | SessionService / binding-repo | `thread_id → threads ON DELETE CASCADE`；`task_id` SET NULL；`worktree_id` SET NULL；**新增** `workspace_set_id` / `pool_slot_id` 均 `ON DELETE SET NULL` | 不单独物理删；释放租约置 `active_writer_key=NULL`；恢复备份时强制净化（§8.3） |
| `prompt_deliveries` | 投递幂等账本（`delivery_id` PK，`logical_turn_key` UNIQUE） | ContextFabric / SessionService | `thread_id` CASCADE、`binding_id` CASCADE | 运行期不删；随所属 thread purge 清理 |
| `gates` | 审批门（`id` PK，open 部分唯一索引） | ApprovalBroker | `task_id → tasks ON DELETE CASCADE` | 已 resolve 保留历史；不直接物理删 task |
| `jobs` | 有界 Job 执行记录（`id` PK，`pid`/`pgid`/`process_start_token`） | JobRunner | 无 FK；`stdout_sha256`/`stderr_sha256` 引用 CAS **必须同事务写 `artifact_links('job', job.id)`** | 行保留作执行审计；大日志 blob 由 job artifact link 策略与证据分级决定保留期 |
| `managed_processes` | 托管进程登记（`id` PK） | ProcessRegistry / JobRunner / ScriptBootstrap | 无 FK | 运行期只更新 `status`/`ended_at`；sweeper 可清理 `ended_at` 非空且超 `30d` 的历史行 |
| `workspace_sets` | 工作区聚合绑定（`id` PK，`(task_id,runner_id)` 未释放部分唯一） | MultiWorktree/Pool Provider | **`task_id → tasks(id) ON DELETE CASCADE`（实测确认！）**；`runner_id` 普通列 | 不随 task 物理删；释放置 `released_at` 非空 |
| `workspace_set_repos` | 聚合内各仓绑定（`UNIQUE(workspace_set_id, repo_id)`、`UNIQUE(workspace_set_id, rel_path)`） | 同上 | `workspace_set_id → workspace_sets ON DELETE CASCADE` | 随父集合存在，不单独删 |
| `changesets` / `changeset_mrs` | 跨仓变更集与 MR 状态 | `M4-CHS-01` | `changeset_mrs.changeset_id` CASCADE | 交付审计记录长期保留（小文本元数据） |
| `directory_pools` | 目录池定义（`id` PK，`UNIQUE(runner_id, parent_dir)`） | `DirectoryPoolBroker` | 被 `pool_slots.pool_id` NO ACTION 引用 | 有槽位的池不可物理删行，用配置停用 |
| `pool_slots` | 目录池槽位（`id` PK，`canonical_path` UNIQUE） | `DirectoryPoolBroker` | `pool_id` NO ACTION；被 `pool_backups.pool_slot_id` NO ACTION、`resource_leases.pool_slot_id` NO ACTION 引用 | **永不物理删槽位行**（disable/quarantine 即可） |
| `resource_leases` | 统一互斥资源租约（`id` PK，活跃 `resource_key` 部分唯一） | `LeaseCoordinator` | `owner_task_id`/`workspace_set_id` `ON DELETE SET NULL`；`pool_slot_id` NO ACTION；`state/released_at` 同步 CHECK | `released_at` 非空的历史租约行可在 `90d` 后由 sweeper 小批删除（仅限 `released_at IS NOT NULL` 行！未释放租约行绝不可删） |
| **`pool_backups`**（第 28 张新增） | 池槽位备份清单与滚存元数据（`id` PK） | `DirectoryPoolBroker`（备份）/ retention（标 `cleaned_at`） | `pool_slot_id → pool_slots` NO ACTION；`task_id → tasks ON DELETE SET NULL`；CHECK：`tier='pinned'` 必须 `keep_until IS NULL` | 元数据行保留作审计（小）；到期/超代数的 `rolling` 行由 retention **解 links + 标 `cleaned_at`**，不物理删行，UI 显示 `blobAvailable=false` |

### 3.2 `002`–`005` 迁移表与 Runner 本地表的归属补充

- `002_context.sql`（`M1-CTX-01` 独占）：`context_blocks`（`UNIQUE(thread_id, kind, version)`，复合唯一键 → **若引用大 artifact 必须显式在删除块版本时调用解 link，或优先让 context_blocks 存文本本体 ≤ maxBytes 不入 CAS**；本设计默认 `context_blocks` 存受 `maxBytes` 约束的文本本体，减少孤儿引用面）、`adr_records`、`hypothesis_records`、`artifact_annotations`。
- `003_workflow_verification.sql`（`M3-STO-01` 独占）：`devices`、`device_leases`、`verification_evidence`（引用截图/日志 artifact 时必须在写证据行同一事务写 `artifact_links(owner_kind='evidence', owner_id=evidenceId)`；`evidence` 的宿主表在 003 迁移存在后才加入 GC 反查映射的**启用表名单**，未迁移前对账器查 `sqlite_master` 不存在该表时自动跳过，绝不因表不存在报错或盲删）、`review_findings`、`workflow_runs` 等。**当 `evidence` 加入反查白名单时，`M0-ART-01` 的静态 `ARTIFACT_OWNER_KINDS` 映射通过 options 扩展参数传入宿主表名/列名映射（默认 9 个 `001` 内映射固定，003 集成方注册 `'evidence' → { table: 'verification_evidence', pk: 'id' }`，同样要求单列主键）**。
- `004_forge.sql` / `005_remote.sql`：forge 缓存自带 `expires_at`，缓存清理函数在删行同事务解其 links（或 forge 缓存内容直接入库 JSON 不经 CAS）；**`005_remote.sql` 已由计划预置并通过 `node:sqlite` 实测（11 张表，`M5-SEC-02` 集成迁移账本校验）**：`principals`、`pairing_invites`、`remote_sessions`、`ws_tickets`、`dpop_replay_proofs`、`webauthn_credentials`、`remote_resource_owners`、`remote_object_grants`、`remote_runners`、`remote_audit_log`（SHA-256 哈希链 `prev_hash`/`entry_hash`）与 `distributed_leases`（`distributed_leases` 归 `M5-SCH-02` 用，不与本机 `resource_leases` 混表）。
- **`006_hot_query_indexes.sql`（版本 6，M0 后性能硬化已落地）**：**纯增量索引迁移，0 新表、0 新外键、不改 001/005 任何字节**，逻辑表总数仍为 39。新增 2 个索引：`session_bindings_task_updated (task_id, updated_at DESC)`（覆盖 `RunService` `session_bindings WHERE task_id = ? ORDER BY updated_at DESC` 及历史 sessionFile 查找）与 `worktrees_owner_updated (owner_task_id, updated_at DESC)`（覆盖 `worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC`）。**版本号取 6 的原因**：2/3/4/5 已被上述 `002_context`/`003_workflow_verification`/`004_forge`/`005_remote` 在任务计划中预定占用，若用 2 号会与未来 M1 迁移撞版本。迁移纪律不变：已应用迁移 checksum 不可变，只能追加更高版本；`audit-architecture.mjs` 已把 `006` 重复执行幂等与 4 条热查询 `EXPLAIN`（含 `outbox` live 计数命中 `outbox_status_updated`、`jobs` running 计数命中 `jobs_status_lane`）纳入门禁。
- **SQL 投影写纪律（M0 后硬化）**：`RunService` 的 `tasks` 表 SQL 投影在运行期采用 **dirty-only UPSERT**（仅写本次事件涉及的 taskId；仅进程启动 replay 后做一次全量对齐）；所有重复执行的 SQL 经 `@workstation/storage/projections` 的 `prepared()` WeakMap 缓存预编译语句，禁止在高频路径循环内裸调 `db.prepare()`；终态 run 查询富化结果缓存并在显式 `run.resume` 时失效。
  - **远程 11 表容量与 TTL 闭环（防慢增长巨型表，详见 [`remote-security-architecture.md`](./remote-security-architecture.md) §C11 与 `interface-freeze.md` §13.11）**：
    - **主体/凭证/Runner 小表**（`principals`、`webauthn_credentials`、`remote_runners`、`remote_object_grants`）：软撤销（`revoked_at`）不物理删主体与凭证，行数与设备/Runner/授权数成正比（几十~几千行），主键/外键索引点查无全表扫。
    - **短 TTL 高周转表**（`ws_tickets` ≤30s、`dpop_replay_proofs` ≤90s）：常驻行数严格受 `写入速率 × TTL` 约束（万行级以内），由 **`M5-SEC-03` 实现的 `purgeExpiredAuthRows(now)`** 按 `expires_at` 索引分批小事务清理（`DELETE ... WHERE rowid IN (SELECT rowid ... WHERE expires_at < ? LIMIT 1000)`），`M5-DMN-01` 在组合根注册每 **60s** 执行一次的 `.unref()` 定时器。
    - **中 TTL 会话与邀请表**：`pairing_invites` 活跃数受“单创建者 ≤4”硬上限约束，终结/过期超 24h 的行由 `purgeExpiredAuthRows` 分批清；`remote_sessions` 过期或撤销超 7 天的行由同一函数清理（**清理前同事务先删这些 session 关联的 `ws_tickets`**，满足 `ws_tickets.session_id` FK `NO ACTION` 约束）；清理 `expires_at`/`idle_expires_at` 均走部分索引（查询带 `revoked_at IS NULL` 匹配部分索引谓词）。
    - **对象归属表 `remote_resource_owners` / `remote_object_grants`**：按 `(resource_kind, resource_id)` 主键组织、无外键指向 `tasks`（避免归档/删任务被远程表阻塞）；证据访问按所属 `taskId` 查归属避免每 artifact 一行膨胀；终态任务超期归档时由生命周期 sweep 按主键精确删对应 owner/grant 行。
    - **`remote_audit_log` 唯一潜在只增大表治理**：源头只记 mutation/认证/越权/管理/证据下载（普通轮询 GET 与 SSE 每帧不逐条写）；热表默认保留 **90 天**，超期先导出 `.jsonl.gz` 冷归档到 CAS/冷存储（记录 `archiveSha256`），再把最后一条 `(archivedThroughId, lastArchivedEntryHash)` 写入 `<stateDir>/audit-chain-anchor.json`（0600 原子写）作为续链锚点，随后按主键范围 `WHERE id IN (SELECT id FROM remote_audit_log WHERE id <= ? LIMIT 5000)` 小批删除（单事务小、可中断续跑、不执行在线全库 `VACUUM`），在线 `AuditLogger` 从锚点读取下一 `id` 与 `prev_hash` 继续成链；离线 `verifyAuditChain` 与 Runbook 只读脚本支持从锚点续验。

### 3.3 为什么严禁直接 `DELETE FROM tasks`

`001_core.sql` 实测外键拓扑决定了物理删 `tasks` 的爆炸半径极大：
- `work_units.task_id` → **CASCADE**（工作单元定义与 outcome 全灭）；
- `workspace_sets.task_id` → **CASCADE** → 进一步级联 `workspace_set_repos` **全灭**（工作区绑定审计链丢失）；
- `gates.task_id`、`prompt_deliveries`（经 threads）、`thread_heads`（经 threads）、`events.thread_id`（被 SET NULL 成孤儿事件但正文仍在！）——**半级联状态**：事件行和 FTS 还留着，工作区却没了。
因此：
- 正常任务结束只做 `tasks.status` 终态迁移 + `terminal_at` 落时间戳，永不 DELETE。
- `workstation data purge`（用户主动清除某任务敏感内容）默认走 **软清理（内容擦除保留审计壳）**：
  1. 前置检查：任务已终态（非 running/pending）且无未释放 `resource_leases` / 无 active writer `session_bindings` / 无未过期 `pool_slots` 占用，否则拒绝并提示先停任务；执行前自动建一次该任务相关 CAS bundle/diff 的安全快照（除非用户显式声明不要备份）。
  2. 在一个 `BEGIN IMMEDIATE` 事务里：收集并删该任务 `events` 行（触发器自动清 FTS）→ 删 `artifact_links` 中所有属于该任务的 `task`/`work_unit`/`event`（已删事件）/`session_binding` links（通过先查出各子表 id 集合后批量解）→ 删除 `context_blocks` 内容、`prompt_deliveries` 敏感 payload → `UPDATE tasks SET title='[已清除内容]', objective='[purged by user]', spec_json = json_set(COALESCE(spec_json,'{}'), '$.purgedAt', now) WHERE id=?`（`status` **保持原合法终态枚举不变**，不破 `TaskKernel` 状态机！）。
  3. 异步触发 CAS GC 回收失去 links 的大 blob；在 `meta`/运维审计日志记一条“某时间对任务 X 执行了内容清除，操作者 principalId”。
- 只有显式 `hardDeleteTasks: true`（需管理 scope + 人工二次确认 + 先全量一致性快照）才允许物理删 task，且 UI/runbook 明确告知会经 CASCADE 连带删掉 `work_units` 与 `workspace_sets`。

---

## 四、四类工作区表与 `session_bindings` 的关联闭环（消除关联空档）

此前存在 `session_bindings.worktree_id` 外键指向 `worktrees(id)`，而目录池只登记 `pool_slots` 不写 `worktrees` 会导致 binding 关联断裂的问题。现在冻结统一规则：

- **`worktrees` 表的角色重新明确**：它是**“可被会话绑定、treeHash 计算与 checkpoint 直接引用的工作目录登记行”**（`root_path` UNIQUE 标识物理目录），**绝不用它当互斥锁**（互斥只认 `resource_leases` + `pool_slots`）。
- **各模式登记规则**：
  1. **单仓 `worktree`**：创建 worktree 时写 `worktrees` 行（原有逻辑不变）；释放 `worktree remove` 后不物理删行，置 `status='released'`（历史 binding/checkpoint 仍可查），若未来同路径复用则更新该行状态。
  2. **目录池 `directory-pool`**：`pool_slots` 是槽位分配与物理状态 SSOT。在**池 admit 时**为每个槽位 upsert 一条稳定 `worktrees` 登记行（按 `root_path = slot.canonical_path` 命中即更新，否则插入；`id` 固定为该行的 UUID），字段同步：`base_sha = slot.baseline 主基线 commit`、`branch` 为当前检出分支或 `'pool-baseline'`、`status` 映射槽位状态（如 `available`/`active`/`releasing`/`quarantined`）、`owner_task_id` 当前持有任务或 NULL、`fencing_generation` 与 `pool_slots.fencing_generation` 一致。槽位每次状态切换在同一事务同步这行 `worktrees`。`session_bindings` 创建/绑定时同时写 `worktree_id`（指向该 `worktrees.id`）和 `pool_slot_id`（精确槽位外键）；`PoolWorkspaceSet` 同时关联 `workspace_set_id`（写进 `workspace_sets` 行并把 `session_bindings.workspace_set_id` 指过去）。这样老的 `computeTreeHash(worktreeId)` / checkpoint 接口（只用 `worktrees.root_path` 做临时 index 计算）在池槽位上**完全兼容开箱即用**。
  3. **`in-place-locked`**：申领原地租约成功时同样 upsert 一条 `worktrees` 行（`root_path = realpath(projectRoot)`，`status='in-place-active'`，释放时改回 `'available'`/`'released'` 并清 `owner_task_id`），`session_bindings.worktree_id` 指向它、`pool_slot_id=NULL`。
  4. **普通多仓 `multi-worktree` / `reflink` 聚合**：`workspace_sets` + `workspace_set_repos` 是聚合绑定 SSOT；`session_bindings.workspace_set_id` 必填指向该集合，`worktree_id` 可填主仓（或首个仓）对应的 worktree 行或 NULL，`pool_slot_id=NULL`。
- **状态同步与一致性校验**：`M0-WSM-03` / `M1-LPB-01` 在更新 `pool_slots` 或 `workspace_sets` 的同一 `inTransaction` 中同步对应 `worktrees` 状态行，避免两张表状态漂移；`doctor` 检查提供对账查询（列出 `state='active'` 但无未释放租约的 `pool_slots` 行并提示 reconcile）。

---

## 五、Artifact CAS 详细设计：统一引用收口与可逆 GC

### 5.1 为什么必须“所有引用都收口到 `artifact_links`”

之前设计写了“GC 检查 `artifact_links` **以及未完成 outbox/payload 引用**”，同时又举例 `jobs.stdout_sha256` 等业务列存 sha——如果不统一，GC 就必须去解析 N 张表的列和 JSON 字段（漏一个字段就误删活文件，用 `LIKE '%sha%'` 扫大表又慢得不可行）。

**冻结铁律（`interface-freeze.md` §11）**：
> **任何业务记录只要在字段或 JSON 中保存了仍需保留的 CAS `sha256`，就必须在同一数据库事务内写一行对应的 `artifact_links`（`owner_kind` 指向该业务记录自身，`owner_id` 为该业务记录主键）。删除/清理该业务记录时，在同一事务内删除对应的 `artifact_links` 行（或执行同事务级联解引用 helper）。**

具体落实：
- `jobs.stdout_sha256` / `jobs.stderr_sha256`：Job 结束把 spool 写进 CAS 拿到 sha 并 `UPDATE jobs` 时，**同一事务**为这两个非 NULL sha 写 `artifact_links(owner_kind='job', owner_id=job.id)`。保留 Job 输出 blob 就等于保留 `jobs` 行的 job link；`jobs` 历史行默认保留（轻量元数据 + 日志 blob 属审计证据），若未来对超老无证据 Job 做 blob 瘦身，则显式走 `pruneJobLogs({ olderThanMs })`：同事务删除 `jobs` 行的 log links 并把 `jobs.stdout_sha256` 等置 NULL（字段允许 NULL）——**列值与 link 同步清空**，绝不留“列里写着一个已经被回收的 sha”的悬空指针。
- `events` payload 外置大文本：写 `events` 同事务写 `artifact_links('event', eventId)`；事件归档裁剪删 `events` 时同事务解 `event` links（已删事件若还需要其大文本证据，调用方应在裁剪前把该 artifact 转 link 到 `task` 或 `checkpoint` 长期所有者，或同步生成归档摘要说明——默认 `jobs`/`verification_evidence` 各自有自己的 job/evidence link，所以事件摘要引用的日志不会因 event 裁剪而丢失，**只有没有任何其他所有者引用的纯中间消息大文本才随事件保留期结束回收**，符合预期！）。
- `outbox.payload_json` 携带的 artifact：写 `outbox` 同事务写 `artifact_links('outbox', outboxId)`；outbox 到 `done` 终态仍保留 link 直到终态 TTL 到期（7d），retention 删 outbox 行时同事务解 link。这样完成回执里引用的截图/报告在 7 天内随时可查。

### 5.2 `keep_until` 的职责（对象级最短保护截止线）

`artifacts.keep_until INTEGER`（NULL 默认）是**对象本身的保护底线**，语义为“在 `now < keep_until` 期间，即使当前 `artifact_links` 为 0 行，GC 也绝不回收此对象”。典型用途：
1. `putStream` 完成 rename 与元数据 upsert 后，业务调用方需要跨几次 RPC 或组装复杂对象才能写 `artifact_links`：给 `putStream` 传 `keepUntilMs = now + 30min`（或默认在途保护 `putStream` 默认给 `keep_until = now + graceMs`？——**不给 `putStream` 默认设置永久 keep_until，只设 `keep_until = now + 15min` 作为在途默认保护**，因为 `artifacts.created_at` 本身已有 15min grace 保护，`keep_until` 默认 NULL 即可；只有调用方显式要求更长在途保护时才传非空 `keep_until`）。
2. 多源合并写入 `keep_until` 时**只延长不缩短**（`MAX(旧值, 新值)`，已过期旧值视为无效），防止并发覆盖缩短别人刚设置的保护。
3. 池备份的长期保护**不靠 `keep_until` 而靠 `artifact_links`**（`pool_backups` 的 links 由 retention 按 `pool_backups.keep_until`/`tier` 策略决定何时解掉）——两者职责分开，不混淆。

### 5.3 可逆 CAS GC 算法（彻底消除事务内 unlink 坏档风险）

`M0-ART-01` `collectGarbage({ graceMs = 900000, now, dryRun = false, maxItemsPerRun = 500 })`（**`graceMs` 默认固定 15 分钟，绝不允许小于 1 分钟**）：

1. **前置互斥与崩溃自愈**：
   - 先跑 `recoverGcTrash()`（见 5.4）清理上次崩溃遗留的 `.gc-trash` 文件。
   - 检查是否持有一致性备份保护：若 `LeaseCoordinator` 中存在未释放的 `resourceKey = 'cas-backup-gc'` 租约（或注入的进程内备份互斥锁被占用），本轮 GC **直接返回 `{ deferred: 'backup_in_progress' }`** 不删任何文件（与 §8 的无停机快照配合）。
2. **孤儿 link 对账清理（只处理已注册且宿主表已存在的 owner_kind）**：
   - 遍历 `ARTIFACT_OWNER_KINDS` 注册表（9 个内置 + 后续迁移显式注册的单列 PK owner），先查 `sqlite_master` 确认宿主表存在（例如 `verification_evidence` 在 003 迁移前不存在 → 直接跳过该 owner_kind，**绝不报错也不删除**）。
   - 对每个可检查 ownerKind 按 `batchRows = 1000` 分批执行短事务：
     ```sql
     DELETE FROM artifact_links
     WHERE rowid IN (
       SELECT l.rowid FROM artifact_links l
       WHERE l.owner_kind = ?
         AND NOT EXISTS (SELECT 1 FROM <hostTable> h WHERE h.<pkColumn> = l.owner_id)
       LIMIT ?
     )
     ```
     （`NOT EXISTS` 对 NULL 安全，且 `artifact_links.owner_id` 本身 `NOT NULL`；只删 link 行不动任何业务表数据；单批小事务防长锁。）
3. **候选查询（纯索引 SQL，零 JSON 解析）**：
   ```sql
   SELECT a.sha256, a.rel_path, a.bytes FROM artifacts a
   WHERE a.created_at < ?                        -- now - graceMs
     AND (a.keep_until IS NULL OR a.keep_until < ?) -- now
     AND NOT EXISTS (SELECT 1 FROM artifact_links l WHERE l.sha256 = a.sha256)
   ORDER BY a.created_at ASC
   LIMIT ?
   ```
4. **可逆两阶段物理删除（每个对象独立执行，文件 IO 全在 DB 事务外）**：
   - **阶段 A（文件隔离）**：把正式文件从 `<casRoot>/<rel_path>` **原子 `renameSync` 到同卷 `<casRoot>/.gc-trash/<sha256>`**（`rename` 在同一文件系统内是原子元数据操作，瞬间完成，可反向 rename）。若源文件 ENOENT（已被外部删）则直接进事务尝试删 DB 元数据并记 `missingFileFixed`。
   - **阶段 B（DB 短事务删除 + 外键兜底）**：开启 `BEGIN IMMEDIATE`（无 await 同步执行）执行 `DELETE FROM artifacts WHERE sha256 = ?`：
     - 若成功执行 `COMMIT`：**COMMIT 返回之后**才 `unlinkSync` `.gc-trash/<sha256>` 文件，计入 `deleted`。
     - 若执行 `DELETE` 或 `COMMIT` 抛错（**尤其是并发在阶段 A 之后插入了一条新的 `artifact_links` 引用——SQLite 外键 NO ACTION 立即抛 `SQLITE_CONSTRAINT_FOREIGNKEY`**）：立即 `ROLLBACK`，并把 `.gc-trash/<sha256>` **`renameSync` 回原 `rel_path`**（若回原路径已存在同 sha 新文件则校验后删 trash 副本），计入 `restoredConflict`，保证 DB 与文件零损伤！
   - `dryRun: true` 时只执行第 1–3 步（对账 dryRun 也只返回计数不执行 DELETE），返回候选 sha、总字节与分类计数。

#### 5.4 崩溃恢复矩阵（`.gc-trash` 状态机在任意时刻断电/被杀都自洽）

| 进程崩溃发生时刻 | 崩溃后 DB 状态 | 崩溃后文件位置 | 重启 `recoverGcTrash()` 动作 | 结果 |
| --- | --- | --- | --- | --- |
| ① rename 到 trash 之前 | `artifacts` 行在 | 在原 `rel_path` | 无操作（trash 无文件） | 完全一致，下轮再试 |
| ② rename 到 trash 之后、`COMMIT` 之前 | `artifacts` 行在（事务未提交或回滚） | 在 `.gc-trash/<sha>` | **查 `artifacts` 有该行 → rename 回原 `rel_path`** | 恢复原状，文件可读 |
| ③ DB `COMMIT` 成功之后、unlink trash 之前 | `artifacts` 行已不在 | 在 `.gc-trash/<sha>` | **查 `artifacts` 无该行 → 直接 `unlink` trash 文件** | 完成物理回收，无泄漏 |
| ④ 新 link 并发插入导致 DELETE 失败（未崩溃，正常异常路径） | `artifacts` 行在，新 link 在 | 在 `.gc-trash/<sha>`（rename 还原前瞬间） | 当场异常 catch 中立即 rename 回原路径；若进程恰在这瞬间被杀则落入 ② 由重启恢复兜底 | 文件恢复且新引用完好 |

这条矩阵把“DB 元数据与文件系统无法同事务提交”的经典双写难题变成了**严格可证明最终一致**，没有任何丢已引用文件的窗口。

### 5.5 池滚动备份的生命周期（`pool_backups` 与 `enforcePoolBackupRetention`）

- 每次池释放/隔离/手动备份完成并通过 verify 后，在一个事务内写 `pool_backups` 行 + 全部 bundle/patch/归档 sha 的 `artifact_links('pool_backup', backupId)`。
- 默认参数（`LifecyclePolicy` / `PoolRetention` 统一默认）：
  - `rollingTtlMs = 7 * 864e5`（7 天）；`rollingKeepCount = 3`（每槽位最多保留最近 3 份未过期 rolling 备份）。
  - `tier = 'pinned'`（用户手动 pin 或关联到交付 ChangeSet/重要 Gate 证据的备份）永不自动清理，直到显式 unpin（改回 `rolling` 并设置 `keep_until = now + rollingTtlMs`）。
  - **隔离槽位恢复保护**：当某槽位 `state = 'quarantined'` 时，它**最新的一份 `backup_kind IN ('quarantine','release')` 备份**被视为恢复现场的兜底，**即使超 TTL 或超代数也不清理**，直到该槽位成功 `reconcile` 回 `available` 之后才恢复普通滚存规则。
- 清理动作（在 `M1-LPB-01` 的 `enforcePoolBackupRetention` 与 `M1-DLC-01` `sweepRetention` 中同一 SQL 规则实现，测试断言一致）：按 `(pool_slot_id, created_at DESC)` 找出需淘汰的 rolling 备份，在单批短事务里删除它们的 `artifact_links`（`owner_kind='pool_backup', owner_id=...`）并把 `pool_backups.cleaned_at` 设为 `now`。**`pool_backups` 行与 `manifest_json`（含原 commit sha、bundle sha 列表）永久保留作审计**，但 `pool.inspect` 输出时按 `cleaned_at IS NULL` 计算并明确展示 `blobAvailable: true/false`——已回收 blob 的备份清楚显示“大对象已按保留策略回收（审计 sha 仍在），不可再直接恢复”，状态诚实不造假。
- 备份文件的 **CAS 权限与体积**：bundle/patch 文件 0600；`pool_backups` 本身只在 `DirectoryPoolBroker` 创建的专用备份目录/临时文件打包后 `putStream` 进 CAS（原 bundle 临时文件在 rename 后删除，不留双份）。

### 5.6 临时文件清理（`.tmp` / `.part` / spool）

- `sweepTempFiles({ olderThanMs = 86400000, now })`（默认 24h）：只扫描**显式注册的临时根目录**（`<casRoot>/tmp`、Job spool 临时目录、M5 `ArtifactChunkStore` 的 `.part` 块目录），先 realpath 确认目录在白名单注册表内，仅删除 `mtimeMs < now - olderThanMs` 且不在当前进程活跃句柄集合中的文件。
- `.tmp` 删除后若对应的 `artifacts` 行尚未入库（`putStream` 在 rename 前崩溃）→ 无 DB 残留；若已入库（元数据 upsert 后某处失败）但无 link 无 keep_until → 由正常 GC 按规则回收，两条路径闭合。

---

## 六、热数据 Retention 与事件冷归档（连续前缀证明）

### 6.1 默认生命周期参数表（`DEFAULT_LIFECYCLE_POLICY`）

所有数值写进 `packages/storage/src/lifecycle/retention.ts` 常量并可由本机 `~/.workstation/config` 或 `meta` policy 覆盖（`inboxDedupTtlMs` 强制最小下限 7d）：

| 数据类别 | 默认保留参数 | 清理/归档触发条件与硬保护 |
| --- | --- | --- |
| `events` + `events_fts`（热库） | `hotEventsTtlMs = 14d` + **体积/行数双上限** `hotEventsMaxBytes = 3 GiB`、`hotEventsMaxRows = 1_500_000` | 时间 TTL 或体积/行数**任一先到**即触发有界冷归档；**必须成功写出 gzip 冷归档并校验 sha 后**，按 §6.2 连续前缀裁剪；绝不直接无归档 DELETE |
| `outbox`（`done`/`cancelled`/`orphaned`） | `outboxDoneTtlMs = 7d` | `updated_at < now - TTL` 且状态为终态；同事务解 `outbox` links 后删行 |
| `outbox`（`failed`） | `outboxFailedTtlMs = 14d` | 失败原因排障窗口更长；同事务解 links 后删行（`pending`/`leased` 未过期永不删） |
| `inbox_dedup` | `inboxDedupTtlMs = 30d`（下限 7d） | `received_at < now - TTL`；TTL 必须大于对应外部平台最大重试周期防重放 |
| `command_receipts` | `commandReceiptTtlMs = 30d` | 仅 `status ∈ (committed, failed)` 且关联 outbox 均已终态；防止仍会被引用的回执先丢 |
| `resource_leases`（历史已释放行） | `releasedLeaseTtlMs = 90d` | **只允许 `WHERE released_at IS NOT NULL`**（未释放行绝不进清理查询，SQL 写死条件） |
| `managed_processes`（已退出历史） | `endedProcessTtlMs = 30d` | 仅 `ended_at IS NOT NULL AND ended_at < cutoff` |
| `pool_backups`（rolling） | `7d` TTL + 每槽位最近 `3` 份 | 受 `pinned` 与 `quarantined` 最新恢复备份保护（§5.5）；只解 links 标 `cleaned_at`，审计行保留 |
| `jobs` 元数据行 | 默认长期保留（轻量）；`jobLogBlobSlimTtlMs = 30d`（可选开启） | 开启日志瘦身时仅对**无 `verification_evidence` 关联引用**且超 30d 的终态 job：同事务解 `job` log links 并置 `jobs.stdout_sha256/stderr_sha256 = NULL`，保持列与 link 同步 |
| 会话录制 wire 日志 | **单 binding 200MB 环形滚动**（已有 `workstation-architecture.md` §6.5） | 环形覆盖最旧段；任务 purge 时同步清理对应录制文件 |
| `derived-data/<slotId>` / 槽内 `Pods`/`build` | 不主动 TTL 清（热缓存资产） | 仅当磁盘进入 `critical` 水位时列出最大的非活跃槽位 DerivedData 建议清单，经用户确认或显式策略才清理**未被占用槽位**的 DerivedData（绝不清 `active` 槽位） |

### 6.2 为什么必须“连续前缀裁剪”——数学上保证不漏事件给下游

远程同步（`M5-PRO-02`）与本地增量读取都依赖 `seq > afterSeq` 游标加 `seq < oldestAvailableSeq - 1` 判断游标过旧。假设允许删除**任意区间**（比如删掉 `seq ∈ [10, 20)`，保留 1..9 和 21..100）：
- 一个持有游标 `afterSeq = 5` 的订阅者重连，`afterSeq (5) >= oldestAvailableSeq (1) - 1` 判定为“游标有效”，于是服务端只发 `seq > 5` 的事件（21..100）——**客户端永远漏掉第 10..19 号事件，而且双方都不知道发生过 gap！**

因此冻结**连续前缀不变量**：
> 任意时刻热库 `events` 表中存在的 `seq` 集合恒为连续整数区间 `[oldestAvailableSeq, maxSeq]`（或表为空时从 `oldestAvailableSeq` 起无事件）；任何被裁掉的事件必须是已删除的**最小 seq 连续前缀** `[1, oldestAvailableSeq)`。此时任何游标 `afterSeq < oldestAvailableSeq - 1` 当且仅当该游标缺失了已被裁掉的前缀事件——**无漏报、无误报**。

### 6.3 连续前缀安全 cutoff 与线程 `context_boundary_seq` 保护

直接按全局 `MIN(所有 thread.context_boundary_seq)` 截断有一个工程陷阱：如果某个废弃旧 thread 的 `context_boundary_seq` 停在 50（或 0），而全库已写到 seq=1,000,000，全局 cutoff 就永远卡在 50，`events` 表还是删不动！

为此引入两级边界规则（冻结进 `M1-DLC-01`）：
1. **正常活跃 thread**：`context_boundary_seq > 0` 且 thread 非长期闲置 → 严格保护，裁剪前缀 `cutoff` **不得超过**这些 thread 的 `context_boundary_seq`（取所有非豁免 thread 的最小 `context_boundary_seq`，与 `hotEventsTtlMs` 时间 cutoff 对应的 seq 取较小者）。含义：ContextFabric 还没把某个事件之前的上下文消费进 Capsule/ADR/稳定上下文块，这段原始事件就绝不从热库删。
2. **长期闲置已终态 thread 的豁免（防卡死）**：若某 thread 满足全部三条：① 所属 task（或 thread 本身）已终态（task.status 为终态或 thread 无 active binding）；② `thread_heads.updated_at < now - threadBoundaryIdleMs`（默认 `14d` 无更新）；③ 无活跃 `session_bindings`（`status` 非 closed/ended 或 `active_writer_key IS NOT NULL` 一律不算）——则归档器先为该 thread 在归档 manifest 中记录 `archivedThreadIds` 并在冷归档里包含其完整事件后，**视其上下文边界已随冷归档封存，不阻塞全局前缀推进**。这样既保护正在使用的上下文交接，又不会让一个废弃线程永久卡死全局账本清理。
3. **`oldest_available_seq` 维护**：存 `meta` 表 `key='storage.oldest_available_seq'`（JSON number 或整数字符串统一 `stringifyJson` 编码，初值 1）。每次裁剪在 `BEGIN IMMEDIATE` 事务内：
   - 校验当前 `meta` 中的 `oldest_available_seq` 仍等于本次归档起始 `fromSeq`（若已被上一次成功裁剪推进则幂等返回/跳过本区间，防止崩溃重试重复删或重复推游标）；
   - `DELETE FROM events WHERE seq >= ? AND seq < ?`（触发器 `events_fts_ad` 同步删 FTS）；
   - 分批 `DELETE FROM artifact_links WHERE owner_kind='event' AND owner_id IN (<已删区间 event_id>)`；
   - 更新 `meta` `storage.oldest_available_seq = toSeqExclusive`（只增不减，保证 `<` 新值的游标全部走 `history_archived` 分支）。

### 6.4 冷归档文件格式与读取方式

- 文件路径：`<stateDir>/archive/events/events-<fromSeq>-<toSeqExclusive>.jsonl.gz`（`node:zlib.createGzip` 流式写入，边写边对最终 gzip 字节算 sha256），同目录 `.manifest.json` 含 `{ fromSeq, toSeqExclusive, count, gzipSha256, uncompressedBytes, createdAt, archivedThreadIds }`（0600 权限，`.tmp` 写完 fsync 后原子 rename）。
- 冷归档默认**长期保留在本地归档目录**（gzip 压缩比高，纯文本 JSONL 事件体积很小；不参与 CAS 自动 GC），需要清理超老归档文件由用户显式 `workstation data archive prune` 操作，绝不自动删冷归档让历史不可追溯。
- `pageEvents` 遇到游标过旧抛 `VERSION_CONFLICT` + `reasonCode: 'history_archived'`，`details` 携带 `oldestAvailableSeq`、当前 `epoch` 以及覆盖请求的本地归档区间文件索引（可选 `archiveIndexPath`）——上层 SessionService 据此决定“重新拉 snapshot”或“本地读归档回放”，M5 `sync-server` 则直接映射为协议既有 `{ type: 'snapshot_required' }`。

---

## 七、磁盘容量配额与高低水位（防止把磁盘写爆）

### 7.1 阈值常量（默认冻结值）

| 参数 | 默认值 | 说明 |
| --- | ---: | --- |
| `casHighBytes` | `20 GiB`（`20 * 1024^3`） | CAS `SUM(bytes)` 超过此值进入 `pressure`（触发有界 GC/retention） |
| `casLowBytes` | `12 GiB` | 迟滞回差下限：进入 `pressure` 后持续清理直到 CAS 低于此值才回 `ok`（防止在阈值边缘来回震荡反复 GC） |
| `warnFreeDiskBytes` | `40 GiB` | 文件系统可用空间低于此值进入 `warn`（提醒用户清理/扩容，UI 显示容量横幅） |
| `minFreeDiskBytes` | `20 GiB` | 文件系统可用空间低于此值进入 `critical`（拒绝非关键大对象写入，保护系统与 SQLite 正常写） |
| `maxArtifactBytes` | `2 GiB` | 单个 `putStream` 对象硬上限（超出流式中止并删 `.tmp`；`M5-PRO-03` 传输上限同样 2GB） |
| `maxEventPayloadInlineBytes` | `16 KiB` | 单事件内联 JSON 文本软上限（超过的文本块外置 CAS 存 preview + sha，防止超大 payload 撑大行与 FTS） |
| 单 Job 日志 spool 软上限 | `512 MiB` | 超限继续流式写 CAS 分段文件，不把完整大日志驻留内存或无限长单行解析；`readSlice` 只按窗口读 |
| 录制文件（wire replay） | `200 MiB` / binding | 环形滚动（已有契约） |

### 7.2 分级响应矩阵（`assessCapacity` 输出 `level` 驱动行为）

| `level` | 判定条件 | 自动动作 | 允许 / 拒绝的写入 |
| --- | --- | --- | --- |
| `ok` | 未触发下面任何阈值 | 正常周期调度（每 15 分钟 sweeper 增量清理） | 全部允许 |
| `warn` | `freeDiskBytes < warnFreeDiskBytes` 或 DB/WAL 超软阈值 | 触发一次 `sweepRetention`（解过期 links）并记录提醒；UI 状态栏/池面板显示容量告警 | 全部允许 |
| `pressure` | `casBytes > casHighBytes`（且磁盘未 critical） | 触发一轮 `collectGarbage`（仍守 `graceMs` 与 links 保护）+ 池 rolling 备份滚存清理；循环至 `casBytes <= casLowBytes` 或无可再清安全项为止，绝不为腾空间强删活跃/pinned 引用 | 允许所有写入（边清边写）；若连续两轮后仍高于高水位则升 `critical` 保护策略 |
| `critical` | `freeDiskBytes < minFreeDiskBytes` | 告警事件 + 最高优先级清理安全可回收 CAS 与过期 derived-data 候选建议；暂停非关键大 artifact 摄入 | `canAcceptArtifactWrite(bytes)` 对 `bytes > 1MB` 的非关键对象（录屏、非必需重复构建日志副本）返回 `false` → 上层走降级（只存截断摘要并在 evidence 标 `artifactSkippedDueToDiskPressure`）；**核心 `events`/任务状态/租约小事务照常写入不受阻**（SQLite 自身写入只占 KB 级，停机状态反而更危险） |

可用空间读取统一 `fs.statfsSync(stateDir)`：`freeBytes = stat.bavail * stat.bsize`（`bavail` 为非 root 用户真正可用块数，比 `bfree` 准确，已在 Node 24 实测字段存在）。

### 7.3 临时目录与锁文件治理
- `~/.workstation/tmp-index/`（`GIT_INDEX_FILE` 临时索引目录）：正常 finally 删除；启动时对 `mtime` 超 24h 且非当前进程打开的临时 index 文件清扫。
- `host-locks/`：锁库只给**有限持久资源键**创建（`slot:<slotId>`、`in-place:<sha256(realpath)>`、`git-common:<sha256>`、`ftc-user-config`、`ftc-cli-latest`、`build-permit:*`）。禁止为每个一次性临时文件路径造 `path:<随机临时路径hash>` 锁库（路径级检查在共享主库 `resource_leases` 内做就行，不需要为它建独立宿主锁库——只有跨主库也需要互斥的持久物理槽位/工程根才建宿主锁库）。这样锁库文件数量有天然上界（几十~几百个），无需删除任何锁库文件。

---

## 八、一致性快照备份与恢复（DB + CAS 不撕裂）

### 8.1 为什么不能直接 `cp workstation.db`

运行中的库处于 WAL 模式，最新已提交事务可能还在 `workstation.db-wal` 里；直接 `cp workstation.db` 会漏掉 WAL 中最近的事务甚至拿到半个 B-tree 页（若写中途复制）。同时 CAS 文件在另一个目录，随意分两步拷贝会出现“DB 里引用的 sha 在 CAS 里已被 GC 删了”的撕裂。

### 8.2 无停机一致性快照协议（`createConsistentSnapshot`）

设计要点：**只暂停 CAS GC（几秒~几十秒），不暂停业务事件写入**，保证业务完全无感。

1. **建立 staging 目录**：在快照目标盘（默认 `<stateDir>/snapshots` 或用户指定外置盘目录 `outDir`）创建 `<outDir>/.staging-<snapshotId>/`（`0700`），保证同文件系统以便最后原子 rename。
2. **申领 GC 暂停租约**：通过 `LeaseCoordinator`（或注入的进程内互斥 seam）获取 `resourceKey = 'cas-backup-gc'`, `kind = 'custom'` 租约；`M0-ART-01` `collectGarbage` 开头检查该租约/锁存在即推迟本轮。`M0-ART-01` 的 `recoverGcTrash` 在恢复 `artifacts` 行路径时与 GC 同样尊重该锁。
3. **一致性导出 SQLite**：对源库连接先执行一次 `PRAGMA wal_checkpoint(PASSIVE)`（尽量合并 WAL，非必须），然后用独立连接执行参数化 **`db.prepare('VACUUM INTO ?').run(stagingDbPath)`**（已实测 Node 24 支持）。SQLite `VACUUM INTO` 在数据库内部按一致性读事务生成一份完整、紧凑、无 WAL 依赖的新 `.db` 文件，不需要手工拷 `-wal`/`-shm`。
4. **固定 CAS 引用清单**：打开 `stagingDbPath`（只读）执行 `PRAGMA integrity_check`（必须为 `ok`）与 `PRAGMA foreign_key_check`（必须空），读取该快照时点 `artifacts` 表全部 `(sha256, rel_path, bytes)`，排序生成 `artifacts-manifest.json` 并计算整体清单 SHA-256。**此刻起只关心这份 manifest 列出的文件集合**——备份期间新 `putStream` 进来的对象不在 manifest 里，拷不拷都完全不影响快照自洽性。
5. **拷贝 CAS 对象并校验**：按 manifest 把 `~/.workstation/artifacts/<rel_path>` 拷贝到 `<staging>/artifacts/<rel_path>`（保持 `<aa>/<bb>` 子目录结构）。macOS APFS 上优先 `cp -c`（clonefile 写时复制，**秒级完成且初始几乎不占额外磁盘块**；若跨卷或非 APFS 不支持则回退普通流式复制），目标权限确保 `0600`。全部拷完后计算每个 staging 副本的 SHA-256 与文件名 sha 核对（默认 `verifyMode: 'all'`，超大可指定 `'size'` 或 `'sample'` 并写入 manifest 标明校验强度）。**因为 GC 从第 2 步起一直暂停，manifest 中的所有源 CAS 文件绝不会在此窗口被删除或移动**——这从机制上杜绝了撕裂。
6. **写快照总清单并原子发布**：写 `<staging>/snapshot.json`（含 `schemaVersion:1`、`snapshotId`、创建时间、`dbSha256`、`dbBytes`、`artifactsManifestSha256`、对象数与总字节、`minReaderVersion`、`gitHead`（工作台自身代码版本，可空）、`verifyMode`），释放 GC 租约。将 `<outDir>/.staging-<snapshotId>` 原子 `rename` 为 `<outDir>/snap-<snapshotId>`，再以 tmp+rename 原子更新 `<outDir>/latest.json` 指向该快照 ID。任何中途失败只清理自己的 `.staging-<snapshotId>` 目录，绝不动已有正式快照。
7. **代数轮换**：按 `keepGenerations = 3`（默认保留最近 3 代完整快照）只删除 `<outDir>` 下命名严格匹配 `snap-*`、不是当前 `latest` 指向且不是本次新建的最老快照目录（删除前 `realpathSync` 确认仍在 `outDir` realpath 内、且目录内存在合法 `snapshot.json` 自证身份——**双重条件防误删用户在同盘放的其他目录**）。
8. **推荐触发时机**：每日一次低峰自动快照（由守护进程定时器触发 `M1-DLC-01` 接口）、**每次数据库 schema 迁移（`runMigrations` 检测到存在未应用迁移且库非空）之前自动强制做一次迁移前快照**，失败快照存在则允许迁移，缺失则阻止自动迁移并提示人工备份。

### 8.3 恢复对账与“租约状态净化”（`verifyAndStageRestore`）

直接拿几天前的备份 DB 起服务是**危险的**：备份时刻某个 `session_bindings` 可能写着 `active_writer_key = 'th-9'`（进程早死了，恢复后 Workstation 会以为仍有活写者而永远拒绝接管或误判双写）；`pool_slots` 可能写着 `active`（槽位目录里的内容早已过了好几天）；`outbox` 可能停在 `leased`（租约早已过期）。

因此恢复必须分两步：**先恢复到隔离空目录校验+净化，再人工停机替换**。

1. **安全目标目录检查**：`targetDir` 若已存在且非空立即拒绝（报错退出，绝不清空用户目录）；`targetDir` 不存在则在同级创建临时目录 `<targetDir>.staging-<id>` 完成后原子 rename 成 `targetDir`。
2. **快照完整性与兼容性验证**：校验 `snapshot.json` 中 `dbSha256`、`artifactsManifestSha256`；对拷贝到目标位置的 `workstation.db` 重新跑 `PRAGMA integrity_check` 与 `foreign_key_check`；核对 `schema_migrations` 最高版本与 `min_reader_version` 不超过当前代码支持范围（旧备份由当前代码执行正常迁移升级；比代码更新的备份拒绝降级打开）；按 `verifyArtifactHashes`（`'all' | 'size' | 'sample'`）校验 CAS 文件，把缺失文件如实记入 `missingArtifacts[]`（`pool` 恢复缺 bundle 时 health check 会拦住，UI 显示哪些备份不可恢复）。
3. **租约/锁/状态净化（在目标副本 DB 内单事务执行）**：
   - `session_bindings`：把所有 `active_writer_key IS NOT NULL` 的行置 `active_writer_key = NULL`；把所有非终态 `status` 改为 `'restored_needs_reconcile'`（让 SessionService 启动后按既有“未知状态先查 session 文件与 PID”协议对账，而不是直接当成活着的会话发 prompt）。
   - `outbox`：把 `status = 'leased'` 的行全部重置为 `status = 'pending', lease_owner = NULL, lease_expires_at = NULL`（重置后旧 worker 已不存在，安全由新实例领取；执行幂等性由 `command_receipts` 与下游 dedupe key 保证）。
   - `pool_slots`：把所有 `state IN ('reserved', 'active', 'releasing')` 的行改为 `state = 'quarantined', enabled = 0`（**绝不恢复后直接当 available 分给新任务**；启动后由池的 `reconcileOnStartup` 对这些槽位重新备份还原、过健康门禁才回池）。
   - `resource_leases`：把所有 `released_at IS NULL` 的行改为 `state = 'released', released_at = now`（因为上面 `pool_slots` 已全部安全隔离或本就 available，释放历史陈旧租约记录不会放出脏槽位，反而避免新实例启动时被一堆死租约的宿主锁/部分唯一索引卡死）。
4. **上线切换（Runbook 人工确认步骤）**：停掉所有 workstationd / workstation-runner 进程 → 把原 `~/.workstation` 整体 `mv` 为 `~/.workstation.pre-restore-<ts>`（保留回滚后路，不删除）→ 把验证净化后的目录内容移入 `~/.workstation` → 检查权限 `0700`/`0600` → 启动 workstationd → 跑 `doctor` + `reconcileOnStartup` + 抽查任务事件回放。确认无误后再由用户自行清理 `.pre-restore` 旧目录。
5. **恢复演练测试**：`M1-DLC-01` 的 `backup-restore.test.ts` 包含“快照期间后台持续写入”和“恢复到空目录后四类锁状态全部净化且业务原字段完好”的自动化测试，保证恢复不是纸面流程。

---

## 九、安全、隐私与数据清除边界

| 项 | 规则 |
| --- | --- |
| 权限矩阵 | 所有工作台创建的数据目录（含 `artifacts/` 分片目录、`.gc-trash`、`.staging` 快照目录、`archive/`、`host-locks/`）一律 `0700`；所有文件（db/wal/shm、CAS 对象、trash 文件、归档 `.gz` 与 manifest、快照 DB 与清单）一律 `0600`。`putStream` 用 `fs.openSync(tmp, 'w', 0o600)` 或写后 `chmodSync(0o600)`（防 umask 差异），rename 保留 mode |
| `SecretRef` 与 token | `SecretRef` 只在 Job spawn env 注入时解析，返回值不入 `events`、不入 `events_fts`、不入 CAS 日志（JobRunner 对 stdout/stderr 落 spool/CAS 前跑脱敏管道，与录制脱敏共用 redactor；无法脱敏的原始临时 spool 文件权限 0600 且完成后按保留期删除） |
| `events_fts.body` 索引白名单 | 只索引脱敏后纯文本摘要：如 `user_message` 的脱敏文本 preview、`assistant_message` 的文本 preview、`task_title`/`work_unit` 标题、Gate 标题；**不索引** `tool_started` 原始 input 全 JSON、工具 stdout 原文、terminal 控制流、环境变量块。宁可搜不到某行原始 stderr（走日志 artifact `readSlice` 查）也不在搜索索引里泄露 token |
| CAS bundle 敏感性 | `git bundle` 含完整提交历史（可能含已删文件历史内容），按敏感数据同等对待：0600 存储、7d rolling TTL、不跨 Runner 传输给无权限主体（远程拉取 `pool_backups` 内容需 `task:read` 或更高 scope 并走鉴权通道，不暴露无鉴权静态文件路径 URL） |
| 审计不可篡改 vs 用户删除权 | 默认审计链 append-only 不可篡改；用户行使“清除某任务敏感内容”权利时必须走显式 `purge`（§3.3 软清理：擦除正文/上下文/解 links/清事件与 FTS，保留不含敏感内容的任务 id/状态壳与操作审计记录），并在审计日志记下 purge 动作本身 |

---

## 十、M5 多 Runner 下的数据归属（SSOT）与同步边界

原则：**Control DB 是全局编排与审计唯一权威；Runner 本地 SQLite 是“执行命令去重 + 事件暂存 spool + 本机资源状态”的容灾缓冲，不反向覆盖 Control 已完成事实。**

| 数据类别 | Control DB（唯一权威） | Runner 本地 SQLite / 磁盘（缓冲或副本） | 同步与冲突裁决规则 |
| --- | --- | --- | --- |
| `events` 业务账本 | 权威 `events` + `thread_heads`（epoch/seq） | `runner_event_spool`（`seq` 本地自增、`event_id UNIQUE`、`acked_at`） | Runner 先写本地 spool 再经 WSS 上报；Control 按 `event_id`/`dedupe_key` 幂等落库并回 ack；Runner 收到 ack 后只把 `acked_at` 打上，**`acked_at` 非空满 24h 才允许清理 spool 行**（保留 24h 覆盖最长断连恢复窗口，24h 内即使 Control 说收到了也不删本地以防对账需要重放） |
| 命令去重 | `command_receipts`（跨请求幂等） | `runner_command_receipts`（`M5-RUN-01`，含 `fencing_token`） | 同 `command_id` + `payload_hash` 幂等；Runner 收到 `fencing_token` 小于本地已见最大 token 的命令直接拒收（generation fence），陈旧控制指令绝不在新纪元执行 |
| `jobs` / `managed_processes` | Control 存聚合视图与终态结果（由 Runner 事件投影） | Runner 本地进程表负责**本机精确进程回收**（PID/pgid/start token 只有本机查最准） | 进程存活判定以 Runner 本地 start token 核对为准；Control 不凭心跳过期直接假设远程进程已死（先标失联/quarantine，重连对账） |
| `session_bindings` 写者租约 | `active_writer_key` / generation 权威在 Control | Runner SessionHost 内存态只是执行代理 | 同一时刻只允许一个 Runner 持有某 binding 的写者租约（Control fencing_token 单调递增） |
| CAS 大对象 | Control 本地/共享 CAS 是长期读取源（`artifacts` 元数据 + `artifact_links`） | Runner 本地 CAS 缓存（同 sha256 内容寻址天然不可变！） | 内容寻址意味着**副本无需冲突合并**：同 sha256 内容字节必然相同。Runner 上传走 `M5-PRO-03` 分块续传，整文件 sha256 校验通过才入正式 CAS 并由 Control 写 `artifacts` + `artifact_links`。Runner 本地缓存未上传确认的 `.part` 超 TTL 清理，已入本地 CAS 但未被 Control link 的副本按 Runner 本地 LRU/容量策略淘汰（删本地副本不影响 Control 已 link 数据） |
| `pool_slots` / 目录池 | `pool_slots`/`resource_leases` 带 `runner_id` 分区，逻辑归属 Control | 槽位物理目录与宿主锁库在本 Runner 机器 | 跨机迁移走 `WorkspaceBundle` / git `ChangeSet`，不直接拷热槽位；Runner 失联期间其 `active` 槽位不分配给别人，重连后先 `reconcileOnStartup` 再恢复调度 |
| 远程租约（跨机） | `005_remote.sql` `distributed_leases`（`M5-SCH-02`） | Runner 本地 flock/SQLite 锁辅助 | 跨机租约只看 `distributed_leases`；本机目录互斥仍由 `resource_leases` + 本地锁库保证，两层各管各的作用域 |

---

## 十一、落地映射、接口暴露与验证状态

### 11.1 本轮 SQL 与任务卡改动清单

- **`packages/storage/migrations/001_core.sql`（预置阶段直接修订，无迁移序号空洞）**：
  - 新增 `events_fts_ad` 触发器（`AFTER DELETE ON events` 按 `rowid = old.seq` 清 FTS）；
  - `artifacts` 新增可空 `keep_until INTEGER`；`artifact_links` 外键保持 NO ACTION 作为误删拦截护栏；
  - `session_bindings` 新增可空 `workspace_set_id`（FK SET NULL）与 `pool_slot_id`（FK SET NULL）及对应索引；
  - 新增第 **28** 张表 `pool_backups`（`tier`、`backup_kind`、`keep_until`、`cleaned_at`、CHECK 与部分唯一/普通索引）。
- **原地更新任务卡（`files` 均不变，保持并行所有权零冲突）**：
  - `M0-STO-01`：校验 28 表、触发器、`pool_backups` CHECK、`keep_until` 与新增外键 SET NULL 行为，durabilityMode 可配说明。
  - `M0-STO-02`：FTS 显式 `rowid=seq` 与脱敏白名单 `body`；`event`/`outbox` 同事务直接参数化写 `artifact_links`（**不 import `@workstation/artifacts`**，保持与 `M0-ART-01` 并行、不拉长关键路径）；`meta` `storage.oldest_available_seq` 与 `pageEvents` 的 `history_archived` 判定。`dependsOn` 保持不变（`['M0-STO-01', 'M0-CON-02']`）。
  - `M0-ART-01`：把原“同事务内 unlink 文件、扫业务列引用”修正为 **9 类 `ARTIFACT_OWNER_KINDS` + 注入扩展、纯 SQL 候选、`.gc-trash` 可逆 rename + FK NO ACTION 并发保护 + COMMIT 后 unlink + 启动 `recoverGcTrash` 崩溃自愈 + `keep_until` 默认保护 + 0600/0700 权限 + `sweepTempFiles`**，默认 `graceMs=900000`（15 分钟），`collectGarbage` 尊重 `cas-backup-gc` 备份租约推迟本轮。
  - `M1-LPB-01`：池备份元数据持久化到 `pool_backups` 表并同事务写 `artifact_links('pool_backup', id)`（`lease.meta` 只存 `poolBackupId`），实现 `enforcePoolBackupRetention`（默认 keep 3 + TTL 7d + pinned/quarantine 最新备份保护 + `cleaned_at` 诚实状态），`pool.inspect` 输出 `blobAvailable`。
- **任务 `M1-DLC-01`（`M1.json`，收口后 size **L / 4 WU**，`integration`，依赖 `M0-STO-02`/`M0-ART-01`/`M1-LPB-01`）：**
  - 独有 **9 个文件**（与所有无序任务零重叠）：`packages/storage/src/lifecycle/{retention,watermarks,backup,restore-verify}.ts` 与对应 2 个测试文件 + 控制面 `packages/contracts/src/control/data.ts`（`dataControlSpecs`）、`apps/workstationd/src/routes/data.ts`（`router.register(spec, handler)` 调 `ctx.lifecycle`）、`apps/workstation/src/commands/data.ts`（`workstation data` CLI）。由 `M3-DMN-01`（显式 `dependsOn` 本任务）将 `dataControlSpecs` 合入 `registry.ts` 并在 `composition.ts` 注入 `ctx.lifecycle` 与周期定时器。
  - `@workstation/storage` 源码本身仍只依赖 `@workstation/contracts`（生命周期解 links 通过构造函数注入端口，不反向 import `@workstation/artifacts`/`@workstation/workspace`）；路由与 CLI 通过自动发现加载、不修改 `composition.ts`/`bin.ts`/`package.json`。
  - **架构与性能收口后全量真实统计**：**154 任务、355 WU（S/M/L = 9/117/28），全局关键路径仍为 53 WU（18 任务）**，0 环、0 无序文件冲突；`package-exports-contract.json` 预声明为 **37 个包 419 个子路径**（原 `/**` 包全部展开为精确文件后自动纳入），所有 `package.json` 无需后续改动。
  - `control/registry.ts` 由 `M3-DMN-01`（在 `M1-DLC-01` 之后）把 `dataControlSpecs` 与 `poolControlSpecs` 统一合入；启动自检 `router` 方法集与 `registry` 一致。

### 11.2 已实测 vs 待实现后测试

- **本轮已实测**：28 表建表（含 `BEGIN IMMEDIATE` 单事务内执行）与幂等重跑；FTS 触发器删除同步；`keep_until` + `NOT EXISTS` 候选 SQL 结果正确；`artifact_links` 外键 NO ACTION 拦截有引用删除、解 link 后删除成功；`pool_backups` 全部 CHECK/FK 行为；`session_bindings` 新列外键 SET NULL 与 `workspace_sets.task_id` CASCADE 真实行为；`VACUUM INTO ?` 参数绑定与 `fs.statfsSync` 字段；Backlog 154 任务 DAG/文件所有权与 exports 契约生成。
- **待任务实现后验证（已写成任务卡强制测试项）**：可逆 GC 在并发新 link 注入与进程在 `.gc-trash` 各阶段崩溃下的恢复测试（`M0-ART-01`）；冷归档 gzip sha 校验、边界保护与崩溃重试幂等（`M1-DLC-01`）；快照拷贝期间持续写入下的一致性验证与恢复后租约净化测试（`M1-DLC-01`）。操作手册见 [`../plan/runbooks/data-backup-and-recovery.md`](../plan/runbooks/data-backup-and-recovery.md)。

---

## 十二、可视化入口

`docs/design/index.html` 新增第 **10** 张流程图 **`data-lifecycle`**（`#/flow/data-lifecycle`）：

- 画出数据全景与 SSOT、同事务写入与 `artifact_links` 引用收口、Retention sweeper（TTL + 连续前缀冷归档证明与边界保护）、可逆 CAS GC（孤儿对账 → `.gc-trash` rename → 外键保护 DELETE → COMMIT 后 unlink / 冲突还原）、高低水位响应、无停机快照备份与恢复租约净化全链路，附 2 个可播放剧本（“并发 GC 与新 link 竞态不丢文件”与“备份撕裂防护 + 恢复净化”）。
