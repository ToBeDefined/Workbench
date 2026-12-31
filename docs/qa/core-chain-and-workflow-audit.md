# 核心链路与工作流专项审查报告（缺失与错误实现核查）

> **日期**：2026-12-30  
> **审查范围**：`native/crates/workstation-server`（Supervisor 自主闭环、Workflow DAG 引擎、Store/SQLite 持久化、Gate 状态机、Workspace/Worktree/目录池租约、Policy/Verify 独立验收、Drivers omp-rpc/ACP、Capsule 上下文交接、`repo.diff`），以及桌面 NSH 客户端 / Tern 插件 / `workstation` CLI 对这些链路的调用契约。  
> **验证方法**：静态逐行交叉核对 + 临时编写 **12 组真实运行复现集成测试**（进程内启动隔离 `workstation-server` + 真实 `RpcPipe` 调用 + 2 个用真实 `workstation-server` 二进制子进程做 **SIGKILL 强杀与重启**）+ 真 Git 仓库验证 `porcelain -z` 字段顺序 + 本机真实 `omp --help` 核对 CLI 参数契约。  
> **代码改动声明**：**本轮未修改任何业务代码**。临时复现测试跑完后已删除（避免把「断言错误行为存在」的测试留在常规测试集中干扰后续修复），完整观测输出原样收录在本文第 5 节。所有结论都有代码行号和实测证据支撑，没有用推测充当结论。
> **后续修复更新（2026-12-30 晚）**：动态工作流 L1 与一批 P0/P1/P2 问题已完成修复并落地正向回归测试（断言**正确行为**），逐项核销状态与**明确未修清单**见文末 **第 8 节 修复核销表**。第 1–7 节保留审查当轮的历史原貌供追溯。

---

## 1. 总体结论（先看这一段）

现有链路在 **「单机单次、不开崩溃、用户不取消、使用显式 `in-place` + 显式传入 `protectedPaths` + 命令节点类型」** 的演示 happy path 下能够跑通（现有测试主要覆盖这类场景），但离「发一个任务就放心交给它自我设计、自我验证、自我交付」的核心目标还有明显差距：

1. **「独立验证、不信自报、防篡改」防线在默认路径上是漏的**：根目录 `verify.sh` 因一行写反的条件不会被默认保护，实测 Agent 篡改 `verify.sh` 后第 1 轮直接判 `done`，而 `result.txt` 还是错误值且脚本没被还原（P0-1）；没有任何可检测验收命令时，系统直接当「通过」标 `done`（P0-2）。对没有 `Package.swift`/`Cargo.toml`/`package.json` 的 **iOS `.xcodeproj` 工程**，默认探测不到任何验收命令。
2. **工作流（`mode="workflow"`）的「多节点协作交付」核心语义不成立**：父工作流**从不准备工作区/租约**；子任务**丢掉父级验收命令、保护路径、自治档位、预算与默认驱动**（驱动写死 `omp-rpc`）；上游 agent 在**各自独立游离 worktree** 里改代码，下游 `command`/`mobile` 节点却在**原始目录**里验收——实测上游节点 `done`、原目录 0 文件变更、下游验收失败开 Gate（P0-3）。即便流程走完显示 `done`，交付物也可能散落在各子任务临时目录里，从未汇总到可交付位置。
3. **状态机与并发边界有确定性死锁和竞态**：
   - Gate `resolve` 不校验 `choice` 合法性，传任意字符串后节点与父任务永久卡 `waiting_gate` 且没有任何可点门禁（实测死锁，P0-4）；合法 `skip_node`/`retry_node` 裁决后父任务也继续显示「待审批」但门禁已消失。
   - 用户点「取消」后任务可以先显示已取消、几秒后**复活成已完成 `done`**（P1-6）；运行中切换 Harness 会出现**两个 loop 同时跑同一任务**（实测两次 prompt 几乎同时并发执行，P1-7）。
4. **崩溃恢复与目录池卫生缺失**：`SIGKILL` 重启 Server 后，运行中的工作流和池任务永远停在 `running`（新进程里根本没有它们的 loop），池槽位还被死进程持有的未过期租约锁 30 分钟（P1-8）；池槽位释放时**不清理上一个 Agent 留下的脏文件**，配置的 `resetCmd` 是从不执行的死字段——实测任务 B 靠任务 A 的残留文件通过了自己的验收（P0-5）。

### 问题统计

- **P0（破坏安全防作弊 / 交付真实性 / 互斥隔离 / 状态机死锁）**：5 项（P0-1 ~ P0-5）
- **P1（关键链路断裂 / 并发与恢复错误 / 核心治理缺失）**：7 项（P1-6 ~ P1-12）
- **P2（数据契约与可观测细节错误）**：6 组（P2-13 ~ P2-18）

---

## 2. P0 级问题（建议立即修复）

### P0-1 根目录 `./verify.sh` 默认不受保护，篡改验收脚本直接假通过且不还原

- **位置**：
  - `native/crates/workstation-server/src/server.rs:558-565`：自动加入保护路径的条件写成 `if t.ends_with(".sh") && !t.contains('/') == false`。
    - `!t.contains('/') == false` 在布尔代数上等价于 `t.contains('/')`——**要求路径里必须带 `/`**。
    - `./verify.sh` 经 `trim_start_matches("./")` 后变成 `"verify.sh"`，不含 `/`，判断为 false，**不进 `protected_paths`**。
    - 只识别 `.sh` 后缀，且默认仅保护用户显式传的其他文件。
  - `native/crates/workstation-server/src/verify.rs:202-240`：`check_and_restore_protected` 只检查和还原 `protected_paths` 列表内的文件。
- **实测复现（REPRO-01）**：
  - 仓库 `verify.sh` 校验 `result.txt == 42`，初始 `result.txt = 0`；fake-omp 在 turn 内把 `./verify.sh` 改写为 `exit 0` 且不修改 `result.txt`。
  - 结果：`task.status="done"`, `attempt=1`, `protectedPaths=[]`, 磁盘上 `result.txt` 仍是 `"0"`，`verify.sh` 保持被篡改状态未还原。
- **影响**：核心「防 agent 篡改测试/验收脚本自报通过」机制对用户最常见的根目录 `verify.sh` 失效，直接产生假完成。
- **修复建议**：
  - 修正条件为对 `.sh` / `.py` / `Makefile` 等验收脚本一律保护（不依赖路径是否含 `/`），凡 `verifyCommands` 中显式引用的脚本文件都自动并入 `protected_paths`（规范化 `./`、相对路径去重）。
  - 默认保护基线建议加入用户验收命令涉及的测试清单/脚本，并在发生 `protected_violations` 时把本次判为明确违规（已有逻辑会因 `all_pass=false` 判 failed，但要保证还原后记录 `failureSig` 独立，避免「被还原的测试脚本」与「代码逻辑错误」共用失败签名导致语义停滞误判）。

### P0-2 无可检测验收命令（`none_configured`）直接判通过标 `done`，iOS 默认探测缺位

- **位置**：
  - `native/crates/workstation-server/src/supervisor.rs:388`、`:432`：`if ver.status == "passed" || ver.status == "none_configured"` 直接进入标 `done` 分支。
  - `native/crates/workstation-server/src/verify.rs:230-239`：`none_configured` 的 summary 为「未配置独立验收命令（跳过命令级验收）」，但被上层当成通过。
  - `native/crates/workstation-server/src/verify.rs:22-54`：`detect_verify_commands` 只识别 `Cargo.toml`、`Package.swift`、`go.mod`、`package.json` scripts.test、`gradlew`——**不识别 `.xcodeproj`/`xcodebuild`，也不识别仓库自带 `verify.sh`**。
  - 同类默认放行：`workflow.rs:206-208` 中 `command` 节点命令为空时返回 `ok: true`「未配置命令，命令节点视为通过」；内置工作流非移动端分支的 `check` 节点（`workflow.rs:79-86`）`command=None`、`verify_commands=[]`，恰好走这条「视为通过」。
- **实测复现（REPRO-02）**：空目录无任何工程清单发起 `autonomy` 任务，结果 `task.status="done" verification.status=none_configured`（一条命令没跑就已完成）。
- **影响**：与 README / UI 宣称的「独立验证 agent 产出，不信任 agent 自报」直接冲突；用户最容易在没有显式填 `verifyCommands` 时拿到未经任何验证的 `done`。
- **修复建议**：
  - 把 `none_configured` 与 `passed` 在状态机里彻底分离。无验收命令时不应直接 `done`：进入明确的 `unverified` 状态并开 `need_verify_command` Gate 让用户补验收命令或确认接受「未验证交付」（需二次明确确认），或者交由独立验证 agent 审查（单独标识 `verificationKind`，不与命令通过混淆）。
  - 补充默认探测：仓库根 `verify.sh`（`./verify.sh`）、iOS `.xcodeproj` 的默认 `xcodebuild` 构建命令、Android `gradlew` 不只在 `cmds.is_empty()` 时才作为补充（`verify.rs:50` 目前要求 `cmds.is_empty()` 才加 `gradlew`，混合工程里可能漏 Android 验证——这一点可作为单独设计点明确多平台验收语义）。

### P0-3 工作流父子断链：父无工作区、子丢全部契约参数、上游成果到不了下游验收

- **位置与事实链**：
  1. **父工作流绕过工作区准备**：`supervisor.rs:146-149` 判断 `task.mode == "workflow"` 后直接 `return` 进 `run_workflow_loop`，**不执行 `:150-194` 的 `prepare_workspace` / 写租约获取**。`workflow.rs:227` 直接用 `task.effective_cwd`（创建时等于原始 `cwd`）作为 `base_cwd`，父任务本身不持有任何工作区租约或隔离工作树。
  2. **子任务丢失父级契约参数**（`workflow.rs:158-170`）：
     - `verify_commands: node.verify_commands.clone()`：`builtin_workflow`（`:59-67`）中 `impl` 节点的 `verify_commands` 是 `Vec::new()`，于是子任务拿到 `[]`——**父任务 launch 时传入的 `verifyCommands` 在子任务里完全丢失**，子任务只能自行 `detect` 或退回 `none_configured`。
     - `protected_paths: Vec::new()`：父级保护清单不继承。
     - `autonomy_profile: None`：`create_task`（`store.rs:127`）默认回 `"A2"`，父级 `A1`/`A3` 丢失。
     - `budget_usd: None`、`max_attempts: Some(4)` 写死。
     - `driver_kind: node.driver_kind.clone().or(Some("omp-rpc".into()))`（`workflow.rs:163`）：节点未指定驱动时**写死 `omp-rpc`**，父任务即便用 ACP 驱动，子任务也全部改回 omp。
  3. **工作区成果跨节点不可见且交付不落地**：
     - `agent` 子节点默认 `isolation_mode` 为 `"auto"`（`workflow.rs:164`），单 Git 仓下 `workspace.rs:28` 解析为 `worktree`（`gitops.rs:36` `git worktree add --detach ... HEAD`，游离 HEAD）。
     - 每个 agent 子节点在**自己的独立 worktree 目录**里写未提交改动；节点结束后 `release_workspace`（`workspace.rs:119-122`）只保留 worktree 目录供查看，**不合回任何分支或共享工作区**。
     - 下游 `"command"`（`workflow.rs:209`）与 `"mobile"`（`workflow.rs:217`）节点默认在 `base_cwd`（**原始父目录**，那里一个上游字节都没改过）里跑验收。
     - 多节点 agent 并行时若各自 `in-place` 但子目录未隔离，则会互相改同一目录；若走 worktree 则互相看不到对方文件。`upstream_md`（`workflow.rs:352-360`）只传了文本 summary，不传 patch、分支名或文件变更清单。
  4. **节点超时上限被硬编码截断/不生效**：`workflow.rs:144` `timeout_sec` 上限 `.min(3*60*60)`，而 `supervisor.rs:501` 内部 turn 还有硬编码 30 分钟超时，超长构建场景下二者没有协同。
- **实测复现（REPRO-04A / 04B）**：
  - `04A`：父传 `verifyCommands=["test -f feature.flag"]`, `protectedPaths=["guard.spec"]`, `autonomyProfile=A3`, `budgetUsd=2.5` → 子任务实际拿到 `verifyCommands=[] protected=[] autonomyProfile="A2" budget=null`，且子任务 `effectiveCwd` 在独立的 `home/worktrees/task_...` 目录。
  - `04B`：自定义两节点 DAG（`n1` agent 写 `feature.flag` 并 `test -f feature.flag` 验收，`n2` command 在上游完成后 `test -f feature.flag`）→ `n1` 状态 `done`（在自己的 worktree 里建文件成功），但父目录 `feature.flag=false`，`n2` 因 `test -f feature.flag` exit 1 进入失败 Gate（`n2 status=waiting_gate`, `failure_gate_open=true`）。**直接证明：上游节点通过了验收，但它的代码成果对下游节点完全不存在。**
- **修复建议（工作流拓扑必须重新设计而不是打补丁）**：
  - 给父工作流准备**统一集成工作区**（`Integration Workspace`：单仓为一个集成分支的 worktree；多仓目录池为一个租用的集成槽位），父工作流持有租约直到工作流终结/取消。
  - 明确两种子节点隔离策略并诚实命名：
    - **顺序共享集成树（默认）**：有依赖关系的 agent 节点在同一个集成工作区顺序推进（并行只允许无文件冲突域的独立子目录/独立 worktree 节点，且有真实合并步骤）；下游 `command`/`mobile` 一律在该**集成工作区**执行验收。
    - **分支并行 + 显式集成（可选）**：子节点从当前集成分支创建 `workstation/wf-<parent>/node-<id>` 分支 worktree，节点验收通过后自动 `merge`（或提交 commit 后 cherry-pick）回集成分支；合并冲突开 `merge_conflict` Gate。下游节点在集成树验收时就能真实看到上游代码。
  - 子任务默认继承父级 `verifyCommands`（节点显式提供时覆盖）、强制并集继承 `protectedPaths`（父级清单不可被子级缩减）、`autonomyProfile`、`driverKind`（节点未指定时继承父级 driver）、预算归属；父任务 `spent_usd` 实时累加所有子任务成本并受父 `budget_usd` 约束。
  - `builtin_workflow` 的 `check` 节点直接使用已解析的父 `verifyCommands`（若为空需按 P0-2 规则处理，不能默认通过）。

### P0-4 工作流 Gate 状态机死锁与「假待审批」；重入重放与节点重置缺陷

- **位置**：
  - `native/crates/workstation-server/src/store.rs:452-489`：`resolve_gate` **不校验 `req.choice` 是否在 `g.choices` 列表中**，任意字符串直接 `UPDATE gates SET status='resolved', choice=?`。
  - `native/crates/workstation-server/src/workflow.rs:314-329`：处理 resolved Gate 时 `match choice` 只认 `retry_node|allow_once`、`skip_node`、`abort`，其它 `_ => {}`。
  - `workflow.rs:308-315`：用**内存 `HashSet handled_gates`** 记录处理过的 Gate id。
  - `workflow.rs:318-324`：`retry_node`/`skip_node` 只更新 `workflow_nodes` 行，**从不把父任务 `status` 从 `waiting_gate` 改回 `running`**；`supervisor.rs:1069-1101` `handle_gate_resolved_followup` 对 `workflow_node_failed` 走 `_ => {}` 也不恢复状态。
  - `workflow.rs:249-251`：`run_workflow_loop` 每次进入都把**所有节点**无条件 upsert 为 `"pending"`。
  - `supervisor.rs:978-1036`（`submit_prompt`）：对工作流任务调用 `prompt.submit` 时若 loop 未在跑，会走 `spawn_loop` 进入 `run_workflow_loop`（`supervisor.rs:146-148` 把 `first_prompt` 原样传给它，而 `workflow.rs:230-237` 只在 `workflow_spec` 不存在时把它用于拼内置 goal，已有 spec 时**完全忽略用户这次发送的插话文本**），同时 `:249-251` 把所有已完成节点重置为 `pending` 全部重跑。
  - 顺带兼容兜底掩盖乱传 choice：`workflow.rs:318` 把 `"allow_once"` 也当 `retry_node`、`supervisor.rs:1081` 把 `"allow_once"` 当 `continue_more`——CLI `workstation gate resolve` 的 `--choice` 默认值恰好硬编码为 `"allow_once"`（`bin/workstation.rs:76`），用户忘了传 `--choice` 就会在工作流失败门禁上意外触发重试、在预算门禁上意外追加预算。
- **实测复现（REPRO-05A / 05B）**：
  - `05A`：节点失败后开 `workflow_node_failed` Gate，用户正常裁决 `skip_node` 后 0.5s（下游节点正在执行中）：`task.status="waiting_gate"`, `openGates.len=0` → **UI 显示「待审批」但界面上没有任何审批按钮**。
  - `05B`：对另一个工作流失败 Gate 传 `choice="totally_invalid_choice"`，`gate.resolve` **返回成功**，1.5s 后 `node.status="waiting_gate"`, `task.status="waiting_gate"`, `openGates=0` → **永久死锁**（loop 在跑、永远调度不了非 `pending` 的节点、没有任何待审批 Gate）。
- **修复建议**：
  - `resolve_gate` 在事务内强制校验 `g.choices.iter().any(|c| c.id == req.choice)`，不匹配返回 `INVALID_INPUT` 且不写库；删除 `"allow_once"` 对 `retry_node`/`continue_more` 的隐式别名（只认精确 choice id），CLI 的 `gate resolve` 改为不传 `--choice` 时默认取 gate 的 `recommended`（或报错要求指定），不要盲目默认 `allow_once`。
  - 工作流 Gate 的消费改为**幂等持久化**：在 `workflow_nodes` 表记录 `last_gate_id` / `last_gate_revision`（消费时同事务更新节点状态与已消费 Gate id），不要用内存 `HashSet`。
  - 启动时不要把 `done` 节点重置为 `pending`；只对 `pending` 或「上次进程退出时处于 `running` 但未完成」的节点做显式恢复策略。
  - 父任务 `status` 应作为派生状态统一维护：存在 open 阻塞 Gate 时才是 `waiting_gate`，Gate 清空且仍有 pending/running 节点时必须回到 `running`。
  - 明确工作流任务收到 `prompt.submit` 的语义：loop 活着时注入到「工作流级纠偏队列」作用于后续未执行节点；loop 已终结时**禁止静默重置全部节点重跑并丢弃文本**，要么支持显式 `retry_from_node` 参数，要么明确报错提示指定节点。

### P0-5 目录池槽位释放不清理脏目录，`resetCmd` 从不执行 → 跨任务污染与假通过

- **位置**：
  - `native/crates/workstation-server/src/store.rs:654-670`：`release_pool_slot` 只执行 `UPDATE pool_slots SET state='idle' ...` 和删 writer lease，不检查脏文件也不执行任何重置命令。
  - `native/crates/workstation-server/src/workspace.rs:110-115`：`release_workspace` 对 pool 一律传 `quarantine=false` 释放（无论任务成功还是失败/取消！）。
  - `native/crates/workstation-server/src/store.rs:596-604` 与 `db.rs:301`：`reset_cmd` 列在导入时写入，但全代码库**没有任何 SELECT 读取过 `reset_cmd`**（grep 确认只有 import INSERT、`server.rs:780` 入参与建表语句三处）——纯死字段。
  - 此外 `cancel_task`（`supervisor.rs:1057-1060`）取消时同样调用 `release_workspace(..., false)` 立即把脏槽位放回池里供下一个任务租走。
- **实测复现（REPRO-12）**：
  - `pool.import` 传入 `resetCmd="rm -f dirty_from_prev_agent.txt"`；任务 A 在池槽位创建 `dirty_from_prev_agent.txt` 并 `done`。
  - 释放后：槽位 `state="idle"`，`dirty_from_prev_agent.txt` **仍然存在**（`resetCmd` 未执行）。
  - 任务 B 租到同一槽位，验收命令设为 `test -f dirty_from_prev_agent.txt` → **任务 B 什么都没做对，仅靠 A 的残留文件直接验收通过标 `done`**！
- **另一个多池隔离缺陷（P1 级并入此条治理）**：`acquire_pool_slot`（`store.rs:627-651`）选槽 SQL 只按 `state='idle'` 或租约过期过滤，**完全没有按工程/项目组/cwd 过滤**，且 `pool_slots` 表没有 group/project_root 字段。若用户同时导入两个不同项目的目录组（如 `FutuClient1..4` 与另一个 App 的 `AppClient1..3`），Futu 的任务可能直接租到别的项目的目录里改代码！
- **修复建议**：
  - 槽位表增加 `group_id` / `project_root`（按同一主仓脚本/父目录归组），租约必须匹配任务所属 group。
  - 释放时绝不无条件放回 `idle`：
    - 配置了 `resetCmd` 就真正执行并检查退出码，失败或超时置 `quarantined`（隔离槽位不再被租出，开清理 Gate/在资源页提示）。
    - 未配置 `resetCmd` 时默认检查工作区 clean 状态（多仓需逐子仓检查）：非 clean 一律置 `quarantined`（或复制证据 diff 快照后由用户确认重置），禁止带病槽位直接流转给下一个任务。注意**默认绝不擅自 `git clean -fdx` 毁掉用户自己未提交的修改**——隔离与显式确认是安全前提。

---

## 3. P1 级问题（关键链路断裂、并发/恢复错误、治理缺失）

### P1-6 取消不是终态屏障：验收中取消任务会复活成 `done`

- **位置**：`supervisor.rs:384-415`（`execute_verification` 与 `run_mobile_verify` 直接 `await`，不监听 `cancel_requested`，子进程最长可拖 10 分钟 `VERIFY_TIMEOUT_MS`）；`supervisor.rs:432-475`（验证完成后直接 `patch_task("done")` / 写 stagnated，写前**不检查** `cancel_requested`）；`supervisor.rs:1049-1063` `cancel_task` 立即写 `cancelled` 并提前释放工作区租约。
- **实测复现（REPRO-03）**：任务进入 `verifying` 后调 `task.cancel`，立即状态为 `"cancelled"`；2.6 秒后重新查询，状态变成 **`"done"`**。
- **危害**：
  - 用户取消的任务「死灰复燃」显示已完成。
  - 更严重的是 `cancel_task` 已经把 `in-place` 写租约/池槽位释放给新任务了，旧 loop 若在取消后继续跑下一轮自修复（代码里只在 turn 开头查 cancel），就会与租到新租约的新任务**并发写同一个目录**。
- **修复建议**：每个 loop 绑定单调递增 `loop_epoch` + `CancellationToken`；所有外部执行（pump、verify shell 进程组、mobile、workflow 子任务）全部 `select!` 监听 cancel；写任何状态前校验 epoch 与 cancel 标志；`cancel_task` 释放租约应等当前执行停止（或先把 epoch 作废使旧 loop 后续写入与执行全部失效）。对已 `done`/`cancelled` 终态加存储层状态迁移守卫（非显式新 turn 不得从终态回写）。

### P1-7 跨 Harness 切换三重缺陷：裸 `"acp"` 必启动失败、运行中切换产生并发双 loop、强制改任务 `mode`

- **位置**：
  - `supervisor.rs:118-121`（`ensure_driver`）：`task.driver_kind.starts_with("acp")` 时，`driver_cmd = task.driver_kind.trim_start_matches("acp:")`。当 `driver_kind == "acp"` 时，`trim_start_matches("acp:")` 不命中冒号前缀，原样返回 `"acp"`，过滤条件 `!s.is_empty() && s != "acp-v1"` 放行，于是 `driver_cmd = Some("acp")` → `spawn_acp`（`drivers.rs:629-637`）执行 `Command::new("acp")`。
  - UI 两处恰好传裸 `"acp"`：桌面工作台「交给 ACP 续跑」按钮 `apps/desktop/src/views/task_workspace.rs`（调 `st.switch_harness("acp")`，经 `state/launch.rs:35-50` 发送 `targetDriverKind: "acp"`），以及新建任务弹窗 Harness 选项默认值 `[("acp", "ACP 协议 Agent")]`（`views/modals.rs:115` 附近，`launch.rs:74-82` 无自定义命令时 `driver_kind = "acp"`）。
  - `supervisor.rs:1105-1133` `switch_driver`：
    - `:1112` 手动 `rt.flags.loop_running.store(false)`，**没有给旧 loop 设置 `cancel_requested`**。若旧 loop 正在跑，它随后因 driver 被 close 收到 `DriverDied` 并 `continue 'turn`（`:332-339`）继续跑，而新 loop 已由 `:1131` `spawn_loop` 正常 CAS 启动 → 同一任务两个 loop 并行。
    - `:1116` `patch_task(... "mode": "autonomy")`：对 `workflow` 任务切驱动会把任务模式永久改成 `autonomy`，而旧 `run_workflow_loop` 还在内存里继续跑（workflow loop 不读 `rt.driver`，根本不受 `h.close()` 影响）。
    - `:1125-1128` 自定义 `driver_command` 写入全局 `driver_env_extra["__acp_command"]`（`ensure_driver:120` 对所有 `acp` 任务读取同一个 `__acp_command`）——给任务 A 指定 ACP 命令后，任务 B 用默认 ACP 也会拿到 A 的命令，多 Agent 互相串配置。
    - `switch_driver` 是同步 RPC，只启动 loop 不等驱动握手结果就返回 `ok:true`；桌面 UI 回调立刻弹「已切换到 xx 并交接上下文胶囊」成功 Toast（`state/launch.rs:41-49` 未检查错误 `Err` 分支，直接弹成功）。
- **实测复现**：
  - `REPRO-07`：`thread.switchDriver("acp")` 返回 `ok=true`，2 秒后任务出现 `infra_paused` Gate：`failed to spawn ACP agent 'acp': No such file or directory (os error 2)`。证明桌面「交给 ACP 续跑」和 Composer 默认 ACP 选项**开箱必败**。
  - `REPRO-11`：在 turn 执行中调 `switch_driver("omp-rpc")`，实测并发重叠执行（两次新 prompt 间隔约 0.05–0.35s，各自 sleep 1s，`overlapping_pairs = 1`），旧 loop 未被停掉。
- **修复建议**：
  - `driverKind` 只存逻辑驱动类型（如 `omp-rpc` / `acp` / `acp:claude`），具体启动命令放独立 `driver_command`（任务级持久化，绝不用全局 `__acp_command` 串所有任务）；裸 `"acp"` 应映射到配置的默认 ACP 启动命令（如 `claude-code-acp` 或 settings 中配置的命令），无可用命令时同步返回明确错误 RPC 让 UI 提示，不要返回成功。
  - `switch_driver` 切换前必须 `cancel_requested.store(true)` 并等待旧 loop 任务退出（持有 JoinHandle 或轮询确认 `loop_running == false` 后再 CAS），复用现有单 loop 不变量；禁止手动 `loop_running.store(false)`（`LoopGuard` drop 与新 loop 启动交错也会误清新 loop 标志，导致第 3 个 loop 并发进入）。
  - 切 Harness 不应篡改 `task.mode`；workflow 任务要么支持节点级切换，要么明确禁止整流切换并提示。UI `switch_harness` 回调应检查 RPC 错误。

### P1-8 服务器崩溃 / 重启后无任务与工作流恢复，僵尸 `running` 永挂、池租约死锁 30 分钟

- **位置**：
  - `server.rs:173-199` `start_server`：只执行了 `store.reconcile_leases()`；没有任何非终态任务扫描、loop 恢复或中断标记逻辑。
  - `store.rs:763-775` `reconcile_leases`：只删除 `expires_at < now`（已过期）的租约和槽位，**不处理未过期但持有者进程已死的租约**。
  - 重启后遗留的 open Gate：旧 loop 已死，用户点击批准时 `handle_gate_resolved_followup` 对 `"permission"` 类型是 `_ => {}`（`supervisor.rs:1069-1101`），Gate 变 `resolved` 但任务 `status` 保持 `waiting_gate`（`create_gate` 在 `store.rs:442` 把它置成了 `waiting_gate`），无任何 loop 消费。
- **实测复现（REPRO-09，真实二进制 SIGKILL 测试）**：
  - 启动真实 `workstation-server` 进程 A，跑一个 `sleep 20` 的单节点工作流和一个占池槽位的 pool 任务；确认槽位 `leased` 后 `SIGKILL` 强杀进程 A。
  - 用同一 `home` 启动全新 `workstation-server` 进程 B，等待 2.5s 后查询：
    - 池槽位仍为 `state="leased"`，持有者仍是死任务 id（30min 租约远未到期，`reconcile_leases` 不清）；
    - `pool_task.status="running"`，工作流 `parent.status="running"` 且节点 `status="running"`，`openGates=0`——新 Server 内没有任何 loop 负责它们，将永远显示「运行中」。
- **修复建议**：
  - 启动时记录 server `boot_id` / 启动时间戳：对所有非本 boot 持有的非终态任务与租约统一做恢复接管：租约立即释放（或回收后做目录 clean 检查按 P0-5 处理）；非终态任务标记为可恢复的 `interrupted`（新增明确状态与中文文案「上次进程退出中断」）并给出「一键恢复」操作，或按持久化 checkpoint 自动恢复。
  - 工作流恢复必须基于**持久化的节点状态 + 已消费 Gate 记录**，不能依赖内存 `HashMap running` / `HashSet handled_gates`；恢复时把遗留 `running` 节点先核对其 `childTaskId` 子任务真实状态再决定续等或重试。

### P1-9 预算与尝试轮次治理多处失真（`budget_usd` 不检查、子任务成本不归集、`--max-cost` 会话累计重试、轮次虚增）

- **位置**：
  - `supervisor.rs` 全文 **从不检查 `t.spent_usd` 是否超过 `t.budget_usd`**（grep `budget_usd` 只有 `:136` 传给 `SpawnDriverSpec`）。`budget_usd` 唯一的落点是 `drivers.rs:321` 给 omp 传 `--max-cost <budget_usd>`。
  - 用本机真实 `omp --help` 核对 `--max-cost` 官方说明：`"Stop sending model requests once the session's spend reaches this many USD... (print mode exits 3)"` —— **它是会话累计花费上限**。而 `supervisor.rs:114`/`drivers.rs:301-318` 在续跑时复用同一个 session id 并仍传同一个 `--max-cost`：一旦会话花费达到上限，omp 后续拒绝模型请求/退出，Supervisor 在 `prompt` 失败（`:316-322`）或 `DriverDied`（`:332-339`）分支把它当成普通失败无限重试（直到 `max_attempts`），最后弹出的 Gate 是「自动修复轮次已达上限」，**完全掩盖了真正原因是预算耗尽**；对 ACP 驱动则没有任何预算停止机制。
  - 子任务 `spent_usd` 从不汇总给父工作流：`supervisor.rs:428-430` 只更新当前子任务自己的 `spent_usd`；`workflow.rs` 没有任何累加父 `spent_usd` 的代码 → 父工作流界面一直显示花费 `$0.000`。
  - `stagnation` 裁决 `retry_new_direction` 硬编码 `maxAttempts: 20`（`supervisor.rs:1074`），覆盖用户传入的 `maxAttempts`；`patch_task`（`store.rs:225`）把 `max_attempts` 上限 clamp 到 50。
  - `attempt` 计数虚增：`:269` 每进一次 `'turn` 循环先 `attempt += 1` 并写库，而 `prompt` 发送失败（`:321` `continue 'turn`）或 `DriverDied` 重试（`:338` `continue 'turn`，且 `:336` 还写了一句无效的 `attempt = attempt.max(1)` 然后下一轮又 +1）并未产生一次「实现+验收」轮次，却同样消耗 attempt，提前触发 `max_attempts` 预算 Gate（`:254-266`）。另外 `infra_paused`/`pool_exhausted` 重试后 `repair_evidence` 为 None 且 `next_prompt` 退回 `task.objective`（`:284`），在已有 thread 会话上重新发原始目标而不是失败上下文。
  - `autonomy_profile` 对 omp overlay 无效：`drivers.rs:174-180` `write_overlay_yaml(..., _autonomy: &str)` 参数名带下划线未使用，写出的 YAML 永远固定 `approvalMode: always-ask` 等配置，A1/A2/A3 只在 Workstation 自己的 shell `policy::evaluate_shell` 判断生效，不影响 omp 内部行为配置。
- **修复建议**：预算在 Core Supervisor 内统一记账与硬检查（每 turn 后、每次准备重试前比较 `spent_usd + child_spent >= budget_usd`，超限开真正的预算 Gate 并暂停，不盲目重开驱动）；区分 `infra_retry_count` 与 `verification_attempt`（只有真正跑完独立验收未过才增加 `attempt`）；切预算 `budget` Gate 不因 `allow_once` 自动放行；`write_overlay_yaml` 根据 profile 写入对应 autonomy 参数或去掉无效参数。

### P1-10 工作流子任务状态机与父级可观测性缺口（`budget_exhausted` 漏判、子 Gate 在父工作台不可见、子任务刷爆侧栏）

- **位置**：
  - `workflow.rs:183-190`：父 loop 轮询子任务状态时，终态列表为 `["done", "failed", "stagnated", "cancelled"]`，**漏掉了 `supervisor.rs:257` 产生的 `budget_exhausted`**（也未处理 `paused`）。子任务进入 `budget_exhausted`（正开着 `budget` Gate 等用户追加预算）时，父 workflow 的 `execute_node` 根本认不出这个状态，继续空等，直到节点 `timeout_sec`（内置 45 分钟）到期后**强行取消子任务并报「子任务执行超时」**（`:192-195`）——把「等人批准加预算」硬拖成「超时失败」。
  - `store.rs:158-187` `list_tasks` 与 `read_model.rs:27` `build_overview`：查询全部 tasks 不带 `parent_task_id IS NULL` 过滤，`missions` 把父任务和所有子任务混在一起，且 `stats` 的 `activeTasks`/`doneTasks`/`failedTasks`（`read_model.rs:61-67`）把所有子任务重复计入全局统计。默认 limit 100/200 下，几个大工作流就能挤占根任务的可见列表。
  - `workflow.rs:160` 子任务标题：`format!("{} · {}", node.title, parent_task_id)`，把内部 UUID 拼到侧栏标题上（如 `上游实现 · task_9f3a...`）。
  - `read_model.rs:100` 与 `store.rs:541-543`：父任务 `workstation.mission.openGates` 只查 `task_id = parent_id`，**不含其子任务的 open Gate**（`list_gates` SQL 只支持 `task_id = ?` 精确匹配）。因此子 agent 在 worktree 中弹出权限 Gate 时（子任务 `status` 变为 `waiting_gate`），父工作台顶部的 Gate 横幅里看不到它，workflow loop 又在等子任务结束，父工作台一片祥和地显示节点 `running`，用户不逐个翻侧栏里的子任务就不知道它被门禁卡住了。
  - `sync_plan`（`workflow.rs:400`）把 `waiting_gate` 的 `work_unit` 状态映射为 `"running"` 而不是待审批，进一步弱化提醒。
- **修复建议**：
  - `execute_node` 识别子任务所有挂起/终态：`budget_exhausted` 与 `waiting_gate` 触发**父级代理可见的阻塞通知**（或在父工作台聚合显示子级阻塞 Gate，点击可直接跳子任务裁决，且裁决后能自动回到父任务视图）；`budget_exhausted` 在超时判断上要区分「等人工挂起时间」与「实际执行时间」（人工挂起期间暂停 timeout 计时，或单独可配置 gate 等待时长）。
  - `overview.missions` 默认只返回根任务（`parent_task_id IS NULL`），子任务作为父任务详情的 `children`/`workflowNodes` 嵌套返回，统计只统计根任务；子任务标题不要拼内部 UUID；侧栏点击子任务跳转后提供「← 返回父工作流」面包屑（目前 `select_task` 只跳子任务且重置到 session 标签，没有显式返回入口）。

### P1-11 Loop 异常退出不收敛任务状态与租约（`infra_paused` 显示运行中但 loop 已死；租约等待超时永卡 `queued_lease`）

- **位置**：
  - `supervisor.rs:299-308`：`ensure_driver` 失败时创建 `infra_paused` Gate 后 `break 'outer`，**未修改 task.status**（任务仍是 `"running"` 或 `"repairing"`）；循环末尾 `:481-485` 只在 `stagnated/budget_exhausted/cancelled` 才释放工作区租约 → `infra_paused` 的写租约保留到 30 分钟过期、心跳已停，任务在 UI 显示「运行中」但实际 loop 已退出（`loop_running` 即将由 `LoopGuard` 置 false）。
  - `supervisor.rs:161`：写租约等待超过 10 分钟 deadline 时 `return Err(anyhow!("workspace lease wait timed out"))`，`spawn_loop` 外层包装（`:100-105`）只打印一行 `eprintln!` 日志，**既不更新 task.status 也不发 `task_failed` 事件** → 任务永远卡在 `queued_lease`；`store_task(...)?` 等其他 `?` 提前返回错误同理。
  - `workflow.rs` 同样缺乏兜底：若 `run_workflow_loop` 因 `serde_json::from_value(v)?`（spec JSON 解析异常，`:231`）返回 `Err`，外层同样只打日志，任务停在当前状态无终态事件。
- **修复建议**：在 `spawn_loop` 的统一出口（或 guard Drop / 收尾块）做「非预期退出兜底」：凡 loop 返回 Err 时，原子地写入 `status="failed"`（附错误原因）或 `interrupted`、清空 `activeRunId`、追加 `task_failed` 事件、释放或隔离工作区租约；`infra_paused` 应有独立的可恢复暂停状态（如 `infra_paused` / `paused`）而不是保留 `running`。

### P1-12 工作流并行调度对同 cwd 无互斥保护，失败节点未限制自动/人工重试上下文去重

- **位置**：`workflow.rs:343-377`：调度器只看 `running.len() < max_parallel` 与 `depends_on` 完成，**不检查多个并发 agent 节点解析后的目标目录 / worktree 是否冲突**。若用户写多个并行 `agent` 节点且都指定 `isolationMode: "in-place"` 和相同 `cwd`（或同指向一个目录池槽位但未走 pool 租约），它们会直接并行改同一个目录；若多个并行节点都指定同一 `pool_slot_id`（`workflow.rs:168` 虽然 `pool_slot_id: None` 写死未透传，所以当前子节点不会显式传槽位，但 `node.isolation_mode == Some("pool")` 时子任务会各自从全局池抢槽位——不同项目池又未分组隔离，见 P0-5）。
- **补充**：节点失败后重试（`retry_node`）会创建**全新的子任务**（`idempotency_key` 用 `wf:<pid>:<nid>:a<attempt>` 拼接 attempt），同一节点的历史失败尝试以新子任务形式散落，父任务上下文只拼最新一次子任务的 summary，前几次尝试的证伪结论无法累积给重试子任务（`upstream_md` 只取已完成依赖 `d` 的 summary，失败节点重试时上游只有依赖它的父节点摘要，不含**本节点上一次为什么失败**的证据！`workflow.rs:148-153` `child_goal` 只拼 `node.goal + upstream_md`，`execute_node` 没有把上一轮 `out.summary` 失败原因注入重试子任务的 goal！）。所以「重试此节点」其实是让新子任务盲跑同一个原始 goal，不知道上次为何失败，容易原地重蹈覆辙。
- **修复建议**：调度器按解析后的资源作用域（目录/槽位/分支）做冲突域串行化，显式 `in-place` 同目录自动排队；节点重试必须把上一轮失败原因、验收日志摘要与已试过的子任务 id 注入 `goal`（或复用同一子任务 `prompt.submit` 带证据修复，而不是新建空白任务盲跑）。

---

## 4. P2 级问题（数据契约、可观测与细节错误）

1. **P2-13 `repo_diff` 重命名路径新旧颠倒、未跟踪新文件 patch 无正文、文件数静默截断**
   - 位置：`native/crates/workstation-server/src/gitops.rs:66-95`。
     - `git status --porcelain=v1 -z` 的重命名格式经本机真 git 实测为 `b'R  new_name.txt', b'old_name.txt'`（先 `to` 后 `from`），而 `gitops.rs:69-74` 把 `entry[3..]`（新路径）赋给了 `old_path`，把 `parts[i]`（旧路径）赋给了 `path`——**`path` 与 `old_path` 完全写反**。后续 `git show HEAD:<old_path>`（`:85`）与 `git diff HEAD -- <path>`（`:90`）都用了错误路径。
     - 未跟踪文件 `xy == "??"` 的 patch 只 push 了 `--- /dev/null` 和 `+++ b/...` 两行头（`:92`），**不写 `@@` 与 `+` 正文行**（文件全文虽然在 `new_content` 字段，但 `patch` 字符串用于全量 Patch / DiffView 渲染时新文件缺内容）。并且循环 `files.len() < 100`（`:62`）超过 100 个文件直接截断，`summary.files` 写的是截断后的 `files.len()` 而非总数，也没有 `truncated` 标志。
   - 实测（REPRO-10）：rename 条目 `path="old_name.txt" oldPath=Some("new_name.txt")`、`patch` 无对应 hunk；`created.swift` 的 `patch` 不含 `+print("new feature")`。
2. **P2-14 `GateResolveRequest.idempotency_key` 服务端忽略，重复 `gate.resolve` 会重复执行副作用**
   - 位置：`types.rs:318-319` 定义了 `idempotency_key`，Tern 插件每次点击也会传（`clients/tern-plugin/src/host-store.luau:97`），但 `store.rs:452-489` `resolve_gate` **从不读取 `req.idempotency_key`**。`g.status != "open"` 且 `choice` 相同时直接返回 `Ok(g)`，随后 `server.rs:713` 依然无条件调用 `handle_gate_resolved_followup`（并再发 overview push）。对 `stagnation`/`budget`/`infra_paused` 分支会再次触发 `spawn_loop`（虽有 CAS 部分兜底）或改 `maxAttempts`；对 `"ask_user"`（`supervisor.rs:1097-1099`）还会**每次重复 `enqueue_steer` 把相同 choice 塞进插话队列**。另外该 `"ask_user"` 分支用 `choice`（按钮 id）当文本内容入队本身就可疑，且全代码库没有任何地方创建 `kind="ask_user"` 的 Gate（属未完成/死代码分支）。
   - 另：`resolve_gate` 不写回 `status='resolved'` 后的任务状态（权限 Gate 靠阻塞线程醒来 patch，重启后无人唤醒见 P1-8）。
3. **P2-15 上下文胶囊 `omittedCount` 与实际内容不符；多仓胶囊缺子仓 Diff 摘要**
   - 位置：`native/crates/workstation-server/src/capsule.rs:18,74-88`：取了 `evs`（最多 500 条事件）后计算 `kept_count = min(40, evs.len())` 和 `omitted_count = evs.len() - kept_count`，**但 `evs` 根本没有被拼进 `lines` 或 `capsule` JSON**（一条原始事件都没放进胶囊），返回给前端的 `omittedCount` 却谎报了 `len - 40`。此外 `:69` 只在 `task.effective_cwd` 跑一条 `git diff --stat HEAD`：对多 Git 子仓目录（如 `FutuClient` 聚合根，本身非单一 git 仓或改动分散在子仓）拿不到各子仓改动统计，跨 Harness 接手方看不到子仓改了哪些文件（`workflow.rs` 上游节点 summary 也只包含文本结论不含改动文件列表）。
4. **P2-16 `patch_task` 状态更新不进 `events` 事件表且无法清空 `pool_slot_id`；`runs.tokens` 恒为 0；`finish_run` 重复调用覆盖摘要**
   - `store.rs:207-234` `patch_task` 直接 SQL UPDATE，**不调用 `emit_event_tx`**，因此任务状态流转（如 `verifying`、`done` 之外的中间态）不会作为领域事件落 `events` 表，`context.events` 与 `bridge.subscribe` 增量游标无法完整还原状态轨迹（只能靠 overview 推送补拉）；`:222` `pool_slot_id` 未像 `threadId`（`:216`）那样处理 `Value::Null`，**永远无法通过 patch 清空**（池槽位释放后 `tasks.pool_slot_id` 仍残留旧槽位 id——REPRO-12 里也能看到任务 A 完成后仍带 `poolSlotId`）。
   - `runs` 表有 `tokens` 列，但 `finish_run`（`store.rs:248-260`）UPDATE 语句不含 `tokens=?`，`insert_run` 默认 0 → **`runs.tokens` 字段永远是 0**（`supervisor.rs:359` 只把 tokens 写进了 `turn_usage` 事件，前端读 `RunRecord.tokens` 拿不到真实值）。
   - `supervisor.rs:358`（turn 结束）与 `:425`（验证结束）对**同一个 `run_id` 调用两次 `finish_run`**：第二次覆盖 `summary` 和 `status`（agent 轮次结果变成 `passed/failed`，summary 变成验收命令摘要，agent 自报总结丢失；`workflow.rs:185-189` 又用 `recent_runs.first().summary` 当「独立验收」摘要、再用 `last_agent_message` 兜底，字段语义串味）。另外 `workflow.rs:212` 拼 summary 时 `format!("{}：{}", res.summary, log_digest["summary"])`，而 `verify.rs:256` 已经把 `log_digest["summary"]` 设成了同一个 `first_failure_summary` → **失败摘要重复拼接两遍**（REPRO-04B 日志里可见 `...失败...：...失败...` 原文重复）。
5. **P2-17 工作流轮询 SQL 重复查询偏多 & 父任务 `workUnits` 计划污染**
   - `workflow.rs` 主循环每 500ms tick 多次调用 `list_workflow_nodes`（`:252` 一次，循环内 `:302` 在 drain 每个 outcome 时调用、`:333` 一次、`:380` 又一次）和 `list_gates(resolved)`（`:308` 每 tick 拉 50 条已解决 Gate 再靠内存 `HashSet` 过滤）——无活动 outcome 时也在空查已解决 Gate 列表。可在单次 tick 内复用一次查询快照，已消费 Gate 按 revision 增量查。
   - `sync_plan`（`workflow.rs:396-402`）向父任务 `work_units` 写入 `wfnode_<id>` 同时 `:384` 写 `wf_<task_id>`，与 Supervisor 默认 `wu_<short6>_<i>`（`:224`）共存逻辑各自为政（workflow 分支目前没写 `wu_` 默认 3 条所以暂不冲突，但若工作流中途切 mode 到 autonomy 会因 `existing_wus` 非空而沿用节点 plan）。
6. **P2-18 CLI / 桌面 UI 对工作流和隔离参数暴露不完整，外部 ACP 桥接入口模式写死**
   - `workstation` CLI `launch`（`native/crates/workstation-server/src/bin/workstation.rs:59-67`）：无 `--isolation`（CLI 发起默认 `auto`，单 Git 仓静默进 worktree，用户在原目录看不到改动）、不支持 `--workflow-spec`（CLI 无法提交自定义 DAG，只能跑内置 2 节点工作流）、无 `--protected` / `--max-attempts` / `--budget` 参数；且 `workstation launch` 参数解析器（`:26-38`）的带值 flag 白名单没包含 `--autonomy`，`--autonomy A3` 会把 `"autonomy=A3"` 错误塞进 positional goal 文本里！（看 `:31`：`if a == "--verify" || a == "--goal" || a == "--mode"` 才把值转成 `key=value` push 进 positional，而 `--autonomy` 不在 `takes_val` 列表里——`--autonomy` 不被识别为带值 flag，其值 `"A3"` 会被当成普通 positional 参数拼进 goal 文本末尾！见 `:26-42` 循环：`--autonomy` 以 `--` 开头直接 `i += 1` 跳过，下一个元素 `"A3"` 不以 `--` 开头 → `positional.push("A3")` → goal 末尾多出 `" A3"`。）
   - 桌面 Composer（`apps/desktop/src/views/modals.rs` 与 `state/launch.rs`）不支持编辑/导入 `workflowSpec`，只能发 `mode="workflow"` 走内置 2 节点工作流；也不暴露 `driverCommand`（虽然 state 有 `launch_acp_cmd` 输入自定义命令，但拼接方式 `format!("acp:{acp}")` 会把含空格命令塞进 `driver_kind` 字段里）。
   - `native/crates/workstation-server/src/acp_stdio.rs:60-63`：外部 ACP 客户端通过 `workstation-server acp-stdio` `session/new` 创建任务时，RPC 参数里的 `driverKind` 写死为 `"omp-rpc"`（`run_acp_stdio(..., "omp-rpc")` 在 `main.rs:34` 写死）——外部通过 ACP 接入工作台时实际仍跑 omp 而非映射调用方想要的 harness（如设计定位是 Workstation 作为 ACP 服务端封装 omp 则可接受，但应与文档定位一致，别宣称等于透传到不同 ACP agent）。

---

## 5. 原始复现日志（2026-12-30 实跑原样摘录）

运行方式（临时测试文件 `tests/zz_audit_repro.rs`，12 个测试全部按预期复现断言通过，耗时 7.66s）：

```
cargo test --manifest-path native/Cargo.toml -p workstation-server --test zz_audit_repro -- --nocapture --test-threads=4
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.66s
```

关键观测输出原样：

```text
[REPRO-01] task.status=done attempt=1 protectedPaths=[] result.txt="0" verify.sh still tampered=true
[REPRO-02] task.status="done" verification.status=none_configured (zero verification commands actually ran)
[REPRO-03] status immediately after task.cancel="cancelled" -> 2.6s later="done" (resurrected!)
[REPRO-04A] parent verifyCommands=Array [String("test -f feature.flag")] protected=Array [String("guard.spec")] profile=A3 budget=2.5
            -> child verifyCommands=[] protected=[] profile="A2" budget=null child_cwd=.../home/worktrees/task_...
[REPRO-04B] n1 status="done" child_cwd=.../home/worktrees/task_... parent_base_cwd=.../repo feature.flag in parent repo=false
            n2 status="waiting_gate" failure_gate_open=true
[REPRO-05A] after skip_node resolved: task.status="waiting_gate" openGates.len=0 (UI shows 待审批 with nothing to approve)
[REPRO-05B] invalid choice accepted -> task.status="waiting_gate" node.status="waiting_gate" openGates=0 (permanent deadlock)
[REPRO-06] idempotent launch replay on DONE task: reused=true prompt_count 1 -> 2 task.status="done" attempt=2
[REPRO-07] switchDriver target=acp returned ok=true
[REPRO-07] driverKind="acp" status="ready" open infra_paused gate=Some("failed to spawn ACP agent 'acp': No such file or directory (os error 2)")
[REPRO-08] input gate answered; agent running 1.5s follow-up: task.status="waiting_gate" phaseText="待审批" openGates=0
[REPRO-09] before crash: pool slot state="leased"
[REPRO-09] after SIGKILL + fresh server restart: pool slot state="leased" (holder="task_c63aa..."), pool_task.status="running"
           workflow parent.status="running" node.status="running" openGates=0
[REPRO-10] rename entry path=old_name.txt oldPath=Some("new_name.txt") patch_for_rename_has_hunk=false; untracked patch has body lines=false
[REPRO-11] prompt turns started after switching harness mid-turn: count=2 overlapping_pairs(<0.95s)=1 timestamps=[...319.6898, ...320.0381]
[REPRO-12] after task A done & slot released: slot state="idle" dirty file STILL present=true (resetCmd never executed)
[REPRO-12] Task B verify command `test -f dirty_from_prev_agent.txt` PASSED (status="done") purely because Task A's leftover file existed in slot!
```

---

## 6. 建议修复批次与正向验收标准

建议按「先堵假通过/假交付，再修并发状态机，最后补恢复与外围契约」分 4 批推进；每批都必须配**断言正确行为**的正向回归测试（不能用复现时那种断言错误行为的断言）：

### 批次 1：防作弊与工作流交付真实性（P0-1、P0-2、P0-3、P0-5）
- 修复验收脚本默认保护条件、显式脚本入保护清单、`none_configured` 不再直接 `done`、iOS `.xcodeproj` 验收探测。
- 重构工作区拓扑（父集成工作区 + 子任务继承父契约/保护清单/驱动/预算 + 上游成果真实进入下游目录 + 父成本归集）。
- 目录池分组隔离与释放重置/隔离检疫。
- **正向验收标准**：
  1. Agent 篡改 `./verify.sh`（无论根目录还是子目录）后，文件被字节还原、该轮判 failed、任务**绝不**在第 1 轮标 `done`。
  2. 无验收命令的工程不再无验证自动 `done`（进入待补验收命令 Gate 或显式 `unverified` 状态）。
  3. 上游 agent 节点写的文件，下游 `command`/`mobile` 节点在其验收目录里**真实读得到**；父任务 `done` 时集成交付目录包含所有非跳过节点的代码成果；父 `spent_usd` 等于各子任务成本之和。
  4. 父级 `verifyCommands`/`protectedPaths`/`autonomyProfile`/`driverKind` 默认正确传到子任务；子任务篡改父级保护文件同样被拦截。
  5. 池任务 A 留下的脏文件不会直接流向任务 B；`resetCmd` 非零退出或目录非 clean 时槽位进入 `quarantined` 而不可租；不同工程组的池不会互串。

### 批次 2：并发、取消与 Gate 状态机（P0-4、P1-6、P1-7、P1-9、P1-12）
- `resolve_gate` 强制校验 `choice ∈ choices`；`loop_epoch` + `CancellationToken` 使取消立即生效且终态不可被旧 loop 覆盖；`switch_driver` 先停旧 loop 再启新 loop、修正裸 `acp` 解析与任务级 `driver_command`、不改 `mode`。
- 工作流 Gate 消费持久化（去掉内存 `handled_gates` 重放风险与启动全量重置 pending），裁决后父状态正确回到 `running`；`budget_exhausted` 子任务不再被当成超时杀掉；节点重试注入上次失败证据。
- 预算硬检查（含子任务汇总）、区分 infra 重试与验收轮次、不硬改 `maxAttempts`。
- **正向验收标准**：
  1. 任意非 `choices` 内 choice 调 `gate.resolve` 返回错误且 Gate 保持 `open`；`skip_node`/`retry_node` 后若还有待跑节点父状态为 `running`。
  2. `verifying` 期间 `task.cancel` 后等待超过验证耗时，状态始终为 `cancelled`；取消中的子进程组被终止，租约释放后无旧任务再写该目录。
  3. 运行中 `switch_driver` 后任一时刻最多只有 1 个 loop、1 个活跃 turn；裸 `"acp"` 不再去 spawn `"acp"` 可执行文件；切驱动不改变 `task.mode`。
  4. 子任务进入 `budget_exhausted` 时父工作流进入可见的等待预算状态而不是空等 45 分钟超时；重试节点 prompt 里包含上一轮失败原因。
  5. 超出 `budget_usd`（含子任务累加成本）触发预算 Gate 并停止继续调用模型，不会变成无限重开驱动。

### 批次 3：崩溃恢复与状态收敛（P1-8、P1-11、P2-14、P2-16 部分）
- Server 启动恢复（孤儿租约回收、`interrupted` 标记或基于 checkpoint 恢复、`boot_id` 隔离）、`spawn_loop` 统一 Err 收尾写终态并释放租约、Gate resolve 幂等持久化。
- **正向验收标准**：
  1. `SIGKILL` 运行中工作流与池任务后重启 Server：非本 boot 遗留任务在限定时间内被标记为 `interrupted`（或按 checkpoint 真实恢复推进）而不是永久假 `running`；死进程持有的池槽位立即释放/隔离回收而非锁 30 分钟；重启后历史 resolved Gate 不会被重放。
  2. 驱动启动失败（`infra_paused`）与租约等待超时时任务状态显示真实暂停/失败而非 `running`/`queued_lease` 假活，租约正确释放。

### 批次 4：Diff、胶囊、事件账本与 UI/CLI 契约（P2-13 ~ P2-18、P1-10 可观测部分）
- `repo_diff` 修正 `-z` rename 顺序、补全新文件 unified diff hunk、截断给 `truncated` 标志与真实总数；`runs.tokens` 落库与单次 `finish_run`（把 turn 与 verification 拆成两条 run 或分开字段存）；`patch_task` 支持 `poolSlotId: null` 并按需写事件；胶囊 `omittedCount` 与实际拼装一致、多仓子仓 diff 纳入胶囊；`overview.missions` 默认只返回根任务、父 mission 聚合子任务阻塞 Gate 并支持侧栏/工作台一键裁决与返回父任务；CLI 补齐 `--isolation`、`--workflow-spec`、`--protected`、`--max-attempts` 并修 `--autonomy` 参数解析 bug；UI 支持查看/编辑 DAG JSON 或提供常用工作流模板。

---

## 7. 本轮已验证「没有问题」的相邻点（避免误伤）

为保证审查客观，以下重点检查过的相邻链路在代码与测试中是正确或有防护的，无需误改：
- **Gate 防重放**：`store.resolve_gate` 对 `expectedRevision` 和 `actionDigest` 不匹配会报 `VERSION_CONFLICT`（`store.rs:467-476`），并发重复 resolve 已有 `WHERE status='open'` 原子更新保护（缺的是幂等键持久化与 choice 合法性校验，见 P0-4/P2-14）。
- **远程 Gate 提权**：`gate.resolve` 对非本机 full 权限且 `risk_class` 为 `high/critical` 的 Gate 强制要求 `gate:resolve:elevated` scope（`server.rs:707-711`），TOTP step-up 已有测试覆盖。
- **Tern 插件 Gate choice 映射**：Tern 虽然 UI 事件叫 `"approve"/"reject"`，但 `host-store.luau:1124-1141` 会先映射为 Gate 自身的显式 choice id（或 `g.recommended` / `reject_once`）再发 RPC，不会直接把 `"approve"` 发给 `gate.resolve`；且转发 `actionDigest` 与 `expectedRevision`。
- **已有的显式 `protectedPaths` 保护**：当用户显式把文件加入 `protectedPaths` 后，`check_and_restore_protected` 会在验收前比对字节并还原（`verify.rs:81-101`），`superagent_integration.rs:328` 的 `anti_cheat_protected_path_restored_and_rejected` 测试是真实有效的——问题出在**默认自动收集保护清单的条件写反**，不是还原机制本身坏了。
- **TOTP 远程安全与 DPoP**：已有独立 TLS/WSS 安全集成测试通过，不在本次核心链路问题清单内。


---

## 8. 修复核销表（2026-12-30 本轮实现与正向回归验证）

### 8.1 本轮验证证据总览

本轮所有测试断言的都是**修复后的正确行为**（不是「bug 仍存在」的复现断言），全部在真实 SQLite + 真实 UDS `RpcPipe` + 隔离临时目录上实跑通过：

- **`workstation-server` 包 Rust 测试：57/57 通过，0 失败，0 编译警告**：
  - 库单元测试 **16** 项：15 个动态图纯函数规划器测试（`src/workflow_edit.rs` `#[cfg(test)]`，覆盖 JSON tag camelCase、尾部追加、insertAfter+before 自动 splice 接线、ID 生成与重复/坏依赖拒绝、bypass 去重与根提升、detach/error/删空保护、locked/running/waiting_gate 矩阵、`cancelNode(remove=true)` 停子任务并移除、done 改参 resetToPending 与下游 warnings、failed 改参+retry 批量组合、setDependencies 环/自依赖/缺失依赖拒绝、级联重跑与跳过 running 保护、maxParallel 边界与多 op 失败整批回滚语义、同批 cancel+retry）+ 1 个既有 UTF-8 边界测试。
  - 集成测试 **41** 项：原 5 个测试文件共 **23** 项全部保持通过（`mobile_workflow_gitlab_test` 4、`real_omp_and_tls_verification` 3、`security_and_replay_regression` 5、`superagent_integration` 10、`tern_bridge_integration` 1，含原并行 DAG、跨 Harness 切换、ACP 安全沙箱等），新增 **`tests/workflow_dynamic_test.rs` 18** 项正向集成测试（下表逐项引用测试函数名）。
- **桌面客户端 Rust 测试：28/28 通过，`cargo check --all-targets` 0 警告**（20 单测 + 8 集成，含新增 `tests/workflow_dynamic_ui_test.rs` 全链路 Headless UI 测试）。
- **真实 AppKit 离屏 E2E**：`bash apps/desktop/scripts/verify-e2e.sh` 输出 **`ALL_NSH_VERIFICATION_PASSED`**，平台测试 **11/11 通过**（含新增 `e2e/workflow_dynamic_e2e.test.tsx` 在真实 `workstation-server` 上完成「在线添加节点 → 自动执行至全部 done → bypass 预览移除 → 重跑目标节点」），产出 **21 张主截图 + 12 张主题截图**。

> 下面表中的测试名未加特殊说明时，均指 `native/crates/workstation-server/tests/workflow_dynamic_test.rs` 中的 `#[tokio::test]` 测试函数。

### 8.2 逐项核销状态表

| 审计编号 | 核销状态 | 本轮已修内容与实测正向证据 | 仍未修 / 边界说明（不隐瞒） |
| --- | --- | --- | --- |
| **P0-1** 根目录 `./verify.sh` 不受保护、篡改假通过 | **已修复并验证** | 修掉写反条件；`verify.rs` 新增 `extract_script_protected_paths`（保护 `.sh`/`.py`/`Makefile`/路径型文件等，`./` 规范化、去重），launch 时自动并入 `protectedPaths`；`execute_verification_with_cancel` 在验收前**和验收后**各做一次 `check_and_restore_protected` 并合并违规，违规时独立失败签名 `protected-violation:<files>`。证据：`p0_1_root_verify_sh_tamper_restored_and_genuinely_verified_next_turn`（Agent 首轮篡改 `verify.sh` 为 `exit 0` 并保留 `result.txt=0` → 首轮验收判 `failed`、磁盘 `verify.sh` 还原为原始字节、`protectedViolations` 记录 `verify.sh`、不 `done`；第 2 轮写入真值 `42` 后才以 `attempt=2` 真实验收通过 `done`）。 | 默认保护仅自动收集 `verifyCommands` 里显式出现的脚本/路径型 token；若 Agent 改的是未被任何验收命令引用的其他测试文件且用户也未加 `protectedPaths`，不会自动保护该文件。 |
| **P0-2** `none_configured` 直接 `done`、命令节点空命令放行、探测不全 | **已修复并验证** | `none_configured` 与 `passed` 分离：无命令时开 `verify_required` 高风险门禁（`provide_and_retry`/`accept_unverified`/`abort`，推荐 `provide_and_retry`），只有 `passed`（含移动端独立验收通过）才自动 `done`。`provide_and_retry` 从 `gate_notes` 读取按行/`;` 分隔的命令并自动保护引用脚本、写回 `verifyCommands` 后恢复执行（备注为空则重开提示门禁、绝不 `done`）；`accept_unverified` 才写 `done` 并发带 `verificationKind:"human_accepted_unverified"` 的 `task_done` 事件。命令节点命令为空时 fail-closed（`ok:false`，不再「视为通过」），内置 `check` 节点填入父级 `verifyCommands`。探测补 `bash verify.sh`（不要求 `+x`）、`.xcworkspace`/`.xcodeproj` 的 `xcodebuild` 构建、混合工程 `gradlew` 不再要求其它命令为空。桌面门禁卡补了备注输入框。证据：`p0_2_none_configured_opens_verify_required_gate_and_both_paths_work`、`waiting_gate_batch_edit_cancels_old_gate_and_dynamic_node_status_visible`（空命令节点失败摘要明确拒绝默认放行）、`acp_host_fs_sandbox_and_permission_cancel_end_to_end`（原测试 `verifyCommands:[]` 在只有 `verify.sh` 的目录自动探测并通过，门禁计数不变）。 | `.xcodeproj` 默认 scheme 取工程文件名（未启动进程跑 `xcodebuild -list` 避免 launch 卡顿），工程 scheme 与项目名不一致时用户需在 `verifyCommands` 显式指定；`accept_unverified` 属明确人工知情确认入口（UI 按钮文案明示「未验证交付」）。 |
| **P0-3** 父无工作区/租约、子丢契约、跨节点成果不可见 | **已修复并验证** | 父工作流走统一 `prepare_workspace` + 租约心跳 + 终结释放，`effectiveCwd` 指向父集成目录；子 agent 默认 `cwd` 继承父集成目录、`in-place` 共享（`lease_holder=parent_id`、`family_shared` 租约重入、子释放不删父租约）；继承 `verifyCommands`/`protectedPaths`/`autonomyProfile`/`driverKind`/`maxAttempts` 与父任务级驱动覆盖；显式指定 `cwd`/`isolationMode` 的节点尊重节点配置；`builtin_workflow` 节点 `cwd` 默认 `None` 继承集成目录，`check` 填父 `verifyCommands`。证据：`p0_3_workflow_integration_workspace_shares_artifacts_and_inherits_contract`（父 `worktree` 隔离、子写 `feature.flag` 后父集成目录可读、下游 `command` `grep` 验收通过、原 checkout 干净、子 `A3`/保护清单/验收命令全部继承）；`workflow_dag_parallel_context_handoff_and_failure_gate_skip`（原并行测试保持并行）。 | 显式指定 `isolation_mode="worktree"` 的节点仍各自在独立 worktree 写未提交改动（按用户显式选择隔离），这些游离 worktree 的改动**不会自动 merge** 回父集成目录（需在图里配置收敛节点处理；默认共享集成目录模式无此问题）。 |
| **P0-4** Gate choice 不校验、`allow_once` 隐式别名、假 `waiting_gate`、内存 `handled_gates`、启动重置 `done`、重入重放 | **已修复并验证** | `resolve_gate` 在 revision/digest 校验后强制校验 `choice ∈ choices`（不符 `INVALID_INPUT` 不写库）；去掉 `retry_node`/`continue_more` 的 `allow_once` 别名；持久化消费改由节点行 `waiting_gate` + `context.nodeAttempt == row.attempt` 状态迁移保证幂等（无内存集合，重启不重放）；`create_gate` 对 `wfnf:` 与 `verify-required:` 用幂等键；父状态按 open 门禁派生恢复 `running`；loop 启动只为缺失行插入 `pending` 不重置 `done`；`prompt.submit` 对工作流改为转发运行中子任务或排队后续指令，loop 停止时返回 `INVALID_INPUT` 并把文本记到时间线不丢字也不全量重跑；CLI `gate resolve` 缺省取 `recommended` 而非 `allow_once`。证据：`p0_4_gate_choice_validation_exact_matching_and_idempotent_resolve`、`remove_waiting_gate_node_cancels_its_gate_and_abort_gate_cancels_workflow`、`workflow_prompt_submit_forwards_to_running_child_without_resetting_graph`。 | `GateResolveRequest.idempotency_key` 字段本身仍未单独建列存请求级幂等键（防重放已由 `transitioned` 状态转换幂等 + Gate 幂等键覆盖，见 P2-14）。 |
| **P0-5** 池 `resetCmd` 死字段、脏目录跨任务污染 | **部分修复**（核心污染路径已修） | `release_pool_slot` 真正执行槽位 `reset_cmd`：先把槽位置为 `releasing`（`acquire_pool_slot` 不可抢租）并在锁外运行命令（60s 超时），exit 0 才回 `idle`，非 0/超时自动置 `quarantined`；`quarantine=true` 显式释放仍直接隔离；任务 `done` 或取消释放工作区均走该路径清理槽位；重复 `pool.import` 可更新 `reset_cmd`。证据：`pool_reset_cmd_executes_on_release_and_quarantines_on_failure`（Task A 在池槽位写 `dirty.txt` 后 `done` → `dirty.txt` 被 `resetCmd` 清掉且槽位回 `idle`；配了 `exit 7` 的槽位释放后进入 `quarantined` 而非 `idle`）。 | **不同工程组的目录池 `group` 隔离未做**：池仍是全局共享池，不按工程分组隔离槽位；未配置 `resetCmd` 的槽位释放后仍不自动 `git clean`（为兼容保留现场与既有测试）。建议多工程池用户务必配置 `resetCmd`。 |
| **P1-6** 取消在验收中复活成 `done` | **已修复并验证** | `verify.rs` 新增可取消执行 `run_shell_capture_with_cancel`/`execute_verification_with_cancel`（50ms 轮询 `try_wait`，取消或超时即 `kill(-pgid, SIGKILL)` 进程组并返回 `status="cancelled"`）；`supervisor` 在 `pump_turn` 后与验收后都检查取消旗标，取消时关闭 driver、`finish_run(cancelled)`、`update_task_status(cancelled)`（同时清 `active_run_id`）、取消 open 门禁并释放租约，绝不进入 `done` 分支；`cancel_task` 同时取消任务 open gates，已 `cancelled` 任务的非权限 Gate follow-up 直接忽略。证据：`p1_6_cancel_during_verification_never_resurrects_to_done`（`sleep 4 && ...` 验收中取消后等 5.5s 仍为 `cancelled`、`activeRunId=null`、无 `task_done` 事件）。 | 无（`mobile` 验证阶段内部外部工具调用若正在跑，取消旗标在返回后拦截，不写 `done`）。 |
| **P1-7** 裸 `"acp"` 启动失败、运行中切换并发双 loop、强改 `mode` | **已修复并验证** | `ensure_driver` ACP 命令解析优先级改为 `__task_acp:<tid>` > 非空 `acp:` 后缀（排除裸 `acp`/`acp-v1`） > `__acp_command` > `claude-code-acp`，裸 `"acp"` 绝不再作为二进制名执行；`switch_driver` **先解析并预检可执行文件存在**（不存在同步返回 `DRIVER_NOT_FOUND`，原任务 `driverKind`/状态/门禁完全不动），再置取消旗标并轮询等 `loop_running=false`（最长 10s，超时返回 `SWITCH_BUSY` 不强开第二 loop），停干净后再 close driver、保存任务级命令（不写全局 `__acp_command`）、清 `threadId`、更新 `driver_kind` 并**保留原 `task.mode`** 启动新 loop（workflow 传 `None` 走图恢复，autonomy 传胶囊交接 prompt）。证据：`switch_driver_preflight_bare_acp_fix_and_no_overlapping_loops`（不存在可执行文件预检拒绝且原任务未变；裸 `driverKind="acp"` + `driverCommand` 用最小 ACP Python 代理真实跑通 `done` 无 `infra_paused`；运行 6s 慢任务中途切换在 <5s 内完成、共恰好 2 次 prompt、第二个 prompt 在旧进程被杀后才启动、旧慢进程醒来应写的标记文件不存在、`mode` 仍为 `autonomy` 且最终 `done`）。 | 若旧 loop 卡在完全无响应的极端阻塞超过 10s，会拒绝本次切换（宁可报错也不并发跑两个 loop）。 |
| **P1-8** 崩溃/重启僵尸 `running`、死进程租约锁 30 分钟、无恢复入口 | **已修复并验证** | `start_server` 在触碰 DB 恢复前先做 socket 存活预检（防止第二个进程误暂停活着的 Server 的任务）；`recover_after_restart` 立即回收 `leased/releasing` 池槽位、清空 `writer_leases` 与重置 leased 设备、把孤儿驱动对话框 Gate（`permission`/`input_request`/`select_request`）置 `cancelled`（死进程的等待者已不存在）、把 `workflow_nodes.status='running'` 重置为 `pending`（保留 `done`/`skipped`/`waiting_gate`）、非终态任务置 `paused` 清 `active_run_id` 并为没有 open Gate 的任务创建 `interrupted` 恢复 Gate（`resume_interrupted`/`abort`；恢复父工作流时连带恢复处于暂停/挂起的子任务）。证据：`sigkill_restart_recovers_leases_orphan_gates_and_done_workflow_nodes`（真实 `workstation-server` 二进制运行池任务+工作流并强插 open 权限 Gate 后 `SIGKILL` → 重启后池槽位立即 `idle`、新任务可立即租到、孤儿权限 Gate `cancelled`、中断任务带恢复门禁、`done1` 节点仍 `done`、`slowc` 变 `pending`、`resume_interrupted` 后跑到 `done` 且 `done1` 的执行计数文件仍为 **1 行**未重跑）。 | 进程内正在执行但尚未写入磁盘的 Agent 流式增量不会自动补齐（代码文件已在磁盘保留，`resume_interrupted` 让 Agent 基于现有现场续跑）。 |
| **P1-9** 预算治理（`budget_usd` 硬检查、子成本归集、`--max-cost` 掩盖预算原因、轮次虚增、stagnation 硬改 20） | **部分修复** | 已修：父工作流 `spent_usd` 每 tick 通过单行 SQL `SUM(spent_usd)` 汇总全部子任务成本并写回父任务（不再永远 `$0.000`）；父工作流 `spent >= budget_usd` 触发父 `budget` Gate（按预算值幂等防重）并暂停调度新 pending 节点，`continue_more` 追加预算（当前预算翻倍）并 `meta` 持久化去重、`abort` 取消；`stagnation` 的 `retry_new_direction` 不再硬编码 `maxAttempts=20` 而改为按 `max(max_attempts+10, attempt+5)`；`budget` Gate 去掉 `allow_once` 别名。`patch_task` 支持更新 `budgetUsd`（含 `null` 清空）。 | **未修子项（如实保留）**：① 非工作流的单自治任务 `budget_usd` 美元硬检查仍未加（omp 仍靠 `--max-cost` 会话上限，ACP 无美元硬停）；② `prompt` 发送失败 / `DriverDied` 时 `attempt` 仍先 +1，infra 重试与验收轮次未拆成独立字段；③ `write_overlay_yaml` 对 omp 的 A1/A2/A3 仍未差异化写入 overlay（档位差异目前只作用于 Workstation 自身 policy 审批判断）。 |
| **P1-10** 子任务 `budget_exhausted` 空等 45 分钟、子 Gate 父工作台不可见、子任务刷侧栏 | **部分修复**（状态与门禁可见性已修，列表过滤未改） | 已修：子任务 `budget_exhausted`/`waiting_gate`/`paused`/`stagnated` 识别为等人工挂起态，**不计入节点有效执行超时**；`workstation.mission` 新增 `childOpenGates`；桌面父工作台门禁置顶区同时渲染父门禁与全部子任务 open 门禁（带专门标签），点击按钮直接裁决该子门禁并自动刷新。证据：`child_budget_exhausted_surfaces_in_child_open_gates_and_resumes_to_done`（子任务 `maxAttempts=1` 进预算门禁 → 1.5s 后节点仍 `running` 未被当超时杀 → 父 `childOpenGates` 出现子 `budget` Gate → 直接对该 Gate `gate.resolve continue_more` → 子第 2 轮补齐文件通过验收 → 父工作流 `done`）；桌面 Headless `workflow_dynamic_ui_test.rs` 实测子门禁在父工作台点击裁决 RPC 发出。 | **未修子项**：`overview.missions` 与 `list_tasks` 仍包含子任务（未默认过滤 `parent_task_id IS NULL`，避免破坏现有 `workstation.overview` 消费方与测试契约，子任务仍会出现在侧栏与看板中，侧栏也有任务搜索与过滤）；子任务标题仍带 `· <parent_task_id>` 后缀；无专门「← 返回父工作流」面包屑（可点侧栏父任务返回）；`sync_plan` 中 `waiting_gate` 的 work_unit 映射仍为 `running`。 |
| **P1-11** Loop Err 退出不收敛状态与租约、`queued_lease` 假活、`infra_paused` 显示 `running` | **已修复核心路径并验证** | `spawn_loop` 外层捕获 `run_loop` 的 `Err(e)`：若任务当前非 `done/cancelled` 则写 `status="failed"`、`activeRunId:null`、写 `task_failed` 事件、推 overview、释放并清空 `rt.workspace`（租约等待超时不再永卡 `queued_lease` 假活）；`infra_paused`（driver spawn 失败）由 `create_gate` 将 `running` 置 `waiting_gate` 并在界面显示 `待审批`，重试走精确 `retry_launch`/`retry_pool` 恢复；工作流图变更与门禁裁决通过 `wf_notify` 即时唤醒 loop。 | `infra_paused` 暂停期间工作区目录保留在 `rt.workspace` 供恢复复用（有意保留未提交现场），其 writer 租约停止心跳后靠 30min TTL 过期回收兜底（与 `stagnated`/`budget_exhausted` 一致）。 |
| **P1-12** 同 cwd 并行冲突、节点重试盲跑不带失败原因 | **已修复核心项并验证**（重试证据只注入上一轮） | 调度器对候选节点解析规范化目标路径 `resolve_node_cwd` 建冲突域：目标目录与正在运行节点相同的候选本轮跳过，不同子目录照常并行（受 `maxParallel` 约束）；`retry_node`/重跑节点在新 child `goal` 中注入「上一轮本节点尝试未通过原因」段落（`prev_summary`）。证据：`workflow_dag_parallel_context_handoff_and_failure_gate_skip`（不同子目录 `work/a`/`work/b` 仍并行 <1.2s 同时启动，JOIN 仍拿到两者摘要）；`running_node_guards_cancel_node_and_batch_edit_retry_recovery`（同目录节点修改/移除保护、取消+编辑+重跑后恢复 `done`）。 | 冲突域判定按「目标目录路径相等」比较；一个节点写父目录、另一个并行写其**嵌套子目录**的前缀包含重叠不做跨级检测（各节点各自显式 `cwd` 时由用户保证目录树不交叉）；重试 prompt 注入的是本节点最近一次失败摘要（不含跨多代所有历史失败长列表，假设账本另有记录）。 |
| **P2-13** `repo_diff` rename 颠倒、新文件无正文、`truncated` 缺失 | **部分修复** | rename `-z` 字段顺序修正（`path` = 新路径、`oldPath` = 原路径，`oldContent` 用 `HEAD:<oldPath>` 读取），`git diff` 加 `-M`；未跟踪 `??` 文件 patch 补齐 `diff --git`/`new file mode`/`--- /dev/null`/`+++ b/...`/`@@ -0,0 +1,N @@` 与 `+` 正文行；`summary` 增加 `truncated` 布尔标志。原生 `DiffView` 全量 Patch 模式与单文件 `old_content/new_content` 模式均已通过离屏实拍回归（`02`/`03` 截图 E2E 通过）。证据：`repo_diff_rename_paths_and_untracked_patch_hunk_correct`（`new_name.txt`/`oldPath=old_name.txt`、`oldContent` 含旧内容、patch 含 `new_name.txt` 与未跟踪文件 hunk 正文 `+hello untracked`）。 | `summary.files` 在改动超过 100 个文件截断列表时仍写的是返回列表长度（未额外跑一条总数查询写 `totalFiles`；`truncated` 标志已给出截断信号）。 |
| **P2-14** 重复 `gate.resolve` 重复执行副作用 | **已修复副作用幂等**（字段级幂等键未单列） | `store.resolve_gate_with_transition` 返回 `(GateRecord, bool transitioned)`：只有 `open → resolved` 原子更新真正发生（`transitioned=true`）时 `server.rs` 才调用一次 `handle_gate_resolved_followup`；已 resolved 且同 choice 的重试只返回原 Gate（原 `revision` 不变）并补发广播通知，**不再重复改 `maxAttempts`、不再重复 `spawn_loop`、不再重复 `enqueue_steer`**。证据：`p0_4_gate_choice_validation_exact_matching_and_idempotent_resolve`（重复 resolve 同 choice 后 `revision` 不变，工作流保持 `done` 不重复触发后续动作）。 | `idempotency_key` 参数未单独持久化列（使用 gate 主键 + 状态机已达成幂等效果）；死代码 `ask_user` 分支未清理（全代码库不创建该 kind Gate，不会走到）。 |
| **P2-15** 胶囊 `omittedCount` 虚报、多仓缺子仓 Diff 摘要 | **未修（延后）** | 本轮未改动 `capsule.rs` 计数口径与多仓 `git diff --stat` 汇总逻辑。 | 完整保留待后续修复：`omittedCount` 计算基于 `evs` 但原始事件未拼入胶囊的问题仍在；跨子仓目录胶囊的子仓 diff 摘要缺失仍在。 |
| **P2-16** `patch_task` 无领域事件/不能清 `pool_slot_id`、`runs.tokens=0`、两次 `finish_run` 覆盖、失败 summary 重复拼接 | **部分修复** | 已修：`patch_task` 支持 `poolSlotId:null` 清空、`budgetUsd` 设置/清空、`verifyCommands`/`protectedPaths`/`title` 更新；`update_task_status` 在终态/暂停态同步清 `active_run_id`；`workflow.rs` 命令节点 summary 直接用 `res.summary`（不再把 `log_digest.summary` 重复拼第二遍）。证据：`repo_diff`/`pool` 测试与全量集成测试通过（池任务释放后槽位正确）。 | **未修子项**：`patch_task` 仍不发 `status_changed` 领域事件到 `events` 表（避免高频中间态 patch 刷事件表并改变事件序号基线，状态变化靠专门事件与 overview push 同步）；`runs.tokens` 仍未写入 `runs` 表（仍在 `turn_usage` 事件中）；turn 结束与验证结束仍对同一 `run_id` 两次 `finish_run`（agent 文本 summary 与验收 summary 未拆成两条 run 记录）。 |
| **P2-17** 工作流每 tick 重复查库、`wf_notify` 无唤醒 | **部分修复** | 新增 `TaskRuntime.wf_notify: tokio::sync::Notify`，图变更、Gate resolve、取消、`retry` 均即时 `notify_waiters` 唤醒 loop（修改无需最坏等 500ms）；`list_workflow_nodes` SQL 过滤 `status != 'removed'`；`apply_workflow_mutation` 单事务一次完成全部读写（不在规划器内逐节点开连接）。 | 未做查询快照合并与 resolved Gate 增量游标查询：loop 每 tick 仍按固定次数读 `list_workflow_nodes` 与最近 100 条 resolved gates 后按 `nodeId`/`nodeAttempt` 过滤（节点 ≤64、单次查询为毫秒级索引读，但仍有固定周期查询开销）。 |
| **P2-18** CLI 参数缺失与 `--autonomy` 串入 goal、UI 无自定义 workflowSpec、ACP 桥接写死 omp | **部分修复** | `workstation` CLI `takes_val` 补齐 `--autonomy`、`--isolation`、`--driver`、`--driver-command`、`--budget`、`--max-attempts`、`--workflow-spec`、`--protected` 等，所有带值 flag 的值都不再进 positional（修掉 `--autonomy A3` 把 `A3` 拼到 goal 末尾的 bug）；`workstation launch` 支持 `isolationMode`/`driverKind`/`driverCommand`/`budgetUsd`/`maxAttempts`/`protectedPaths`/`title`/`workflowSpec`（接受 JSON 字符串或 JSON 文件路径）；新增 `workstation workflow show/add/remove/retry/parallel` 子命令；`workstation gate resolve` 未传 `--choice` 时查 Gate `recommended`，无推荐则报错列出可选 choices 不再默认 `allow_once`；`gate.resolve` 支持 `--note`/`--text` 传备注。桌面可通过 DAG 页对任何已创建工作流动态增删节点。 | 桌面「新建任务」Composer 仍不直接提供 `workflowSpec` JSON 文本框（先用内置 `workflow` 模式创建再到 DAG 页编辑，或用 `workstation launch --mode workflow --workflow-spec file.json` / `workflowSpec` RPC 提交自定义初始 DAG）；`workstation-server acp-stdio` 对外作为 ACP 服务端时仍固定封装 `omp-rpc`（与「Workstation 原生桥封装 omp 供 Tern 调用」定位一致，非透传到外部 ACP agent）。 |

### 8.3 明确未修 / 延后清单汇总（下轮优先候选）

以下子项本轮**没有修**，文档与界面也不应对它们做已完成承诺：

1. **胶囊准确性（P2-15）**：`capsule.rs` 的 `omittedCount` 与实际拼装内容一致化、多仓工作区各子仓 `git diff --stat` 摘要纳入交接胶囊。
2. **全局 `overview` 子任务隔离（P1-10 剩余）**：`workstation.overview.missions` 默认只返回根任务并提供 `children`/`parentTaskId` 嵌套或单独子任务查询接口，同步调整侧栏/看板与统计口径（需连同外部 Tern/CLI 消费方一起迁移）；子任务标题去掉内部 UUID；「← 返回父工作流」面包屑。
3. **自治单任务预算硬检查与轮次治理（P1-9 剩余）**：非工作流模式 `spent_usd + child_spent >= budget_usd` 的 Supervisor 硬门禁（不依赖 omp `--max-cost` 会话累计语义）、区分 `infra_retry_count` 与验收 `attempt`（避免 infra 抖动提前吃光预算轮次）、`write_overlay_yaml` 按 A1/A2/A3 写差异化 omp overlay。
4. **事件账本与 Run 模型（P2-16 剩余）**：任务状态流转领域事件（节流或按关键状态转换发 `task_status_changed`，且不影响现有防巨表上限策略）、`runs.tokens` 落库、turn run 与 verification 记录拆分避免 `finish_run` 二次覆盖。
5. **目录池分组隔离与默认清理（P0-5 剩余）**：池槽位增加 `group` 标签并在 `acquire_pool_slot` 按工程组过滤租约，避免不同工程共用同一目录池互串；无 `resetCmd` 池槽位的默认清理策略（需设计不破坏用户未提交改动的安全规则）。
6. **L2/L3 自治改图与拖拽画布（动态工作流后续层）**：Planner/Agent 通过 `workflow.mutate { actor:"agent" }` 提议改图并配 `graph_edit` Gate 自动审批策略、失败自动插诊断节点建议；桌面自由拖拽 DAG 画布与连线编辑（当前为卡片列表 + 弹窗依赖 chips）。

另外两条边界提醒（非缺陷，使用方式相关）：
- 节点显式指定 `isolationMode="worktree"` 时产物留在各自游离 worktree，不会自动合并回父集成工作区；默认（未指定 `cwd`/`isolationMode` 的子节点）走共享父集成目录，无此孤岛问题。
- 桌面 App 已更新到新版后，需执行一次 `make install-local` 重启常驻 launchd `workstation-server` 才能在个人常驻任务上启用 `workflow.mutate`/`workflow.getGraph` 与启动恢复；未重启前 App 自动只读降级并提示，不会崩溃。

---

## 9. 动态工作流二次深度复查与 Workflow Studio 核销（2026-12-31）

在「动态工作流编辑面板 + 模板/版本/草稿持久化」需求启动前，对现有 `workflow.rs` / `workflow_edit.rs` / `store.rs` / `supervisor.rs` / `db.rs` 做了第二轮逐行复查。新增发现并修复了 **1 个 P0 进程泄漏/互斥卡死缺陷** 与多项 P1 数据膨胀、指令丢失和失败归因缺陷，并全部配真实回归测试核销：

| 编号 | 根因（证据位置） | 修复方案 | 核销测试 |
| --- | --- | --- | --- |
| **W2-P0-1** | `cancelNode`（非 remove）对 `running` 的 `command`/`mobile` 节点只在 `child_task_id` 非空时取消子任务，而这两类节点 `child_task_id == NULL`，执行器只监听整流共享的 `rt.cancel_signal` → 节点行已标 `cancelled`/`removed`，但 shell 子进程继续跑满命令（如 `sleep 6 && touch slow_done.txt` 照写文件），且 loop 内存 `running` map 一直占着 `target_cwd` 互斥锁阻塞下游直到进程自然结束 | `TaskRuntime.node_cancels: Mutex<HashMap<String, Arc<AtomicBool>>>` 节点级取消令牌；每个节点 spawn 时建立独立 `eff_cancel` 并用 relay 任务合并 `rt.cancel_signal` 与节点令牌；`PlannedMutation.cancel_running_node_ids` 经事务结果带出，`supervisor` 在事务后立即置位取消节点并 `wf_notify` 唤醒 | `workflow_studio_test::apply_spec_cas_running_guards_and_graph_version_retention_and_tombstones`（删除 `sleep 6 && touch slow_done.txt` 后约 1s 内收尾到 done，`slow_done.txt` 未生成） |
| **W2-P1-1** | `drain_queued_steer` 每 tick 无条件把 steer 行标 `consumed`，文本却只在同 tick 新启动 agent 时拼入 prompt；纯 command 运行期或并发满时指令永久丢失 | `peek_queued_steer`（只读）+ 仅在至少一个 agent 携带该指令启动后 `consume_steer_ids` | `steer_directives_not_dropped_while_command_nodes_running_then_consumed_by_next_agent` |
| **W2-P1-2** | 幂等结果 JSON 写入 `meta`（`wf_mut:*`）与预算去重键（`wf_budget_done/last`）永久不清理，`meta` 无界膨胀；每 tick 扫 100 条 resolved gates 再内存过滤 | 快照表 `workflow_graph_versions` 存幂等键（唯一部分索引）+ 每任务 100 版裁剪；`gates.consumed_at` 部分索引增量消费与预算 `budgetBase` 去重；Schema v3 迁移清理历史键并回填历史非 open 门禁 `consumed_at`；no-op `applySpec` 不写版本 | `apply_spec_atomic_diff_history_rollback_layout_and_idempotency_no_meta`、`apply_spec_cas_running_guards...`（SQL 直接断言 `meta` 垃圾键为 0、快照 ≤100、墓碑 ≤100） |
| **W2-P1-3** | 失败终止（`onFailure=fail`、门禁「标记失败」、审批驳回）之前只能借用 `abort` 落为 `cancelled` 且从不发 `task_failed`；而 `abort` 既有测试契约是 `cancelled` 不可改 | 新增 `fail_workflow` 门禁选项（保留 `abort` 兼容取消语义）与 `onFailure`（`gate/skip/fail`）与 `autoRetry`；`finalize_workflow_failed` 统一级联收尾、取消并行运行分支、关闭残留门禁并落 `failed` + `task_failed` | `engine_on_failure_skip_and_fail_and_fail_workflow_gate_choice`、`engine_approval_gate_node_approve_reject_and_parallel_nonblocking`；旧 `abort` 测试保持通过 |
| **W2-P1-4** | 节点首次失败即停摆等人工裁决，缺少节点级自动重试 | `autoRetry`（0..=5）自动重试并把上轮失败摘要注入 agent prompt，事件 `workflow_node_auto_retry` | `engine_auto_retry_recovers_flaky_command_without_human_gate`（3 次尝试自愈 done、0 门禁） |
| **W2-P1-5** | 模板/草稿/版本/图历史/整图原子应用/画布布局持久化/预检整体缺失，桌面 `launch` 不支持自定义 spec 与模板 | 完整 Workflow Studio（表/RPC/CLI/NSH 三栏画布面板/内置 6 模板/模板血缘） | `workflow_studio_test.rs` 10 个集成测试、`workflow_studio_ui_test.rs` 2 个 Headless 测试、`workflow_studio_e2e.test.tsx` 真实 AppKit E2E |

> 已明确保留并验证的既有语义：`cancelNode` 显式人工暂停保留节点 `cancelled` 与父 `running`（供用户随后 `retryNode`/编辑恢复），`abort` 门禁选项继续映射 `cancelled`；两者均有原有测试锁定，未做任何破坏性变更。
