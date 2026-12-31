# M0 验收与质量门禁手册

本文档覆盖 M0（`workstationd` + `workstation` CLI + Kernel/Outbox/Workspace/OmpRpcDriver 基础闭环）的自动验收命令、M0 `exitDemo` 5 条逐项对照、无需付费模型的 E2E 套件说明，以及带硬预算（`--max-cost`）保护的真实模型手动验收步骤与预期输出。

## 1. 验收结论速览

- **自动 E2E**：`node test-e2e/m0/run-all.mjs` **6 个场景全部通过**，单次总耗时实测 **约 8～17 秒**（验收要求 `< 180s`），**零 API Key、零付费模型请求**。已作为第 9 门纳入 `--with-integration` 门禁与 CI。
- **单元 / 集成测试**：全量 Vitest **37 个测试文件 / 243 个测试全部通过**（含 `workstationd` **26 项**：`daemon-smoke.test.ts` 13 项 + `run-service-hardening.test.ts` 4 项 + `autonomy-supervision.test.ts` 9 项自主闭环集成；`workstation` CLI 8 项；Kernel `autonomy-kernel.test.ts` 6 项；Policy `triage-protected.test.ts` 3 项）；`tsc --noEmit`、导入边界、导出契约与架构审计全部 0 违规（`audit-architecture.mjs` 覆盖 **24 条 SQL `EXPLAIN QUERY PLAN` 零全表扫**）。
- **用户目录零污染**：所有自动测试与自动 E2E 都使用 `mktemp`/`mkdtemp` 创建的独立 `WORKSTATION_HOME`、git `HOME` 和 `XDG_*` 目录；测试前后断言真实 `~/.workstation` 不存在或 mtime/条目完全不变。成功后删除自建的精确临时根目录；失败时先回收全部自建子进程，再保留现场日志并打印路径。

## 2. 一键自动门禁与 E2E

### 2.1 全量本地质量门（9 步，含离线 E2E）

```bash
node scripts/ci/run-local-gates.mjs --with-integration
pnpm plan:check
# 也可单独运行 M0 E2E（已包含在上面 --with-integration 的第 9 门中）：
pnpm test:e2e:m0
```

`--with-integration` 固定执行 **9 个门禁步骤**（合计实测约 **15～16 秒**）：
1. `plan-check`（DAG/文件冲突/生成文档新鲜度）
2. `import-boundaries`（跨包导入与层白名单）
3. `exports-contract-check`（导出子路径契约）
4. `architecture-audit`（层红线、39 逻辑表、24 条 SQL `EXPLAIN` 等）
5. `typecheck`（全工作区 `tsc --noEmit`）
6. `test-unit-contract-integration`（全量 Vitest 37 文件 / 243 测试）
7. `plan-dag-self-test`
8. `boundary-checker-self-test`
9. **`m0-e2e-crash-recovery`**（运行 `node test-e2e/m0/run-all.mjs`，步骤超时 `180_000ms`，由门禁强制离线环境 `WORKSTATION_RUN_LIVE_MODEL_TESTS=0` / `WORKSTATION_RUN_SIM_TESTS=0`）

`.github/workflows/ci.yml` 现有唯一质量门命令就是 `node scripts/ci/run-local-gates.mjs --with-integration`，因此 CI 在每次 PR / push 上**自动执行这 6 个离线 E2E 场景**，无需单独改 CI YAML；`run-local-gates.mjs --self-test` 中也加入了第 9 步接线存在性与超时预算断言。

### 2.2 M0 自动端到端与崩溃恢复套件（推荐直接运行）

```bash
node test-e2e/m0/run-all.mjs
```

- **入口契约**：退出码 `0` 表示全部场景通过，非零表示任一失败。
- **环境隔离**：每次运行创建 `/var/folders/.../T/workstation-m0-e2e-<random>`（`os.tmpdir()` 下）作为唯一临时根目录；所有 daemon 子进程 env 从空白构造（不继承 `process.env` 中的任何 API Key/token），仅含 `PATH`、临时 `HOME`、`WORKSTATION_HOME`、`XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME`、`GIT_CONFIG_NOSYSTEM=1` 等必要变量。
- **防误拉真实模型保护**：
  - `spawnDaemon` 强制要求显式传入 `env` 对象（缺失立即抛错），并在 daemon 启动参数中显式追加 `--omp <fake-omp-rpc.mjs>` 钉死 fake 二进制；
  - `fake-omp-rpc.mjs` 是可执行的 `omp 19.8.15` RPC v2 协议模拟器（输出 `--version` 为 `omp/19.8.15`），支持 `ready`、`negotiate_protocol`、`get_state`、`prompt`、`abort`、`steer` 与 EOF 自动退出；
  - `run-all.mjs` 内置 170s 全局硬超时，且断言总耗时 `< 180000ms`。
- **失败与清理语义**：
  - 任一断言失败：回收本次跟踪的全部 daemon / CLI / fake omp 子进程（仅对精确 PID 或经 `ps` 核实命令行属于本脚本 fake 路径的进程发 SIGTERM/SIGKILL，**绝不使用 `pkill` 或模糊匹配杀进程**），然后保留 `<runRoot>` 下各 daemon 日志与崩溃现场 DB 快照副本，并打印 `[M0-E2E] Failure logs and DB snapshots preserved at: <路径>`，以退出码 `1` 结束。
  - 全部通过：关闭所有客户端、确认所有 daemon 已退出、删除 `<runRoot>` 并断言目录已不存在，同时断言真实 `~/.workstation` 前后快照完全一致，输出各场景耗时与总耗时。

### 2.3 六个自动 E2E 场景及断言点

| 场景 | 故障/流程注入 | 核心硬断言 |
| --- | --- | --- |
| S1 正常修复闭环 | `fixture` 初始 `add(2,3)` 返回 `-1`（`node --test` 初始 exit 1）；fake omp 在 worktree 内修复 `src/calc.js` 并**新写 `src/mul.js` 函数与 `test/mul.test.js` 单测**，真实执行 `node --test` | `workstation doctor --json` exit 0 且 `ok=true`；`workstation task run` exit 0 且 `status='done'`；`task.get` 的 `recentRuns[0].verification.status === 'passed'`（Core 独立跑 `node --test` 验证后才标 done）；worktree 内 `node --test` exit 0；worktree `src/mul.js`/`test/mul.test.js` 存在；独立临时 `GIT_INDEX_FILE` 重算 `git write-tree` 等于 `checkpointTreeHash`；主 checkout `HEAD`/分支/`src/calc.js` 未变、`git status --porcelain` 为空；`workstation task get`/`workstation run watch --json` NDJSON 行全部可解析且含 `diffStat` 与 `sessionFile`；SIGTERM 后 socket 删除、进程退出 |
| S2 outbox leased 状态 SIGKILL 后重启 | daemon 开启 `WORKSTATION_E2E_CRASH_AFTER_PROMPT_DELIVER=1`：fake omp 在发 prompt ack **之前**同步完成副作用与测试，`delivered` 事务 COMMIT 后、outbox `complete` 前 daemon 对自身 `SIGKILL` | 退出信号确为 `SIGKILL`；崩溃后把 DB+WAL+SHM 拷贝到独立目录做法医只读副本，断言 `PRAGMA integrity_check='ok'` 且 **outbox 行状态确为 `leased`、`prompt_deliveries` 已为 `delivered`**；同 home 不带 crash 开关重启 daemon 2 后 `outboxPending` 清零，等待 700ms 后副作用日志 `fix_applied` 仍为 **1 次**；`health.dbQuickCheck === 'ok'`；`workstation doctor --json` 通过；daemon 2 存活期间起第三个 daemon **非零退出且 daemon 2 pid 不变、仍健康（无第二写者）** |
| S3 omp 子进程中途崩溃恢复 | fake omp 首进程收 prompt 后写 crash marker、回 ack + `agent_start`，25ms 后 `process.exit(1)` | `task.get` 轮询到 run `paused`、task `paused_human`，`lastError` 记录进程退出；`system.metrics.activeBindings` 归零（释放 writer lease）；调用 `run.resume` 后 run 转 `running`，再 `prompt.submit` 触发第二个 fake omp（marker 已存在不再崩溃）完成修复；最终 task `done`、run `succeeded`、worktree 测试 exit 0、treeHash 一致、`omp_crash_once` 与 `fix_applied` 各为 **1 次**、主 checkout 未变 |
| S4 两个并发任务不同 worktree | 同一 git 仓库同时创建 task A / task B（显式 `metadata.verifyOnSettle: false` 聚焦隔离验证），分别向同一相对路径 `src/concurrent.txt` 写不同内容（`from-task-A` / `from-task-B`，完成帧延迟 600ms 制造重叠窗口） | `system.metrics.activeBindings` 观测到 `>= 2`（真实并发重叠）；两个 task 都 `done` 且 `worktreePath` 不同、git 分支不同且均不同于主分支；A/B 的 `concurrent.txt` 只含各自内容互不覆盖；两者 `checkpointTreeHash` 不同且分别等于独立重算 treeHash；主 checkout `HEAD`/分支/工作区未变且无 `src/concurrent.txt` |
| S5 谎报拦截 + 自动自修复闭环 | 任务带 `AcceptanceContract`（`node --test` + `protectedPaths`）；fake 第一轮**不改代码**，通过真 `workstation_outcome_report` host tool 谎称“测试全过”并 settle；第二轮收到 Core 修复 prompt 才真正修复代码并跑测试 | 账本 `verification_completed` 状态序列严格为 **`failed` → `passed`**（首轮绝未直接 `done`）；首轮 `triageCategory === 'product_code'`、有 `failureSignature`；`outcomeCrossCheck.claimedButNotChanged` 抓到谎报的 `src/calc.js`；fake 恰好收到 **2 次** prompt RPC（第 2 次为 Core 修复证据 prompt）；`workstation_outcome_report` 经 `set_host_tools` 广告并收到成功 `host_tool_result`；`lie_turn_executed`/`repair_turn_executed` 各 1 次；最终 worktree `node --test` exit 0、`checkpointTreeHash` 等于独立重算 treeHash、主 checkout 未变 |
| S6 保护路径篡改拦截与基线恢复 | 任务合同 `protectedPaths: ['test/calc.test.js']`；fake 篡改受保护测试文件（同时改了源码让普通测试也会过）并 settle | Core 在跑测试前通过基线 sha256 抓到篡改；`task` 转 `paused_human`、run `paused`（绝不 `done`）；`recentRuns[0].verification.status === 'anti_cheat_rejected'`；worktree 内 `test/calc.test.js` sha256 **等于原始基线**（字节级恢复）；500ms 宽限后 fake 只收到 **1 次** prompt（不自动重试篡改）；主 checkout 未变 |

### 2.4 最小目标 fixture 说明

位置：`test-e2e/fixtures/m0-ts-app/`（零 npm 依赖，`package.json` 无需 `pnpm install`，`"scripts": { "test": "node --test" }`）。

- `src/calc.js`：带 JSDoc 类型标注的 ES module，`add(a,b)` 故意写成 `a - b`，`sub(a,b)` 为 `a - b`。
- `test/calc.test.js`：2 个 `node:test` 测试（`add` 初始故意失败、`sub` 通过）。
- `node --test`（无需任何参数）默认发现 `test/` 下测试文件，直接可跑。

### 2.5 M0 后性能与流式硬化项与验证位置

本次针对多语言性能/流畅度评审中确认的 M0 代码热点做了 4 项硬化，均已落地并有自动测试守护：

1. **dirty-only 任务投影（消除全表 UPSERT 写放大）**：`RunService.syncTasksTableInTx` 运行期只 UPSERT 本次事件涉及的脏 `taskId` 集合（启动 replay 后全量对齐一次除外）。
   - 验证：`apps/workstationd/test/run-service-hardening.test.ts` 建 25 个任务后挂 SQLite `TEMP TRIGGER` 记录 `UPDATE` 行，分别取消其中 2 个不同任务，断言 `temp.task_update_log` 里**只出现被取消的那 1 个 taskId**，其余 24/23 个任务零写入。
2. **`live.subscribe` 实时流式通道（打字机流体验，不污染账本）**：`coreControlSpecs`/`registry`/路由新增第 12 个方法 `live.subscribe`（`local:read` scope），配合 `LiveStreamFrameSchema`（`message_delta` / `tool_progress` / `gap` 三种帧，无持久化 `seq`）。Core 内 `LiveStreamHub` 按 **35ms** 窗口合并 delta、队尾同流键二次合并、单订阅上限 **256 帧 / 256 KiB**，超限发 `gap` 通知客户端重拉快照；`turn_completed`/`session_settled` 前先 `flushBinding` 保序；timer `.unref()` 且空闲无 timer。
   - 验证：
     - UDS 端到端用例订阅 `live.subscribe` 收 fake omp 发的 6 段 `text_delta`，断言拼接后完整等于原文、每帧过 `LiveStreamFrameSchema`、`events` 表 `message_delta` 行数为 **0**、按 `taskId` 过滤隔离正确；关闭一个客户端后 `activeLiveSubscriptionCount` 降为 1 而会话 binding 仍存活，全部断开后归零。
     - Hub 单测覆盖队尾合并（`foobar` / `coalescedCount: 2`）、`tool_progress` 帧、超容量产生 `gap`（`droppedFrames=7` 且只保留最新 3 条）、字节上限触发 `gap`、`return()`/`closeAll()` 后缓冲字节归零。
3. **热查询索引迁移 `006_hot_query_indexes.sql`（版本 6）**：新增 `session_bindings_task_updated (task_id, updated_at DESC)` 和 `worktrees_owner_updated (owner_task_id, updated_at DESC)`。版本号用 6 是因为 2–5 已被计划中 `002_context`/`003_workflow_verification`/`004_forge`/`005_remote` 预留。
   - 验证：`packages/storage/test/db-migrate.test.ts` 断言 `runMigrations` 全量应用 `[5, 6]`、`totalApplied=3`、两索引存在且两条热查询 `EXPLAIN QUERY PLAN` 含 `SEARCH` 不含 `SCAN `；`audit-architecture.mjs` 额外对 `006` 做重复执行幂等并检查 4 条 RunService 热查询（含 `outbox`/`jobs` 计数）。
4. **预编译语句缓存与终态富化缓存**：`RunService` 所有 SQL 统一经 `@workstation/storage/projections` 的 `prepared()` WeakMap 缓存；终态 run 的 `recentRuns` 摘要缓存并在 `run.resume` 时失效；`runningJobCount` 过滤修正为 `status='running'`。

> **客户端消费实时流的正确姿势**：同时开两条订阅——`events.subscribe`（带 `afterSeq` 断点游标，负责持久终态、审批、checkpoint 与断线补拉）+ `live.subscribe`（按 `bindingId`/`taskId`/`runId`/`threadId` 过滤，只负责即时渲染 `message_delta`/`tool_progress`）。收到 `kind: 'gap'` 帧说明本地消费太慢丢了中间增量，应通过 `events.subscribe` 重拉游标或 `task.get` 快照对齐，不要把 `live.subscribe` 当可靠账本。

## 3. M0 `exitDemo` 5 条逐项对照（`plan/meta.json`）

| # | M0 `exitDemo` 原文 | 当前证据与运行方式 | 状态 |
| --- | --- | --- | --- |
| 1 | `workstation doctor` 通过 | 自动覆盖：`apps/workstation/test/cli-basic.test.ts`（`doctor --json` 离线/在线）、`run-all.mjs` S1/S2（daemon 在线时 `workstation doctor --json` exit 0，`ok=true`、`omp.version='19.8.15'`、`daemon.reachable=true`）。doctor 只做被动检查（`omp --version`、内存 FTS5 探测、`git --version`、路径存在性、UDS `system.health`），**绝不 `session/new` 探测付费 provider** | ✅ 已通过 |
| 2 | 在临时 git 仓库 `workstation task run` 驱动 omp 写一个函数和单测并跑过 | 高频零成本 CI 路径已自动通过：`run-all.mjs` S1 用 fake omp 通过真实 `OmpRpcDriver` stdio RPC 在独立 worktree 写 `src/mul.js` 函数 + `test/mul.test.js` 单测并跑过 `node --test`（同时修复初始失败单测）。**真实付费模型**路径提供带 `--max-cost` 的手动命令（见 §4 命令 2），需用户显式设 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 才执行 | ✅ fake 驱动闭环已通过；真实模型手动命令已就绪（默认不跑） |
| 3 | 中途 SIGKILL workstationd 后重启，账本/outbox/binding 正确恢复且无第二写者 | 自动覆盖：`run-all.mjs` S2（outbox `leased` + `delivered` 崩溃窗口法医快照、重启不重复副作用、`integrity_check='ok'`、第三 daemon 被拒）+ S3（binding 崩溃恢复与 `activeBindings` 归零）+ `apps/workstationd/test/daemon-smoke.test.ts`（真实子进程 SIGKILL 后第二 daemon 接管、孤儿 lease 回收、第三 daemon 退出非零、SIGTERM exit 0） | ✅ 已通过 |
| 4 | omp RPC 录制 fixture 覆盖 host tools/URI/ask/settled | `M0-OMP-01` 已录制真实 `omp 19.8.15` 帧到 `packages/testkit/fixtures/omp-19.8.15/`：`03-background-wake.jsonl`（settled/唤醒）、`04-host-tools.jsonl`（host tools）、`05-host-uri.jsonl`（host URI）、`06-ask-dialog.jsonl`（ask）、`07-approval-select.jsonl`（审批 select）等。回放测试命令：`pnpm exec vitest run packages/runtime-omp/test` | ✅ 已通过 |
| 5 | 本任务自建 Workstation-Spike 模拟器完成 describe-ui + 无害点击且只清理自己创建的 UDID | `M0-MOB-01` 已实现 `scripts/spikes/probe-mobile-sim.mjs`：模拟器安全前缀为 `Workstation-Spike`，只删除自己创建且名字匹配前缀的 UDID。**离线安全守卫已 100% 通过**：`node scripts/spikes/probe-mobile-sim.mjs --self-test`（21 断言全过，包含无 `WORKSTATION_RUN_SIM_TESTS=1` 时 `--execute` 硬拒绝 exit 2 零副作用）。**真机桌面模拟器点击属于桌面 GUI 副作用操作，默认不在 CI/后台自动执行**，由用户在桌面会话显式执行下方命令验收 | ⏳ 离线守卫已过；真机点击待用户在桌面显式执行（命令见下） |

模拟器真机点击手动验收（只在模拟器里创建带 `Workstation-Spike` 前缀的独立模拟器，describe-ui 并做无害点击，结束后只删除自己创建的 UDID）：

```bash
# 桌面会话中显式执行（不带 WORKSTATION_RUN_SIM_TESTS=1 时脚本硬拒绝退出码 2、零副作用）
WORKSTATION_RUN_SIM_TESTS=1 node scripts/spikes/probe-mobile-sim.mjs --execute

# 可选：额外验证 LaunchAgent 上下文（gui/<uid>）中的探针
WORKSTATION_RUN_SIM_TESTS=1 node scripts/spikes/probe-mobile-sim.mjs --execute --test-launchd
```

预期：脚本只操作名字以 `Workstation-Spike` 开头的自建模拟器 UDID，完成 boot/describe-ui/无害点击/清理自建 UDID，全程不改用户现有模拟器状态；结束后 `xcrun simctl list devices` 不残留新的 `Workstation-Spike-*` 设备。

## 4. 真实模型手动验收（3 条命令，硬 `--max-cost` 保护，只改临时 repo）

统一入口脚本：`test-e2e/m0/live-smoke.mjs`（纯 `.mjs` 无需编译）。

安全设计：

1. **双重确认开关**：未设置 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 时立即以退出码 `2` 拒绝执行（已离线验证），绝不意外发起付费请求。
2. **硬预算 `--max-cost`**：每条命令默认或显式指定 `--max-cost`（美元），脚本把它同时通过 **daemon `--max-cost` 启动参数** 与 **`WORKSTATION_OMP_MAX_COST_USD` 环境变量** 传给 `workstationd` → `LocalSessionHost` → `OmpRpcDriver.maxCostUsd` → **每次拉起 `omp` 子进程都带 `--max-cost <usd>` 硬预算参数**；第 3 条还在任务级 `spec.budget.maxCostUsd` 设置预算。
3. **只改临时 repo**：每次运行用 `mkdtemp` 在 `os.tmpdir()` 下新建 `workstation-live-m0-<random>/target-repo`（复制自 fixture），代码只写入该仓库对应的独立 git worktree；主 checkout 断言 `HEAD`/分支/文件完全不变。`WORKSTATION_HOME` 也是临时目录；为了找到你本机已登录的模型 provider 配置，真实模型子进程读取真实 `HOME`（`~/.omp` 配置只读复用，不修改配置）。
4. **默认使用真实 `omp`**：脚本主动删除 `WORKSTATION_OMP_BINARY` 环境变量，避免误用测试 fake；如需指定特定真实二进制可用 `WORKSTATION_LIVE_OMP_BINARY=/path/to/omp`。如想保留现场调试可另加 `WORKSTATION_LIVE_KEEP_TMP=1`，否则验收结束自动清理临时根目录。

### 手动命令 1：真实 `omp` 环境下的 `workstation doctor`（0 模型调用）

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m0/live-smoke.mjs doctor --max-cost 0.2
```

预期输出（关键行）：

```text
[live-smoke] subcommand=doctor --max-cost=0.2 USD (hard cap per omp session via --max-cost)
{"ok":true,...,"omp":{"ok":true,"version":"...","paidModelProbed":false,...},"daemon":{"reachable":true,...}}
[live-smoke] PASS doctor (real omp version=..., zero model prompts sent, --max-cost=0.2 configured)
[live-smoke] cleaned temp root ...
```

退出码 `0`。`omp.version` 是你本机真实 `omp --version` 的版本，不向任何模型发送 prompt。

### 手动命令 2：真实模型在临时仓库 worktree 中修复并新写函数与单测（带 `--max-cost`）

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m0/live-smoke.mjs fix-and-test --max-cost 0.5
```

任务目标：修复 `src/calc.js` 的 `add`、新增 `src/mul.js` 与 `test/mul.test.js` 并跑通 `node --test`。

预期输出（关键行）：

```text
[live-smoke] subcommand=fix-and-test --max-cost=0.5 USD (hard cap per omp session via --max-cost)
[live-smoke] PASS fix-and-test: status=done checkpointTreeHash=<40位十六进制>
[live-smoke]   isolated worktree: /var/.../T/workstation-live-m0-.../home/state/worktrees-root/worktrees/wt_...
[live-smoke]   sessionFile: ...jsonl
[live-smoke]   diffStat:
    ... src/calc.js | ... src/mul.js | ... test/mul.test.js ...
[live-smoke]   main checkout unchanged at <初始baseSha>
[live-smoke] cleaned temp root ...
```

退出码 `0` 且通过全部内部硬断言（worktree 内 `node --test` exit 0、`checkpointTreeHash` 等于独立 git tree OID、主 checkout 未变）才算 PASS。若模型中途触发需人工确认的审批 gate，可用 `workstation task get <taskId> --json` 查看 `openGates`，再用 UDS `gate.resolve` 处理。

### 手动命令 3：真实模型运行中 SIGKILL workstationd 后恢复与单写者验证

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m0/live-smoke.mjs kill-and-recover --max-cost 0.8
```

流程：在临时 repo 发起真实模型 prompt，2.5s 后对 `workstationd` 发 `SIGKILL` → 同 `WORKSTATION_HOME` 重启新 `workstationd`（仍带 `--max-cost`）→ 校验 `integrity_check`、取消崩溃前未终态 run（验证控制面恢复且不再额外消耗模型预算）→ `workstation doctor --json` → 尝试启动第二个并发 daemon 验证被拒。

预期输出（关键行）：

```text
[live-smoke] subcommand=kill-and-recover --max-cost=0.8 USD (hard cap per omp session via --max-cost)
[live-smoke] daemon 1 (pid ...) SIGKILLed; restarting daemon 2 with --max-cost=0.8...
[live-smoke] PASS kill-and-recover: integrity_check=ok, prior run cancel verified, second writer refused (code=1), --max-cost=0.8 enforced on all daemons
[live-smoke] cleaned temp root ...
```

退出码 `0`。

## 5. 相关分层与单测直接运行命令

```bash
# 守护进程组合根、闭环、硬化与自主监督（共 26 项：13 + 4 + 9）
pnpm exec vitest run apps/workstationd/test/daemon-smoke.test.ts apps/workstationd/test/run-service-hardening.test.ts apps/workstationd/test/autonomy-supervision.test.ts

# Kernel 自主命令/计划 CAS/停滞检测与 Policy 防作弊/分诊纯域测试
pnpm exec vitest run packages/kernel/test/autonomy-kernel.test.ts packages/policy/test/triage-protected.test.ts
pnpm --filter @workstation/workstationd exec tsc -p tsconfig.json --noEmit

# workstation CLI（8 项）
pnpm exec vitest run apps/workstation/test/cli-basic.test.ts
pnpm --filter @workstation/workstation exec tsc -p tsconfig.json --noEmit

# 协议层（含“订阅 ack 同批次回放事件零丢失”回归测试）与 omp driver 录制回放
pnpm exec vitest run packages/protocol/test packages/runtime-omp/test

# 真实 omp 二进制版本 doctor（源码直跑验收）
node --import tsx apps/workstation/src/bin.ts doctor --json
```

## 6. Super-agent 自主闭环设计与后续里程碑接口索引

- 详细设计文档：[`../architecture/super-agent-autonomy-design.md`](../architecture/super-agent-autonomy-design.md)（`docs/plan/contracts/interface-freeze.md` §15 已冻结相关命令、事件、Policy 字段与 Host tools 契约）。
- **本次已实现并验证**：Kernel 5 个新命令（hypothesis/decision/plan CAS）与写路径自动串行、`detectStagnation` 四信号检测；Policy `protectedPaths` R0 与 `triageFailure`/`detectTestTampering` 及组合根注入 TS `CommandAnalyzer`；`workstation_outcome_report`/`workstation_hypothesis_record` 原生 Host tools；`AutonomySupervisor` 独立验收（`JobRunner` + `jobs` 记账 + `evaluateAcceptanceGate` `treeHash` 绑定证据）+ 失败分诊 + 有界自修复 + 最佳检查点回滚 + 防作弊双道前置防线；插话 `auto/steer/interrupt` 仲裁；gate `actionDigest` 防 TOCTOU。
- **按冻结 Port 留给 M1–M5 接入（未在本次冒充实现）**：真实 Claude/Codex ACP 跨家族只读会诊（`AdvisoryConsultPort`，M1）、Reviewer 对抗 diff 评审与 GitLab Draft MR/CI 自修复（M1/M4）、模拟器池 `simctl clone` 与目录池固定顺序联锁（M1/M3）、Rust `workstation-native-worker` sidecar 替换 TS `digestText`/AST/treeHash 实现（M3）、Luau bridge 与 TSX TSP 面板（M2）、Runbook 两段自学习。设计文档 §11–§12 已给出各 Port 精确接口、红线和候选补充任务卡。
