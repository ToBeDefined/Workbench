# M4 GitLab MR / CI / Tern 面板与 Eval 验收记录

## 结论概览

- **离线自动化验收（默认 CI 层）：通过。** `node test-e2e/m4/run-offline.mjs` 全绿，约 8–10 秒完成，零外部网络访问、零真实 GitLab token、零付费模型调用、零模拟器点击副作用。
- **隔离 Tern 插件验证：通过。** 使用 Tern 官方 `plugin test` 隔离环境（独立 `TERN_CONFIG_DIR` 与临时 `HOME`），typecheck 全过，3 个 Luau 单测/E2E spec 全过，MR 第 5 个 Tab 在真实 Tern bundle 中渲染出 `.workstation-mr-tab` 布局。
- **外部 GitLab 沙箱验收（`run-sandbox.mjs --execute-sandbox`）：未由后台代跑（`not_run`）。** 仅操作用户预授权测试 group 下的 `workstation-sandbox/` 分支与 Draft MR，必须显式人工提供环境变量与 CLI 双重确认。离线已验证其双重拒绝守卫、root namespace 拒绝、代码级禁 merge 包装器与 `workstation-sandbox/` 分支前缀。
- **付费真实模型 Eval（`evals/v1` `--execute`）：未由后台代跑（`not_run`）。** 40 任务数据集的隐藏测试非空性证明与离线 14 项 `--self-test` 全过（40/40 未解失败、40/40 参考解通过）；真实模型 `Pass@NoHuman`、`False Done Rate` 等分数在报告中明确标 `not_run`，未填占位通过率。

## 1. 离线验收一键复现命令

```bash
# 1) M4 E2E 离线全链路（fake HTTP GitLab + 真 git push + 真 daemon/CLI + 隔离 Tern）
node test-e2e/m4/run-offline.mjs

# 2) M4 单测与契约层
pnpm exec vitest run packages/forge-gitlab packages/forge-core packages/capability-host packages/domain-client-scheme packages/domain-client-log packages/viewer-tern packages/workflow/test/multi-repo-changeset.test.ts packages/runtime-omp/test/skill-args.test.ts apps/workstationd/test/m4-routes.test.ts
node clients/tern-plugin/scripts/verify.mjs --mode typecheck
node clients/tern-plugin/scripts/verify.mjs --mode smoke

# 3) 40 任务 Eval v1 离线非空性与静态自测
node scripts/eval/suite-runner.mjs --manifest evals/v1 --dry-run
node scripts/eval/suite-runner.mjs --self-test
```

## 2. 离线全链路自动化覆盖了什么

### 2.1 假 GitLab HTTP 服务器与 `glab` 子进程传输

`test-e2e/m4/fake-gitlab-server.mjs` 是真实 `node:http` 服务器（`127.0.0.1` 随机端口），状态化维护：

- MR CRUD（`source_branch`、`state` 过滤与分页）、`Draft` 与 `state` 分离、描述更新；
- Notes 列表/创建/更新、Discussions 列表与回复、Diffs 列表（含 `too_large`/`collapsed` 文件）；
- `POST .../uploads` 二进制 multipart 解析（按字节边界切分，不做 UTF-8 字符串转换，避免二进制损坏）；
- Pipelines（精确 `sha` 查询过滤）/ Pipeline Jobs（按 tick 推进脚本化状态）/ Job Trace 纯文本下载 / Job retry；
- `/merge` 端点陷阱：任何 segment 为 `merge` 的请求都会计入 `mergeAttempts` 并返回 403。

`test-e2e/m4/glab-http-shim.mjs` 由**真实 `GlabRunner` 子进程**（`glabBin = process.execPath`, `argsPrefix = [shimPath]`）调用，解析 `glab api` 的 `--method`、`--raw-field`、`--form file=@...`、`--input -`、`--paginate --output ndjson`、`--hostname` 参数，向本地 HTTP server 发真实 HTTP 请求并返回标准 JSON / NDJSON 输出。

- 选择本地 HTTP shim 而非直接调用系统 `/opt/homebrew/bin/glab` 的原因：实测本机 `glab 1.136.0` 在 macOS 非交互后台环境中存在 Keychain 读取挂起、强制 80/443 端口及向企业默认 host 发送 Snowplow 遥测的行为。使用 `GlabRunner` + 本地 HTTP shim 既保留了 `GlabRunner` 真实的子进程 spawn/stdin 写入/超时 SIGKILL/速率限制/NDJSON 流式解析/重试策略，又保证 **100% loopback HTTP、零外部网络包、零遥测**。
- shim 强制校验每次调用都带 `--hostname` 等于测试 host（缺失或不匹配以退出码 9 拒绝）。离线验收断言了 42+ 次子进程调用日志中 100% 携带正确 `--hostname`。

### 2.2 完整红 → 修复 push → 绿 → Draft MR 停止闭环

离线脚本实测断言通过（`run-offline.mjs` 输出 JSON 指标）：

| 验收点 | 实测结果 |
| --- | --- |
| 远端 MR 数量（含超时恢复 + 重复 upsert 后） | `1` |
| 首次创建 MR 的 POST 尝试次数（客户端超时但服务端已建时） | `1`（不重试 POST，自动查 open MR 后 PUT 更新） |
| `workstation-verify-report` marker 报告评论在 5 次连续更新后条数 | `1`（更新原 note，正文为第 5 版） |
| 报告 note POST 真实超时恢复（超时 kill 子进程后重查） | POST 尝试 `1` 次，最终 note `1` 条 |
| 截图上传 multipart 二进制 PNG magic bytes | `pngMagic = true`、`bodyContainsPngMagic = true`，字节数与原 PNG 完全一致（文件名含空格亦正常） |
| CI 第 1 轮结果（精确 `headSha = commit1`） | `ci_code_fail`，`failedJobIds` 非空，trace 中 `AssertionError: expected stock to equal 2` 被提取进失败摘要 |
| 旧 baseSha 的绿色 pipeline 干扰 | 不会误判 pass（服务端预置了 baseSha 的 `success` pipeline，客户端与服务端双重按 sha 过滤） |
| 自修后新 commit 与 push | writer 提交 `commit2 ≠ commit1`，经 `ls-remote` 快进检查后真实 `git push` 到本地 bare remote，分支 ref 与 `commit2` 一致 |
| CI 第 2 轮结果（精确 `headSha = commit2`） | `ci_green`，`pipelineSha === commit2`（经历 `running` 轮询后转 `success`），可选 `allow_failure: true` lint 失败不阻塞 |
| 终态 MR `state` / `draft` | `state === "opened"`，`draft === true`（停在 Draft MR 交人审） |
| 自动 merge 次数 | `0`（服务端 `mergeAttempts === 0`） |
| PolicyEngine 外部写审批 | `mr_write` 触发 `ask_user`，有审批钩子时放行（记录 2 次审批调用）；**无审批钩子独立实例被拒绝且 HTTP 0 请求** |

### 2.3 Daemon UDS 与 `workstation` CLI

- 通过 UDS RPC 调用 `mr.get`（返回新 `sha = commit2`）、`mr.listDiff`（返回符合 `ViewerModelSchema` 的 `diff` model，含 `src/stock.js`）、`mr.listPipelines`（仅返回新 head `commit2` 的 pipeline）。
- 真实子进程执行 `apps/workstation/dist/bin.js`：
  - `workstation mr view 1 --project group/proj --json` → exit 0，JSON `iid = 1`；
  - `workstation mr checks 1 --project group/proj --json` → exit 0，包含 `commit2` 且 `status = "success"`；
  - `workstation pack list --json` → exit 0，列出内建 `client-scheme` 与 `client-log` 包。
- `M4-DMN-01` 测试套件额外覆盖了 `workstation pack disable client-log` 后工具立即从 Agent 工具目录消失、`workstation pack enable client-log` 后恢复。

## 3. 隔离 Tern 插件验证（已自动执行部分）

离线脚本通过 `clients/tern-plugin/scripts/verify.mjs`（内部为每次运行创建隔离 `TERN_CONFIG_DIR`、`HOME` 并拷贝插件到临时目录）执行：

1. `--mode typecheck`：`luau-lsp` 对全部 Luau 文件类型检查通过（exit 0）。
2. `--unit tests/mr_spec.luau`：MR reducer（`selectedMrIid`、`selectedDiffFile`、`ciExpanded`、`findingActionMenuFor`）纯函数性、两个文件切换得到不同 native diff leaf token 且映射到正确 patch、outdated discussion/finding 只进列表不带行号跳转、4 类 Core intent（`open_native_review`、`adopt_finding`、`reply_mr_discussion` 需确认、`dismiss_finding`）全过。
3. `--unit tests/mr_window_spec.luau`：`buildRangeSource` 结构（`{kind:'range', oldest, newest}`）、pane 当前显示 worktree diff 或不同 repo 时 `annotateMrOnPane` 返回 `{applied:false, reason:'pane_mismatch'}` 且不调用 `cx.git:annotate`、noteId 与 findingId/discussionId 无碰撞双向映射、annotation click 反解 intent 全过。
4. `--unit test-e2e/m4/tern_mr_e2e_spec.luau`：从 MR range 批注叠加 → 点击 note 反解 finding/discussion → `adoptFinding` / `replyMrDiscussion`（确认前后）→ 模拟 Core 接收器落地 action 全链路串联。
5. `--scenario` 真实 Tern 场景：`palette "New Mission Control"` 打开 Mission Control 后点击第 5 个 tab，输出 `scenario OK` 且 stderr 无 `plugin failed to load` / `runtime error:`。

**保留的人工 GUI 体验确认（不冒充后台已做桌面点击）：** 如需肉眼确认 Tern 桌面 App 中 `nativeLeaves` 原生 diff leaf 渲染视觉效果与真实 Git Review 批注点击弹出动作，可在隔离 Tern 配置目录中启动 Tern 并加载 `clients/tern-plugin` 人工点检；后台自动化已验证 bundle 渲染布局、native token 绑定与批注/点击纯逻辑契约，未点击桌面 GUI。

## 4. 外部 GitLab 沙箱（人工显式授权运行）

脚本：`node test-e2e/m4/run-sandbox.mjs`。

### 双重确认与环境要求（缺一不可，否则退出码 2 拒绝）

必须同时设置：

```bash
export WORKSTATION_GITLAB_SANDBOX=1
export WORKSTATION_GITLAB_SANDBOX_HOST="<你的 GitLab 测试实例 hostname，不带 http://>"
export WORKSTATION_GITLAB_SANDBOX_NAMESPACE="<测试专用 group 路径，不能是 root/admin>"
```

并同时传入：

- `--execute-sandbox` CLI flag（与 `WORKSTATION_GITLAB_SANDBOX=1` 构成双重确认）；
- `--project "<namespace>/<测试项目名>"`（强制校验必须位于 `WORKSTATION_GITLAB_SANDBOX_NAMESPACE/` 前缀下）；
- `--repo-dir "<一次性专用本地 clone 路径>"`（必须含 `.git`，脚本只在这个一次性 clone 上创建并 push `workstation-sandbox/<run>` 分支，绝不使用你日常工作的主目录仓库）。

### 离线可预检守卫（零网络）

```bash
WORKSTATION_GITLAB_SANDBOX=1 \
WORKSTATION_GITLAB_SANDBOX_HOST="gitlab-sandbox.invalid" \
WORKSTATION_GITLAB_SANDBOX_NAMESPACE="workstation-test-sandbox-group" \
node test-e2e/m4/run-sandbox.mjs --dry-run-guards --execute-sandbox
```

该命令即使全部 env 与 flag 齐备也只做守卫自检，不发任何网络请求（离线脚本已实测通过并断言 `networkCallsMade: 0`）。

### 安全保证

- 分支名强制 `workstation-sandbox/` 前缀（`makeSandboxBranch` 代码内断言前缀）；
- 所有 API 请求经过 `createNoMergeTransport` 包装器：任何路径段为 `merge`、`auto_merge: true` 或 `state_event: "merge"` 的请求在触达底层 transport 之前直接抛 `SANDBOX_MERGE_FORBIDDEN`（离线已用 spy 验证 inner transport 0 次调用）；
- Push 走 `pushBranch` 的 `ls-remote` 快进核对，`allowForceWithLease: false` 硬编码禁用 force-with-lease 与 `--force`；
- 只创建/更新 Draft MR、写验证报告、上传指定截图并跟踪 CI，绝不 merge，结束后 MR 保持 open。

## 5. 40 任务 Eval v1 与手动运行付费模型

离线验证（已由后台执行并通过）：

```bash
node scripts/eval/suite-runner.mjs --manifest evals/v1 --dry-run   # 40/40 未解失败、40/40 参考解通过、schema 40/40
node scripts/eval/suite-runner.mjs --self-test                     # 14/14 检查全过（含精确 2/N False Done Rate、预算 abort）
```

真实模型跑分（**当前状态：`not_run`，未由后台执行**）需要显式终端授权：

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node scripts/eval/suite-runner.mjs \
  --manifest evals/v1 \
  --execute \
  --max-total-cost 30 \
  --agent-adapter /abs/path/to/your-agent-adapter.mjs \
  --runs-dir /tmp/workstation-eval-v1-live-run1

# 离线汇总报告（有真实 run 结果后）
node scripts/eval/suite-report.mjs --runs /tmp/workstation-eval-v1-live-run1 --out /tmp/eval-v1-report.html
```

- 预算超限时立即停止派发新任务并通过共享 `AbortSignal` 中止在跑任务（adapter 应将 `ctx.signal` 接到 agent/workflow cancel）。
- 只有 `--runs` 中有真实执行结果记录时，报告才会把 `scoreStatus` 标为实测；否则保持 `not_run`，绝不伪造分数。
