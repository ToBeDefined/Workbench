# M1 跨 Harness 交接、崩溃对账与只读观察验收报告

## 1. 自动化离线验收（默认 CI / 本地零成本）

运行命令：

```bash
node test-e2e/m1/run-all.mjs --out /tmp/m1-report.json
# 或仅向 stdout 输出单行机器可读 JSON（进度日志写 stderr）：
node test-e2e/m1/run-all.mjs
```

成本与安全保证：

- 全部 fake agent 为本地脚本化进程（`test-e2e/m1/fake-omp-m1.mjs` 走真实 omp RPC v2 帧协议；`fake-acp-claude.mjs` / `fake-acp-codex.mjs` 走真实 ACP v1 JSON-RPC），由真实 `OmpRpcDriver` 与 `AcpV1Driver` 拉起与通信。
- 测试 env 从零构造，不携带任何 API Key / Token；`costUsd = 0`、`externalPaidApiCalls = 0`。
- 绝不写用户真实 `~/.workstation`：每次运行使用独立 `mkdtemp` 临时目录（`WORKSTATION_HOME`、`HOME`、`PI_*` 隔离），结束时断言真实 `~/.workstation` 元数据快照完全未变，并清理自建临时目录与自建 fake 子进程 PID。
- 从不修改 Tern 配置、不打开桌面窗口、不启动付费模型会话。

### 覆盖场景与判定标准

1. `reconcileAlgorithmChecks`（`delivery-reconcile` 算法直测）
   - 无 `readMessages` 且无 `controlledLoadProbe`（典型 ACP）时，`sent_awaiting_ack` 投递标记 `uncertain` 并返回 `action: 'recreate_native_session'`，`resentCount = 0`、底层 `send` 调用 0 次（绝不盲目重发到旧 native session）。
   - `readMessages` 检索到 `workstation-delivery:<deliveryId>` marker 时，`action: 'already_delivered'`，`confirmedCount = 1`，`resentCount = 0`，`send` 0 次。

2. `multiHopHandoff`（多跳跨 harness 上下文交接）
   - 链路：`omp-rpc`（留下失败测试 `[[OMP_LEAVE_FAILING]]`）→ `acp-claude-like`（Claude-like 方言 `Bash`/`Edit`/`Read`，修复一半并触发 `compaction`）→ `acp-codex-like`（Codex-like 方言 `exec_command`/`apply_patch`/`read_file`，评审）→ `omp-rpc`（收尾修复，`node --test` 全绿）。
   - 断言：3 次切换各产生且仅产生 1 次 Capsule 注入（`prompt_deliveries.logical_turn_key` 与 native session 提示日志双重计数一致）；每棒 Capsule 都包含原始目标、验收标准、ADR 决策与已排除假设及上一棒增量文本；`estimatedTokens` 与字节大小均在预算内。
   - 断言：canonical `events` 中同时出现 Claude-like（`Bash`/`Edit`）与 Codex-like（`exec_command`/`apply_patch`）工具事件、compaction 事件、`budget_spent` 等，事件 `seq` 严格递增，`thread` 在任一时刻仅 1 个 `active_writer_key`。
   - 断言：ACP `session/new` 收到 `mcp-inject` 注入的 `workstation_ctx` MCP server；`context.preview` / `workstation context capsule-preview` 不创建 `session_binding`、不写 `prompt_deliveries`（另由 `m1-routes.test.ts` 与 CLI 联调脚本实测）。

3. `crashReconcile`（真实 SIGKILL Core 崩溃注入 × 20 重启循环）
   - 20 个循环在同一 `WORKSTATION_HOME` / SQLite 数据库上反复重启真实 `workstationd` Core 子进程：
     - 第 0–6 次（7 次）：omp 切换 Capsule prompt 已写入 fake omp native 历史、但 RPC ack 被扣住 → `SIGKILL` Core。重启后通过 `get_messages_page` 找到 marker，`reconcilePendingDeliveries` 确认已投递，绝不重发。
     - 第 7–13 次（7 次）：ACP 切换 `session/prompt` 已写入 ACP native 会话文件、但 JSON-RPC 响应被扣住 → `SIGKILL` Core。重启后无盲目重发（`recreate_native_session` / `uncertain`），原 native session 中 marker 仍恰好 1 次。
     - 第 14–19 次（6 次）：ACP `session/fork` 已在磁盘创建 fork 会话、但 fork RPC 响应被扣住 → `SIGKILL` Core。重启后父会话不被多发 prompt，子线程可重连并正常 prompt，无 lease 死锁。
   - 总断言：全部崩溃注入的 marker 在**所有 native 历史文件中总出现次数恰好为 1**，且在原 native session 内恰好为 1；`PRAGMA integrity_check = ok`；任意 Thread 的 `active_writer_key` 非空行数 ≤ 1（无写者租约死锁）；`prompt_deliveries.delivery_id` 无重复。

4. `observedExternalSession`（外部交互 omp 只读观察）
   - 模拟用户在 Tern 手开活跃 omp：JSONL 持续外部追加，`fake-omp session lease --json -- <id>` 真实 CLI 子进程返回 `held: [sessionId]`。
   - 断言：通过 `thread.attachObserved` UDS RPC 与 `ObservedSessionObserver` 增量 tail 后，源 JSONL 的 sha256 / 大小不被观察者改变（仅外部写者改变）；`leaseOwner === 'external_interactive'`（来自真实 CLI 探测）；`active_writer_key IS NULL`；事件 `originKind: 'observed'` 且密钥样式文本已脱敏；重复 tail 去重为 0；对 observed 线程发 `prompt` 被拒绝且不会拉起竞争写者。

5. `liveGuardChecks`（付费/外部副作用离线守卫）
   - 未设置 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 运行手动真实模型脚本退出码为 `2`。
   - 设置 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 但 `--max-cost 10`（超过 $5 硬上限）或 `--max-cost 0` 时同样在启动任何进程前退出码 `2`。

## 2. 手动真实模型验收（默认未由后台代跑）

> **如实声明**：以下付费真实模型验收需要用户显式授权，未由后台自动化代跑（本验收报告与 `run-all.mjs` 不谎报已执行）。

开启方式（总预算硬上限 **$5**，单次运行默认 $1，可通过 `--max-cost` 调整但不得超过 5）：

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m1/live-acceptance.mjs --max-cost 1 --target-driver omp-rpc
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m1/live-acceptance.mjs --max-cost 1 --target-driver acp-v1
```

预算与隔离机制：

- 单次 omp 会话通过 `--max-cost <usd>` 硬预算参数约束（`WORKSTATION_OMP_MAX_COST_USD` 同时注入 daemon 配置 `ompMaxCostUsd`，所有 M1 `SessionService` 默认 `OmpRpcDriver` 会话均继承该 `maxCostUsd`）。
- `--max-cost` 参数在进程启动前强校验 `0 < maxCostUsd <= 5`，超限直接 `exit(2)`。
- 仅使用全新临时 git 仓（`sum.js` 故意写错为 `a - b`）与临时 `WORKSTATION_HOME`；不修改用户现有工程目录。

### 手动验收记录模板（供授权人执行后填写）

| 项目 | 记录 |
| --- | --- |
| 执行人 / 日期 | （待填写） |
| 目标 driver / omp 版本 | （待填写） |
| 传入 `--max-cost` / 实际 `cost` | （待填写，必须 ≤ $5） |
| `sum.js` 修复且 `node --test` 退出码 | （待填写） |
| `omp → ACP → omp` 切换是否每棒仅 1 份 Capsule | （待填写） |
| 是否出现未预期权限弹窗或写越界 | （待填写） |
