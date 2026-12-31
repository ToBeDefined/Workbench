# Workstation 实施执行手册（任务拆分、并行调度与集成规约）

> **【架构替代说明 · 2026-12-30】** 本计划属于历史演进记录。当前已改为直接以纯 Rust `workstation-server` + MyGo 原生桌面 App 实现（TS 旧代码已移除，`plan/` 历史任务 DAG 基线作为只读档案保留）。现行实施记录见 [`./rust-mygo-direct-replacement-plan.md`](./rust-mygo-direct-replacement-plan.md)，架构总纲见 [`../architecture/rust-server-mygo-native-architecture.md`](../architecture/rust-server-mygo-native-architecture.md)。

> **目标**：把“个人 AI 开发工作台”的架构方案拆成 **154 个可直接派发给人类或 coding agent 的任务卡**（含单/多仓/目录池/ftc-worktree 多策略统一工作区、并行互斥、数据生命周期治理与基于 `@stencil-hq/tern` 的 TSX 原生面板扩展），在机器强制的依赖与文件所有权约束下安全并行执行，最终推进到“发送一个任务 → 自我设计与分析 → 实现 → iOS/Android 模拟器验证与自修 → GitLab Draft MR + CI 绿”的低人工参与闭环。
> **计划数据日期**：2026-12-28。所有统计数字均来自 `scripts/plan/validate-and-render.mjs` 的真实输出，非人工估算。

---

## 0. 文档与文件地图（先看这里）

| 类别 | 文件位置 | 说明 / 使用方式 |
| --- | --- | --- |
| **机器可读唯一计划源（SSOT）** | `plan/meta.json`、`plan/tasks/M0.json` … `plan/tasks/M5.json` | **改任务只改这些 JSON**（增删任务、改依赖/文件/验收、改里程碑元数据）；不要手改生成的 `.md` |
| 校验 / 渲染 / 本地调度状态机 | `scripts/plan/validate-and-render.mjs` | 纯 Node ESM 零第三方依赖；`pnpm plan:self-test` / `plan:check` / `plan:render` / `plan:next` 或见 §2 命令全集 |
| **Backlog 调度汇总与关键路径**（生成） | [`schedule-summary.md`](./schedule-summary.md) | 每里程碑统计、全局关键路径 18 任务链、全局静态拓扑波次表、并行文件所有权审计结论 |
| **各里程碑细化任务卡**（生成） | `docs/plan/tasks/M0-foundation.md`、`M1-acp-context.md`、`M2-tern-policy.md`、`M3-mobile-workflow.md`、`M4-gitlab-delivery.md`、`M5-remote-runners.md` | 每张任务卡含：规模/优先级/测试层/波次、包、依赖、**文件所有权白名单**、目标范围、Non-goals、Interface 与不变量、实施步骤、测试要求、`verify` 命令、验收清单、L 任务 checkpoints |
| **接口与跨任务契约冻结**（手写） | [`contracts/interface-freeze.md`](./contracts/interface-freeze.md) | 包 exports 与分层规则、SQL 迁移负责人表、错误码全集、跨驱动不变量、路由/CLI 自动发现、Tern 插件沙箱契约、M5 Web/远程安全契约 |
| **本地验证与 Spike Runbook**（手写） | [`runbooks/local-verification-and-spikes.md`](./runbooks/local-verification-and-spikes.md) | 隔离 Tern daemon/插件测试精确命令与防假绿实测模板、baguette/TCC/模拟器安全规则、`glab 1.136` 参数速查、未验证项索引 |
| **数据管理、生命周期与备份恢复专篇**（手写） | [`../architecture/data-management-and-lifecycle.md`](../architecture/data-management-and-lifecycle.md) | 表级 SSOT/外键矩阵、artifact_links 统一引用收口与可逆 `.gc-trash` GC、连续前缀冷归档证明、磁盘高低水位、无停机快照与恢复租约净化 |
| **数据备份、恢复与抢救 Runbook**（手写） | [`runbooks/data-backup-and-recovery.md`](./runbooks/data-backup-and-recovery.md) | 今天即可执行的只读巡检与 `VACUUM INTO` 快照脚本、停机恢复与四步租约净化命令、恢复演练清单与损坏抢救流程 |
| **远程控制安全调研专篇**（手写） | [`../research/remote-security-and-control-research.md`](../research/remote-security-and-control-research.md) | RFC 9700/9449、NIST 800-207/800-63B-4、MCP Security Best Practices 原文精读；Ray/Ollama/MCP SDK/OpenClaw 6 个真实漏洞案例复盘；Paseo/T3 Code/Tern 源码安全机制对照；既有方案 14 项差距 G1–G14 |
| **远程控制安全架构定稿**（手写） | [`../architecture/remote-security-architecture.md`](../architecture/remote-security-architecture.md) | C1–C12 安全控制体系与全部冻结数值、Account/Principal 四层模型、漏洞边界 triage 表、STRIDE 与 12 攻击树、`005_remote.sql` 11 表容量治理、时序与四种安全部署矩阵 |
| **远程控制安全运维与应急 Runbook**（手写） | [`runbooks/remote-security-operations.md`](./runbooks/remote-security-operations.md) | 首次开启远程安全清单、四种部署配置、密钥/证书/Passkey 轮换 SOP、token/设备泄露与误开公网/Runner 失陷应急、已实测审计哈希链离线校验脚本与 curl 自测清单 |
| 总体架构设计 | [`../architecture/workstation-architecture.md`](../architecture/workstation-architecture.md) | 17 章总体架构（分层、ACP/omp 驱动、ContextFabric、Tern 零改集成、移动验证、GitLab、远程、技术栈） |
| **UI 技术栈与 TSP 原生界面设计** | [`../architecture/ui-stack-and-tsp.md`](../architecture/ui-stack-and-tsp.md) | 基于 Tern Rust UI 框架（`stencil-ui`/`stencil-gfx`/TSP/`ui.luau`/`WKWebView`）替代 Electron 的选型论证与界面矩阵 |
| Super-agent 与上下文调研 | [`../research/super-agent-and-context-sharing.md`](../research/super-agent-and-context-sharing.md) | 一手资料调研结论与来源 URL |
| **流程图与高保真界面设计稿（HTML）** | [`../design/index.html`](../design/index.html) | 离线双击可开：11 张可交互/可播放流程图（含 `remote-security-defense` 远程安全七层防线/认证管线图）+ 6 张用 Tern 原生 CSS 实现的交互设计稿（支持单/多仓切换与目录池并发申领演示）+ 154 任务实时路线图；`node scripts/design/validate-design.mjs` / `verify-html.mjs` 校验 |
| **预置并已实测的 SQL 核心 schema** | `packages/storage/migrations/001_core.sql` | 已在本机 Node 24 `node:sqlite` 跑通 28 张逻辑表、部分唯一索引、FTS5 列索引与删除触发器、外键与 8 个性能部分/普通索引（`audit-architecture.mjs` 实测 12 条 SQL `EXPLAIN QUERY PLAN` 零全表扫）；由 `M0-STO-01` 集成 |
| **预置并已实测的远程安全 SQL schema** | `packages/storage/migrations/005_remote.sql` | 预置 11 张远程安全/主体/会话/邀请/WebAuthn/归属/Runner/审计哈希链/分布式租约表，在 `001` 之上实测幂等、FK/integrity 通过、原子单次消费与 8 条清理查询零全表扫（001+005 合计 39 张逻辑表，`audit-architecture.mjs` 共验 24 条 `EXPLAIN`（含 006 与 RunService 热查询））；由 `M5-SEC-02` 集成账本与迁移测试 |
| **包层与依赖映射唯一数据源** | `plan/package-layers.json` | 39 个包/客户端目录 → npm 包名 / 层 / `allowedDependencies` 显式白名单（含 `testOnly` 标记），`M0-ENG-01` 的 `package-map.mjs` 据此生成规则，代码实现后由审计脚本扫描 `src` import |
| **架构一致性机器审计脚本** | `scripts/plan/audit-architecture.mjs` | 只读审计：包归属、`package.json`/exports 预声明覆盖与跨包子路径引用、层依赖无环、配置唯一命名、HTML 设计稿实现任务归属、Control specs 下游 `registry.ts` 归属、SQL `EXPLAIN` 零全表扫与主文档同步标记 |
| **预声明包 exports 契约清单** | `plan/package-exports-contract.json` | 从全量任务显式 `files` 提取的 37 个包、419 个公共子路径（含 `.tsx`，零包级 `/**` 所有权特例）；`M0-ENG-01` 的 `new-package.mjs` 据此一次预生成全部 `exports`，后续同包任务不改 `package.json` |
| **多仓工作区与 Tern 原生 UI 深化设计** | [`../architecture/workspace-and-tern-native-ui.md`](../architecture/workspace-and-tern-native-ui.md) | 专项定稿：基于 `@stencil-hq/tern` `1.0.6` TSX SDK 与 `tern-acpchat` 保真原生 UI；单仓 worktree / 多仓 WorkspaceSet / CoW 快照 / 原地锁等隔离 Adapter 与 ChangeSet 多 MR 聚合 CI 交付 |
| **目录池与多策略并行互斥专篇** | [`../architecture/directory-pool-and-parallel-mutex.md`](../architecture/directory-pool-and-parallel-mutex.md) | 针对 `FutuClient1..N` 多本地目录 + 壳仓 `ftc`/脚本拉子仓模式：Project 级多策略（新增 `directory-pool`、`ftc-worktree`）、槽位七状态机与默认不抢用户目录、四层互斥（SQLite 租约/宿主锁库/realpath 祖先重叠/进程与设备信号量）、CAS bundle+patch 备份与保缓存精准还原、`ftc` 原生语义护栏 |
| 本地执行状态文件 | `.plan-state.json`（已在 `.gitignore`） | `claim`/`complete` 等命令原子写入（tmp+rename，0600）；**不进 git、不随 worktree 共享**（主仓与所有 worktree 统一用环境变量指向同一个主仓绝对路径状态文件，见 §4.4） |

---

## 1. 全局拆解结果与真实统计

### 1.1 里程碑与工作量总览（摘自生成器实测结果）

| 里程碑 | 目标摘要 | 任务数 | S / M / L | 总权重 WU | 里程碑内本地波次数 | 里程碑内关键链 WU | P0 / P1 / P2 | 任务卡 |
| --- | --- | ---: | --- | ---: | ---: | ---: | --- | --- |
| **M0 · foundation** | 工程地基、SQLite 事件账本（含多仓 4 表 + 池/租约/备份 4 表，共 28 张逻辑表 + 8 个防全表扫性能索引）、纯 TaskKernel、omp RPC 最小闭环、单/多仓与池契约、多仓 worktree 编排与统一互斥 LeaseCoordinator、两个高风险 Spike | 31 | 2 / 24 / 5 | 70 | 10 | 25 | 28 / 3 / 0 | [`tasks/M0-foundation.md`](tasks/M0-foundation.md) |
| **M1 · acp-context** | 严格 ACP v1 Driver、ContextFabric Capsule/跨 harness 切换、ToolGateway、目录池 Broker（按需增量 bundle 备份/精准还原保缓存）与 `ftc`/脚本引导适配器、数据生命周期/Retention 双触发冷归档/一致性快照恢复净化与 `data.*` 管理接口 | 26 | 1 / 19 / 6 | 63 | 8 | 22 | 23 / 3 / 0 | [`tasks/M1-acp-context.md`](tasks/M1-acp-context.md) |
| **M2 · tern-policy** | 原版 Tern 原生 Facade 体验、Luau `ui.luau` + 官方 `@stencil-hq/tern` TSX TSP 双原生界面通道、A0–A4 策略与审批 | 21 | 1 / 17 / 3 | 47 | 7 | 20 | 17 / 4 / 0 | [`tasks/M2-tern-policy.md`](tasks/M2-tern-policy.md) |
| **M3 · mobile-workflow** | iOS/Android 模拟器池与三 UiDriver、完整 WorkflowExecutor、Rust 热路径 + CoW/reflink 与原地锁隔离兜底（统一走 resource_leases）、目录池/ftc-worktree 接入、`workstation pool` 管理面、池 TSX TSP 原生面板与 pool/data 路由汇总进 registry | 36 | 4 / 24 / 8 | 84 | 8 | 24 | 32 / 4 / 0 | [`tasks/M3-mobile-workflow.md`](tasks/M3-mobile-workflow.md) |
| **M4 · gitlab-delivery** | GitLab Draft MR + CI 绿自修交付、跨仓 ChangeSet 多 MR 联动聚合 CI、原生 diff 批注联动、CapabilityPack 扩展 | 19 | 0 / 15 / 4 | 46 | 7 | 20 | 13 / 6 / 0 | [`tasks/M4-gitlab-delivery.md`](tasks/M4-gitlab-delivery.md) |
| **M5 · remote-runners** | 独立 Runner 进程、配对鉴权/epoch/seq 同步、fencing/quarantine、跨机迁移、Web 远程审批与 C1–C12 安全体系（DPoP/WebAuthn/step-up、Account BOLA、哈希链审计、SSRF 守卫） | 21 | 1 / 18 / 2 | 45 | 11 | 24 | 15 / 6 / 0 | [`tasks/M5-remote-runners.md`](tasks/M5-remote-runners.md) |
| **合计** | — | **154** | **9 / 117 / 28** | **355 WU** | — | 全局关键路径 **53 WU** | — | — |

> **WU（Work Unit）说明**：`S = 1 WU`（约 0.5 个聚焦人日或 1 个短 agent 块）、`M = 2 WU`（约 1 个聚焦人日）、`L = 4 WU`（约 2 个聚焦人日且强制 ≥2 个 checkpoints 子交付点）。WU 衡量相对工作量与关键路径，不是日历承诺。单人纯串行日历量级约 `355 × 0.6~1` 人日（因 agent 杠杆与返工率浮动很大）；3–5 个 coding agent 动态并行时，墙钟瓶颈由**全局关键路径链 + 每波次集成质量门 + 模拟器/编译资源槽位**决定。

### 1.2 各里程碑内部波次宽度（`localLevel` 实测分布）
- M0（10 波）：`W0:1 W1:4 W2:3 W3:6 W4:5 W5:5 W6:3 W7:2 W8:1 W9:1`（里程碑内最大静态波宽 **6**）。
- M1（8 波）：`W0:8 W1:8 W2:5 W3:1 W4:1 W5:1 W6:1 W7:1`（最大静态波宽 **8**；后期收敛到 SessionService 集成链）。
- M2（7 波）：`W0:4 W1:4 W2:4 W3:4 W4:3 W5:1 W6:1`（最大静态波宽 **4**）。
- M3（8 波）：`W0:5 W1:7 W2:10 W3:6 W4:5 W5:1 W6:1 W7:1`（最大静态波宽 **10**；注意静态波宽是理论上限，`next` 动态派单并受并发上限与文件冲突抑制）。
- M4（7 波）：`W0:2 W1:6 W2:5 W3:2 W4:1 W5:2 W6:1`（最大静态波宽 **6**）。
- M5（11 波）：`W0:2 W1:3 W2:2 W3:3 W4:2 W5:2 W6:3 W7:1 W8:1 W9:1 W10:1`（最大静态波宽 **3**——因为远程链路存在强串行握手/桥接/调度/fencing 依赖，这是远程正确性优先的正常形态）。

### 1.3 全局关键路径（最短墙钟时间的瓶颈链）
共 **18 个任务、53 WU**（跨里程碑链，源数据见 `schedule-summary.md` §2）：

```text
M0-ENG-01 (M) → M0-CON-01 (S) → M0-CON-02 (M) → M0-STO-02 (L)
→ M1-CTX-01 (M) → M1-CTX-03 (L) → M1-CTX-04 (M) → M1-CTX-06 (M) → M1-ORC-01 (L)
→ M2-FAC-02 (M) → M2-FAC-03 (L) → M2-FAC-04 (L) → M2-FAC-05 (M) → M2-DMN-01 (M)
→ M3-DMN-01 (L) → M4-DMN-01 (L) → M4-E2E-01 (L) → M5-E2E-01 (L)
```

**调度含义**：
- `next` 已经按 `(priority 升序, 下游剩余关键路径 WU 降序, ID 字典序)` 排序，所以按 `next` 取任务会自然优先选关键路径上的任务。
- 当资源（coding agent 槽位、Mac CPU/`xcodebuild` 槽位、模拟器池、预算额度）紧张时，**优先保关键路径上的 P0 任务不被非关键任务挤占**。

---

## 2. 机器可读 Backlog 与本地调度状态机

### 2.1 为什么用 JSON 作为唯一计划源
- Markdown 任务卡方便人阅读和贴给 worker，但手工改 `.md` 会造成依赖图与实际不一致；因此生成器每次运行覆盖 `docs/plan/tasks/M*.md` 与 `docs/plan/schedule-summary.md`（文件首行带 `<!-- GENERATED ... DO NOT EDIT DIRECTLY -->`），并在 `--check` 模式下校验 git 中的生成文档是否与 JSON 完全同步、无残留旧文件。
- 机器可强制校验的规则（`analyzeBacklog` 实测全量 154 任务通过、耗时约 **0.1 秒**）：
  1. ID 唯一且匹配 `^M[0-5]-[A-Z][A-Z0-9]{2}-[0-9]{2}$`（流代码 3 位，如 `CON`、`E2E`、`SEC`），且前缀与所在 `milestone` 一致；`stream` 为小写 kebab-case。
  2. `size ∈ {S,M,L}`、`priority ∈ {P0,P1,P2}`、`gateKind` 在 `meta.gateKinds` 中；必填非空数组 `packages/interfaces/steps/tests/verify/acceptance`，`dependsOn` 可为空数组，`files` 非空。
  3. **禁止依赖晚里程碑任务**（如 M2 不能依赖 M3）；禁止自依赖、禁止重复依赖外的循环依赖（拓扑排序必须覆盖全部任务）。
  4. `size: "L"` 必须提供 ≥2 个 `checkpoints`；`gateKind: "real-model"` 必须提供 `costGuard`；`gateKind: "external-sandbox"` 必须提供 `externalGuard`。
  5. `files` 只允许仓库相对精确路径或 `目录/**` 后缀（目录前缀至少 2 段路径，防 `packages/**` 这种过宽占有）；禁绝对路径、`..`、部分 `*` glob；同任务 `files` 内不重复。
  6. `verify` 命令静态安全扫描：禁止 `sudo`、`pkill`/`killall`、根目录 `rm -rf`、不带 `=<ref>:<sha>` 的 `git push --force`、`git reset --hard`、`--no-verify`。
  7. **核心并行保障：任意两个在传递依赖闭包中互不相关（即可以并行执行）的任务，其 `files` 模式（精确文件或目录前缀）绝不能有交集**（两两 BigInt 位集祖先矩阵比对，154 任务也只需毫秒级）。若两个任务确实要改同一文件，必须建立显式 `dependsOn`（直接或间接）使它们**有序串行**。

### 2.2 命令全集（均在仓库根目录或指定 cwd 执行）
```bash
# 校验与文档生成
pnpm plan:self-test                       # = node scripts/plan/validate-and-render.mjs --self-test（验证器+状态机内存自测）
pnpm plan:render                          # 校验 DAG 并重写 docs/plan/tasks/*.md 与 schedule-summary.md
pnpm plan:check                           # 校验 DAG + 检查生成文档新鲜度（CI 必跑）

# 派单与状态流转（不写 git，写本地状态文件）
node scripts/plan/validate-and-render.mjs next [--limit 4]      # stdout 纯 JSON：当前可安全启动的任务列表
node scripts/plan/validate-and-render.mjs claim <ID> --by <workerId>
node scripts/plan/validate-and-render.mjs review <ID> [--note "说明"]   # 可选中间态：worker 提交复核时调用
node scripts/plan/validate-and-render.mjs complete <ID> [--commit <mergeSha>] [--note "摘要"]
node scripts/plan/validate-and-render.mjs block <ID> --note "阻塞原因"  # 必须带 --note
node scripts/plan/validate-and-render.mjs reopen <ID> [--note "原因"]   # 打回 todo；若有非 todo 下游会在 stderr 打印 WARN
node scripts/plan/validate-and-render.mjs status [--json]
```

### 2.3 状态迁移约束（脚本强制，已实测验证）
- 初始状态：所有任务 `todo`。状态枚举：`todo / in_progress / review / blocked / done`（`entryState` 缺省视为 `todo`）。
- `claim ID`：必须任务存在、当前状态为 `todo`、**所有直接 `dependsOn` 均为 `done`**、且**不与任何处于 `in_progress` 或 `review` 状态的任务共享重叠 `files`**（脚本 `listReadyTasks` 与 `transitionState` 均已把 `in_progress` 与 `review` 视为占用文件所有权——防止 worker 代码已写完进入复核、尚未合入时，新任务又改同一批文件导致合并冲突；`review` 重叠保护的单元自测已包含在 `--self-test` 中）。
- `complete ID`：允许从 `in_progress` 或 `review` 进入 `done`，记录 `completedAt`、可选 `commit` 与 `note`，保留最近 50 条 history。
- **推荐标准流转闭环**：`next` → `claim`（进入 `in_progress`）→ worker 在 worktree 完成实现与测试 → `review`（可选，表示代码已写完待集成复核；`listReadyTasks` 仍把它当作文件占用保护其他任务）→ **集成者合并进 `integration/<M>` 且质量门全绿后**才执行 `complete --commit <集成合并SHA>`。
  > **关键纪律**：不要在“代码还在 worker 分支、尚未合并过集成门”时执行 `complete`！因为 `complete` 会解锁下游依赖任务去 `claim`，而下游任务拉取的是集成分支代码。只有**已合入当前集成分支并跑过质量门**的依赖，对下游才真正可用。

### 2.4 多 worktree 共享同一状态文件（极易漏掉的一步）
- `.plan-state.json` 默认路径是**当前工作目录所在脚本推算出的 ROOT/.plan-state.json**（脚本用 `import.meta.url` 定位仓库根 `ROOT`，所以 `node /path/to/main/scripts/plan/validate-and-render.mjs` 读写的是**该脚本所在 checkout** 的 `.plan-state.json`）。
- 若 worker 在各自独立 git worktree（`../workstation-worktrees/<task>`）里运行自己 worktree 下的脚本副本，会读写各自的 `.plan-state.json` 导致**状态分裂**！
- **规约**：所有 `claim/complete/next/status` 调度操作**统一由主控集成者（编排者）在主 checkout 执行**，并显式 export 同一个绝对路径：
  ```bash
  export WORKSTATION_PLAN_STATE_FILE="/Users/tbd/Git/Other/Workbench/.plan-state.json"
  ```
  worker 子进程只负责写代码、跑 `verify`、commit 到 `task/<id>` 分支并返回报告，**worker 不执行 `complete`**（只有集成者验收合并后才执行 `complete`）。这条规则从机制上杜绝“worker 谎报完成解锁下游”和“多 worktree 状态各写一份”两类问题。

### 2.5 已实测的首批调度行为（用临时 `WORKSTATION_PLAN_STATE_FILE` 实测，未污染仓库）
- 初始 `next --limit 5`：**返回且仅返回 1 个任务 `M0-ENG-01`**（Monorepo 工具链、包脚手架生成器与分层依赖检查）——全 Backlog 唯一 `dependsOn: []` 的根任务。
- 未完成依赖直接 `claim M0-CON-01`：报错 `Error: M0-CON-01 dependencies not done: M0-ENG-01`，退出码 `1`。
- `claim M0-ENG-01` → `complete M0-ENG-01` 后，`next --limit 12` 实际解锁 4 个 P0 任务（与全局静态波次 W1 一致）：

| 顺序 | 任务 ID | 规模 / gateKind | 标题与默认 `verify` 安全性 | 并行注意 |
| ---: | --- | --- | --- | --- |
| 1 | `M0-CON-01` | S / `unit` | `@workstation/contracts` 脚手架与基础契约（vitest + tsc，纯离线） | 纯代码，最优先启动 |
| 2 | `M0-OMP-01` | M / `real-model` | omp 19.8.15 RPC 线级录制 Spike；默认 `verify` 是离线 `--check-fixtures` | 真实录制在 `steps` 中需 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 且脚本硬传 `--max-cost 0.5 --max-time 10m`，总成本硬上限 $2；建议由 1 个 agent 独占执行并确认花费可接受（或先跑 `--dry-run` 与 fixture 骨架） |
| 3 | `M0-MOB-01` | M / `sim-e2e` | baguette 后台权限与点击 Spike；默认 `verify` 已改为离线 `--self-test` + `--dry-run`（计划已修正） | 真实模拟器验证在 `steps` 中显式 `WORKSTATION_RUN_SIM_TESTS=1 ... --execute`；只创建/销毁自己的 `Workstation-Spike-*` UDID 并断言运行前设备集合 U0 与开关机状态完全不变，**绝不碰本机正在运行的 `iPhone 17 Pro Max`** |
| 4 | `M0-ENG-02` | S / `unit` | CI 工作流与本地质量门 `scripts/ci/run-local-gates.mjs` | 纯代码，适合与 `M0-CON-01` 同时并行 |

随后 `M0-CON-01` 完成后解锁 `M0-CON-02` / `M0-CON-03` 等 W2 任务。用 `next --limit 4` 动态拉取即可，不必死记波次表。

---

## 3. 执行拓扑策略：里程碑火车 + 受控契约先行

### 3.1 默认规则：里程碑火车推进（推荐）
虽然 `next` 按纯 DAG 解锁（所以全局静态波次表里 `M3-CON-01`、`M5-SEC-02` 等纯契约任务在第 4–5 波就满足依赖），**默认执行策略仍以里程碑为单位推进火车**：
- 每个里程碑对应一条长期集成分支 `integration/M<n>`（从上一里程碑验收通过的 commit/tag 切出；M0 从 `main`/初始基线切出）。
- **进入门禁**：必须满足 `plan/meta.json` 中该里程碑的 `entryGate`（上一里程碑退出门通过、`integration/M<n-1>` 质量门全绿、前置 Spike 结论已归档）。
- **退出门禁**：该里程碑全部 P0 任务 `done`（P1/P2 未完成的必须有明确延后理由并确认不影响 `exitDemo`），`integration/M<n>` 跑通 `exitDemo` 全链路 + `run-local-gates.mjs --with-integration` + `pnpm plan:check`，然后打 tag（如 `m0-exit`）或合入主线分支，作为下一里程碑基线。
- 这样做的好处：每个里程碑结束都有一个**真实可用、可演示的形态**（架构文档 §15 的“每一阶段都能真实使用”），跨里程碑 rebase 债务被限制在单里程碑内。

### 3.2 允许提前冻结的“纯契约白名单”
为减少后续任务并行返工，以下**只新增 `contracts/src/<domain>.ts` 与 `control/<domain>.ts`、不改 `registry.ts`、不改既有实现代码**的纯契约任务，允许在上一里程碑中后期提前启动并合入当前集成分支（它们已全部通过文件零重叠校验）：
- `M3-CON-01`（`control/verify.ts`，只依赖 `M0-CON-02/03/04`）
- `M4-CON-01`（`forge.ts`/`viewer.ts`/`capability.ts` 与 `control/forge.ts`，只依赖 `M0-CON-02/03/04`）
- `M5-SEC-02`（`control/remote.ts` 与 `005_remote.sql`，只依赖 `M0-CON-04`、`M0-STO-02`；注意 SQL 文件序号 5 排在 002/003/004 之后，迁移器按数字排序执行，即使 005 先合入，`runMigrations` 在后续 002/003/004 加入时仍按版本号 2→3→4→5 升序补齐未应用迁移——**前提：迁移器不得假设“版本号必须连续无空洞才能继续”或“已存在 version=5 就跳过 version<5”！**）

> **重要契约检查（给 `M0-STO-01` 的提醒）**：迁移器 `runMigrations` 的正确语义必须是：**扫描全部 `*.sql` 按数字版本排序，逐个检查该 `version` 是否已在 `schema_migrations` 中，未应用则执行，已应用则校验 checksum 一致**——绝不能用 `MAX(applied_version)` 当作高水位线跳过小于它的未应用版本！若 `M5-SEC-02` 提前合入 `005` 后 `003`/`004` 才加入，按 `MAX` 高水位线写法会漏跑 `003`/`004`。在 `interface-freeze.md` §2 和 `M0-STO-01` 测试里必须有一条“高版本已应用后插入较低未应用版本仍能按序补齐”的测试（若采用严格里程碑火车不提前合入 `005`，则默认不会遇到空洞；上述白名单若启用 `005` 提前合入，就必须确认迁移器支持非连续空洞补齐——**最稳妥的默认做法是：契约代码可提前冻结，带新序号 SQL 迁移文件的 `M5-SEC-02` 仍留在 M5 阶段再合入**，避免跨里程碑迁移空洞）。
  - 因此**最终收敛建议（写死）**：白名单只包含**纯 TS 契约**的 `M3-CON-01` 与 `M4-CON-01`（不含 SQL）；`M5-SEC-02` 含 `005_remote.sql` 且 `M5-SEC-02` 只是 M5 内部 Wave 0，不需要提前跨里程碑跑，让它在 M5 正常跑即可。同时 `runMigrations` 依然按“逐文件查 `schema_migrations`”正确实现（本来就该这么写，最健壮）。

---

## 4. Git Worktree、分支、提交与合并 SOP

### 4.1 目录与分支命名
- 主 checkout：`/Users/tbd/Git/Other/Workbench`（保持干净，作为集成与调度操作的控制台）。
- 集成分支：`integration/M0` … `integration/M5`（每个里程碑一条，按序接力）。
- 每个任务一个独立 worktree 与短生命周期分支：
  - 分支名：`task/<id小写>`，如 `task/m0-eng-01`（与 `next` 输出里的 `branchHint` 一致！）。
  - worktree 路径放在**主仓库同级外部目录**，避免被 vitest/oxlint/tsc 扫描进本仓库工作区：`/Users/tbd/Git/Other/workstation-worktrees/<id小写>`（`git worktree add /Users/tbd/Git/Other/workstation-worktrees/m0-eng-01 -b task/m0-eng-01 integration/M0`）。
  - 注意：worktree 之间 `node_modules` 默认不共享（pnpm 各 worktree 需各自 `pnpm install` 建硬链接到 pnpm store，速度很快；或在同一 worktree 内复用）。

### 4.2 Worker 提交纪律（严禁污染 commit）
- **只 `git add` 任务卡 `files` 中明确列出的路径**（`目录/**` 就 `git add 该目录/`），**严禁 `git add -A` 或 `git add .`**！
  - 这样能自动避免把 `pnpm-lock.yaml`（若本地跑 `pnpm install` 更新了它但未列入 `files`）、编译产物 `dist/`、`*.tsbuildinfo`、临时日志、生成的 `tern.d.luau` 误提交进任务分支。
- **L 任务按 checkpoints 分步提交**：每完成一个 checkpoint 就在任务分支做一次本地 commit（commit message 形如 `feat(<id>): checkpoint 1 - ...`）并运行该 checkpoint 相关测试；全部 checkpoint 完成后跑任务完整 `verify` 再交付集成。注意这是**本地任务分支内提交**；只有用户明确要求时才推远端或合并到外部主线——在本工作台自身开发中，把改动合入本地 `integration/M<n>` 集成分支属于本计划的标准执行环节（执行 M0 前先与用户确认是否授权自动本地 merge 到 `integration/*`，默认集成者在合并前向用户汇报）。
- 提交信息规范：`<type>(<TASK-ID小写>): <摘要>`，例如 `feat(m0-con-01): scaffold contracts primitives and error codes`；遵循 Conventional Commits，不绕过 git hooks（禁 `--no-verify`）。

### 4.3 `pnpm-lock.yaml` 串行再生规则（解决并行加依赖必冲突的问题）
- `pnpm-lock.yaml` 刻意**不放进任何任务的 `files`**（放进 `files` 会导致所有加依赖的任务互相文件冲突而被迫串行，严重拖慢并行）。
- 规则：
  1. 只有任务 `files` 里包含某个 `package.json` 时，该任务才允许修改依赖声明。
  2. Worker 在 worktree 内本地开发测试时可以运行 `pnpm install`（会改本地 `pnpm-lock.yaml` 以安装新包），但**commit 时不 `git add pnpm-lock.yaml`**（除非任务 `files` 明确列出它——本计划没有任务列出）。
  3. 集成者每合并完一个或一批改动过 `package.json` 的任务到 `integration/M<n>` 后，**在集成分支上串行执行**：
     ```bash
     pnpm install --lockfile-only     # 根据合并后的各 package.json 确定性更新根 lockfile
     git add pnpm-lock.yaml && git commit -m "chore(deps): refresh lockfile after merging <task-ids>"
     pnpm install --frozen-lockfile   # 验证 lockfile 与所有 package.json 一致且可干净安装
     ```
  4. 集成者跑该任务 `verify` 时，若任务 `verify` 含 `pnpm install --frozen-lockfile`（如 `M3-DMN-01`、`M4-DMN-01`、`M5-DMN-01`），因为集成者已在上一步更新了 lockfile，`--frozen-lockfile` 会自然通过。

### 4.4 集成者（Integrator）标准合并流程
对每个进入 `review` 或报告完成的任务 `<ID>`：
1. **文件越界机器检查**（在任务 worktree 或集成分支上比对 `<merge-base>`..`task/<id小写>` 的变更文件清单）：
   ```bash
   BASE=$(git merge-base integration/M0 task/m0-eng-01)
   git diff --name-only "$BASE" task/m0-eng-01
   ```
   用一小段 Node 脚本把输出路径与任务卡 `files`（支持精确匹配或 `<dir>/**` 前缀匹配）比对，**任何越界文件立即打回 worker 整改（或撤出越界文件），绝不手工“顺手帮忙改别人的文件”合并进去**（那样会破坏下一个并行任务的无冲突保证）。
2. **代码与测试质量 review**：确认没有删除/弱化原有测试断言、没有加 `|| true`、没有跳过类型检查（`as any` 泛滥/`@ts-ignore` 无说明）、没有违反 `interface-freeze.md` 分层与迁移纪律。
3. **合并到集成分支**：在**主 checkout** 切到 `integration/M<n>`（确认主 checkout 工作区干净），执行 `git merge --no-ff task/<id小写>`。如出现冲突：
   - 只要双方严格遵守了 `files` 白名单和公共契约，**源码文件不应冲突**（除 `package.json` 若被同包两任务改动——校验器已禁止并行改同一 `package.json`，所以正常为 0）；
   - 若仍发生冲突，说明有任务越界改了未声明文件或改了共享配置，定位责任人修正任务分支后重试，不要在合并提交里悄悄重写契约。
4. **锁文件再生与质量门**：按 §4.3 刷新 lockfile（若有 `package.json` 变更）→ 运行本地质量门脚本（M0-ENG-02 建成后：`node scripts/ci/run-local-gates.mjs --with-integration`；M0-ENG-02 之前先手动跑该任务 `verify` + 受影响包的 vitest）→ `pnpm plan:check`（确认 JSON 与生成文档一致；若本任务没改 `plan/` JSON 则保持新鲜）。
5. **更新调度状态**：在主 checkout 用统一 `WORKSTATION_PLAN_STATE_FILE` 执行 `node scripts/plan/validate-and-render.mjs complete <ID> --commit <mergeCommitSha> --note "merged into integration/M<n>"`。
6. **清理任务 worktree**：确认分支已合入后 `git worktree remove /Users/tbd/Git/Other/workstation-worktrees/<id小写>`（不 `--force`，有未提交改动说明有遗漏先检查），保留分支引用作历史或按团队习惯 `git branch -d` 安全删除（已合并才删得掉）。

---

## 5. 并行安全架构纪律（为什么拆得细却不会互相踩）

校验器只保证“声明的文件不重叠”；要让它在现实中真正成立，必须配合以下 5 条架构纪律（均已落到 `interface-freeze.md` 和对应任务卡）：

### 5.1 结构化 Port 注入（DIP），不提前硬连未合入的兄弟包
- 反例：`workflow` 包任务直接 `import { DeviceBroker } from '@workstation/devices'` 并在自己 `package.json` 声明依赖，而 `@workstation/devices` 由另一个并行 agent 正在实现、API 还在变——结果编译天天挂。
- 正例：`M3-WFL-*` / `M3-WFE-*` 在自己的 `ports.ts`（如 `M4-CIW-01` 的 `gitlab-ports.ts`）声明自己需要的**最小结构化接口**（`DeviceLeasePort`、`ForgeDeliveryPort`、`EvidenceSink` 等），纯函数/类通过构造函数接收接口实例并用内存 fake 完成单测。
- 到了该里程碑 **`DMN-01` 任务**（唯一拥有 `apps/workstationd/src/composition.ts` 与 `package.json` 写权限的任务），在组合根里 `new`/`import` 两边的真实实现并完成 `workflowPorts` / `mobilePorts` / `gitlabDeliveryPort` 适配器装配（如 `M3-DMN-01` 专门建有 `src/adapters/workflow-ports.ts`、`src/adapters/mobile-ports.ts`）。
- `packages/contracts` 只放跨模块共享的数据契约（Zod schema + TS type）和 `AgentDriver`/`ControlMethodSpec` 等纯 Interface，不放具体 IO 实现；`contracts` 零内部包依赖。

### 5.2 包 `package.json` 单所有者 + 全量子路径 exports 预声明
- 普通并行特性任务**绝不改 `package.json`**；只有脚手架任务、对它有明确 `files` 所有权的 `DMN` 链任务（仅追加 `dependencies` 不动 `exports`）以及 `M5-PRO-01`（给 `protocol` 加 `ws`）、`M5-WAP-01`（独占创建 `packages/web-remote/package.json`，声明锁版的 `jose@6.3.1` 与 `@simplewebauthn/server@14.2.1` 并预生成全部 8 个 `exports`）能碰它。M5 远程安全加严还引入 `M5-SEC-03`（实现 DPoP/WebAuthn/step-up/SSRF 守卫 6 个文件），通过 `M5-WAP-01` 预声明的 `authVerifierPort`/`securityOps`/`resourceAcl` 接口解耦，最后由 `M5-DMN-01` 在 `remote-composition.ts` 组合注入（`M5-DMN-01` 已显式 `dependsOn` `M5-SEC-03`）。
- `plan/package-exports-contract.json` 预置了从全量任务 `files` 提取的全部公共子路径（37 个包、419 个子路径，含 `.tsx`）。`M0-ENG-01` 的 `new-package.mjs` 创建包时一次性写入这些显式 `exports`（无通配），因此**后续里程碑才实现的文件（如 `control/gates.ts`、`wss-server.ts`）在 scaffold 完成当天就已具备合法公共子路径 exports**，后续同包任务只创建源文件即可被跨包 import，永不改 `package.json`。
- 配套 `source` 解析：`tsconfig.base.json` 配 `customConditions: ['source']`、根 `vitest.config.ts` 配 `resolve.conditions: ['source']`（`M0-ENG-01` 建立），确保 tsc/vitest 直接解析 `./src/*.ts` 而不要求预先 `tsc` 出 `dist/`；同包内相对 import 统一写 `.js` 后缀（NodeNext ESM）。不建巨型 `index.ts` barrel。
- `packages/protocol/package.json` 在 M5 要加 `ws` 依赖：唯一放在 `M5-PRO-01`，其余 M5 协议任务全部显式不改它（任务卡 `acceptance` 里也写了这条约束）。

### 5.3 守护进程路由、CLI 命令、Capability 注册全部走“目录自动发现 + 模块自注册”
- **HTTP/UDS RPC 路由**：`workstationd/src/router-loader.ts`（`M0-DMN-01`）自动按文件名排序扫描 `src/routes/*.ts` 调 `register(router, ctx)`。各功能 `DMN` 新增自己的 `routes/session.ts`、`routes/gates.ts`、`routes/verify.ts`、`routes/forge.ts`、`routes/remote.ts`，互不编辑同一文件，也不改 `main.ts`/`bin.ts`。
- **CLI 子命令**：`workstation` 的 `bin.ts`（`M0-CLI-01`）自动扫描 `src/commands/*.ts` 的 `command` 导出。后续 `thread.ts`、`context.ts`、`project.ts`、`verify.ts`、`workflow.ts`、`mr.ts`、`pack.ts`、`tern-setup.ts`、`remote.ts`、`runner.ts` 各自独立成文件，只有各 `DMN` 在自己里程碑添加对应文件，**没有任何并行任务去改 `bin.ts` 命令表**（注意 `M3-DMN-01` 一次加了 `project/verify/workflow` 三个文件、`M4-DMN-01` 加了 `mr/pack` 两个文件——它们是单任务内顺序写的，不与别人并行改同一文件）。
- **Forge Provider / Capability Pack / UiDriver**：注册表对象通过组合根显式装配（`DMN`），Provider 类放独立新文件实现统一 Interface。

### 5.4 `control/registry.ts` 与 `composition.ts` 严格串行接力
- `packages/contracts/src/control/registry.ts` 和 `apps/workstationd/src/composition.ts` 天然是高争用文件，因此校验器强制它们只被 **`M0-CON-04` → `M0-DMN-01` → `M1-DMN-01` → `M2-DMN-01` → `M3-DMN-01` → `M4-DMN-01` → `M5-DMN-01`** 这条**严格有传递依赖顺序的 `DMN` 链**触碰。
- 每个 `DMN` 只把**自己里程碑已经 `done` 的模块**（`dependsOn` 显式列出该里程碑全部需要接线的模块 ID）接进组合根与 registry；不做跨里程碑超前接线（例如 `M3-DMN-01` 不接 M4 的 GitLab）。

### 5.5 Tern 插件：单 `mission` block + 预声明 `modules` 白名单 stub + 三 VM 分层
- `plugin.toml` 只声明一个 `mission` block 和 `[ui.main]`，多视图切换通过 model 里的 `activeTab` 在 `ui.luau` 内切 view，不在 `plugin.toml` 里新增多个 block 抢清单。
- **`plugin.toml` 只归 `M2-PLG-01` 修改**（全 Backlog 唯一），并且我们已实测 Tern 1.0.6 的两条硬规则：① `[[blocks]]` 必须有 `title` 且顶层必须有 `schema = 1`；② `ui.luau` 内 `require('<stem>')` 的模块必须在 `[ui.main].modules` 白名单中且**文件必须真实存在**。
- 因此 `M2-PLG-01` 一次性创建并预声明全部 **9 个未来会被 `ui.luau` 加载的模块 stub 文件**（PLG-02 的 6 个 + M4-VWR-02 的 3 个）。后续 `M2-PLG-02` 与 `M4-VWR-02` 因为都 `dependsOn: M2-PLG-01`（有序），只覆盖自己名下的那 3–6 个 stub 文件，**完全不改 `plugin.toml`，也互不修改对方文件**。
- host/window 侧辅助模块（如 `src/host-store.luau`、`src/window-bridge.luau`、`window/*.luau`）使用 `require('./相对路径')`，不走 `ui.luau` 的 `modules` 白名单，所以 host/window 模块扩展天然无需动 manifest。
- `host.luau`/`ui.luau`（M2 归 `M2-PLG-04`）、`window.luau`（M2 归 `M2-PLG-05`）、以及 M4 把 MR tab 接入 `mission` 的接线（归 `M4-DMN-01`）严格有序接力（`M4-DMN-01` 依赖 `M2-PLG-04/05` 与 `M4-VWR-02`）。

---

## 6. 并行资源配额与本机环境保护

### 6.1 并行度建议（不要把静态最大波宽 21 当成同时开 21 个 agent）
- **Coding Agent 并发上限**：默认同时 **3–6 个** worker（按本机 CPU/内存与模型速率调整；3–4 个是最稳的起点）。用 `next --limit <剩余空位>` 拉取时，`listReadyTasks` 已经会自动排除与 `in_progress`/`review` 任务 `files` 重叠的任务，但编排者也要控制总并发数。
- **重型编译全局信号量**：`xcodebuild` 同时编译数限制为 **1–2**（iOS 模拟器构建极吃 CPU 与磁盘 IO，多个 xcodebuild 并发会互相拖慢并触发模拟器超时）；Rust `cargo build` 大编译同时 **1** 个（M3 Rust sidecar 任务注意错峰）；pnpm install 多个 worktree 同时跑可行，但注意磁盘空间。
- **模拟器资源上限**：同时 boot 的工作台自有模拟器 **≤ 3 台**（每台 iOS 模拟器约占用数 GB 内存）；只使用 `WS-`/`ws_` 池内设备；M0-MOB-01 Spike 运行时占 1 个模拟器名额。
- **真实模型 / 外部写入并发限制**：
  - `real-model` 任务全局限时与累计预算账本控制（如 M0-OMP-01 单场景 `--max-cost 0.5`、累计 >$2 立即停止）；同一时刻最多 **1 个** unreviewed 的真模型 Spike 在跑，避免多个 agent 同时跑 spike 叠加花费。
  - `external-sandbox`（GitLab 沙箱）只允许操作用户指定的测试 group/project 下 `workstation-sandbox/` 或 `workstation/<task>-*` 分支，**绝不 push 到非测试目标仓库默认分支、绝不自动 merge**。
- **合并串行化**：worker 并行写代码，但**合并到 `integration/M<n>` 和跑集成质量门必须串行**（由唯一集成者执行），避免两个 merge 交错导致集成分支中间态不过测试却被当成基线。

### 6.2 本机环境安全红线（每个 worker prompt 里都必须带）
1. 所有 Core/daemon/Runner 数据目录、SQLite、日志、socket 一律放测试临时目录（`fs.mkdtempSync(path.join(os.tmpdir(), 'workstation-test-'))`），`finally` 中清理自己创建的文件；清理目录时**校验路径前缀确实在 `os.tmpdir()` 下且带测试前缀**，防止空变量导致 `rm -rf /`。
2. 不读写 `~/Library/Application Support/Tern`（真实 Tern 配置/状态/daemon）、不连接默认 Tern daemon socket；隔离 Tern 测试必须 export `TERN_CONFIG_DIR` 与 `TERN_DAEMON_SOCKET` 指向临时目录，并按 runbook §2 停止自己启动的隔离 daemon。
3. 不触碰用户真实 `~/.omp` session 目录（omp 测试用临时 `--session-dir` / 独立临时 cwd 与 HOME/XDG 隔离环境变量）；`M0-OMP-01` 使用独立临时 session-dir 避免污染用户会话列表。
4. 不修改三个只读参考仓库 `/Users/tbd/Git/Other/{tern,paseo,t3code}`（它们只是阅读源码证据用；Workench 自己的代码都在 `/Users/tbd/Git/Other/Workbench` 内开发）。
5. 密钥与 token：测试只用假 token（如 `sk-test-fake-...`）或显式测试环境变量；不在日志、`models.yml`、`.git/config`、plist EnvironmentVariables、URL query 中落真实 token；git fetch 认证用 `http.extraHeader` 临时 `-c` 或临时 0700 `GIT_ASKPASS`（用后删）。

---

## 7. 测试分层与质量门禁策略

### 7.1 八种 `gateKind` 矩阵（`plan/meta.json` 定义 + 本手册执行细则）

| `gateKind` | 含义与允许副作用 | 默认何时跑 | 开启条件 / 硬门禁 |
| --- | --- | --- | --- |
| `unit` | 纯单元/属性测试：无网络、无模型、无模拟器、无外部进程副作用（临时内存/纯函数） | **每次提交 + PR + 本地质量门必跑** | 默认开启；必须毫秒/秒级完成，禁止 `sleep` 真等超过 50ms（用注入 `Clock`） |
| `contract` | 契约与录制回放：fake driver、录制的 NDJSON/TSP/ACP 帧 fixture、Zod schema round-trip | **每次提交 + PR 必跑** | 默认开启；fixture 必须脱敏 |
| `integration` | 本机集成：临时目录、真实 `node:sqlite`、临时 git 仓库、loopback `127.0.0.1:0` 或临时 UDS socket、fake CLI 子进程 | **合并进集成分支前必跑**（`run-local-gates --with-integration`） | 默认开启；离线、无外网访问、端口用 `0` 让 OS 分配 |
| `local-e2e` | 本机端到端：真实 `workstationd` / `workstation` / omp RPC 协议进程（可用脚本化 fake agent 代替模型），不调用付费模型 | **里程碑内 PR/集成后定期跑**（不进秒级 pre-commit） | 默认离线可跑；测试结束校验无残留子进程 |
| `sim-e2e` | 模拟器端到端：只操作本任务创建且 `ownedByWorkstation` 的 `WS-*`/`ws_*` 设备 | **不进默认 PR job**；专用 Mac Runner 或开发者显式执行 | 显式 `WORKSTATION_RUN_SIM_TESTS=1`；默认 `verify` 必须为离线 fixture/safety 自检（如 `M3-E2E-01`、`M0-MOB-01` 的离线 `verify`） |
| `real-model` | 真实模型调用 | **绝不进默认 CI/verify** | 显式 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` + 任务 `costGuard`（硬 `--max-cost`、累计预算熔断、超时硬杀）；脚本无 env 时只允许 `--dry-run` / `--check-fixtures` |
| `external-sandbox` | 外部沙箱服务（专用 GitLab 测试项目） | **绝不进默认 CI/verify** | 任务 `externalGuard` + 显式 env（如 `WORKSTATION_GITLAB_SANDBOX=1`）+ `--execute-sandbox` flag 双重确认；强制测试 namespace 与分支前缀、代码级禁用 merge |
| `manual-ux` | 人工体验验收（真实窗口交互、手感、视觉核对） | 里程碑退出评审时 | 任务卡给出可勾选步骤、预期画面/日志与截图证据保存位置；agent 先用 headless/自动手段预检再请人确认 |

### 7.2 测试编写质量要求（所有任务通用）
1. **先失败后通过（推荐 TDD）**：能先写测试的模块先写失败测试再实现，报告中简述红灯证据；修 bug 任务必须先写复现测试。
2. **测试不测假对象自证**：Mock 外部边界（模型进程、HTTP 上游、git 远端、simctl），但**被测模块内部的业务逻辑、SQL、状态机、文件系统读写要用真实实现**（SQLite 用真实 `node:sqlite` 临时文件库，git 用真实 `git init` 临时仓库，HTTP 用真实 loopback `node:http` server）。
3. **时间相关逻辑注入 `Clock`**：退避、超时、租约 TTL、checkpoint 过期、Token bucket 窗口全部传 `now`/`Clock` 或 fake timer，禁止测试里 `setTimeout` 真等 5 秒。
4. **并发测试要有确定性同步点**：测“50 并发只执行一次”用 barrier/deferred Promise 精确控制交错时序，不靠 `sleep(random)` 碰运气。
5. **异步清理零泄漏**：测试 `afterEach`/`finally` 关闭打开的 server、socket、watcher、子进程与 SQLite 句柄；E2E 结束时 `ps` 断言本脚本 spawn 的 PID 集合无存活残留。
6. **验收不可自我放水**：worker 禁止为了让 `verify` 变绿而删除/注释测试、放宽 Zod schema 为 `any`、跳过 anti-cheat 规则或修改 `plan/tasks/*.json` 的验收标准。确需修改计划 JSON（如拆卡不合理）必须由**主控集成者**统一修改并重新 render 全量校验。

---

## 8. Dogfooding 爬坡路线（工作台自己开发自己）

`plan/meta.json` 为每个里程碑定义了 `dogfoodStage`（自举使用阶段）。展开成实操规则：

| 阶段 | 我们用什么来开发这个阶段的任务 | 实操做法与边界 |
| --- | --- | --- |
| **M0 前期–中期** | 人工 + 交互式 coding agent（如 omp / Kimi Code）直接在独立 git worktree 实现 | 主要靠本节 §9 的派单 SOP：人工/主控 agent 用 `next` 选任务、复制任务卡段落 + 契约小节给 worker，人工审 diff 后合入 `integration/M0`。此阶段 `workstationd` 本身还不稳定，不让它驱动关键路径任务 |
| **M0 后期–M1 初** | `workstation` CLI + `workstationd` 已具备最小闭环（`M0-DMN-01` 合入后）：用 `workstation task run` 在隔离 worktree 跑小范围 S/M 任务 | 先挑**纯函数/纯 TS、单测完备、文件 1–4 个**的 `unit` 任务做 dogfood（如 M1 的纯视图/工具函数/策略规则）。每次仍由集成者跑全套质量门复核，观察 omp RPC driver 在真实任务中的 steer/中断/超时行为并回填测试 fixture |
| **M1（SessionService + ContextFabric 可用后）** | 用 `SessionService` + `Capsule` 派跨 harness 子任务（例如 omp 做需求分析/拆解 → ACP Claude 或 Codex 做独立模块实现） | 派 `M2` 中互不重叠的纯 TS 包任务（Policy 规则纯函数、Facade 纯映射函数、测试工具）。Capsule 携带：任务卡 `scope/interfaces/tests`、契约冻结相关节、代码 `treeHash` 与目标验收标准。利用 `delivery` 对账验证跨 harness handoff 不重发 |
| **M2（Tern Facade + Mission Control + A0–A4 Policy 可用后）** | **日常主力开发搬进 Tern 原生界面**：通过 `tern acp workstation-omp`（原生聊天 + Facade）驱动 M3 的独立模块任务（UiDriver Adapter、device pool、Rust sidecar 包装、workflow 纯函数） | 在 Mission Control 面板看进度、处理 Gate 审批；在原生 diff 上查看改动；用 A4/A3 以下档位测试策略审批拦截率。此时开始统计**人工干预次数/任务**指标（评估是否真在降低人工成本） |
| **M3（iOS/Android 模拟器工作流闭环后）** | 用 Workstation 自己的端到端移动工作流实现 M4 中适合的功能模块与测试（domain packs、ViewerModel 映射模块、Capability 描述） | 让工作台自己做“实现 → xcodebuild/Gradle → 自建模拟器 → baguette 验证 → 失败自修”闭环，产出真实移动证据包；这类真实 dogfood 案例同时作为 M3/M4 `eval` 数据 |
| **M4–M5** | M4 工具链自动为任务分支 push 并创建 GitLab Draft MR（带验证截图与报告）+ M5 远程 Runner 分担可并行纯计算/测试任务 | 自动开 Draft MR 跑 CI、CI 红自修（≤3 轮），**仍人工点击 merge**（严格守住不自动 merge 边界）；M5 完整形态跑通后把多 Runner 与 quarantine 用于自身并行测试池 |

---

## 9. Worker Agent 派单 SOP 与可复制 Prompt 模板

### 9.1 给 worker 什么上下文（控制 token 预算，别塞 340KB 全文）
每次给 worker 的上下文包 = **4 样东西**（总量通常 5–15KB，非常聚焦）：
1. **该任务的完整任务卡段落**：从 `docs/plan/tasks/<M>-<slug>.md` 里截取 `### [<ID>]` 到下一个 `### [` 之间的全文（或把 `plan/tasks/<M>.json` 中该任务对象格式化给它——二者同源，Markdown 卡片更适合直接读）。告诉 worker 也可以自己用命令只读提取该段。
2. **`docs/plan/contracts/interface-freeze.md` 的相关小节**（如做 storage 给 §2+§3，做 Tern 插件给 §7，做驱动给 §3+§4，做 M5 Web 给 §8；全局 `package.json`/分层规则 §1 永远附上链接让其按需阅读）。
3. **架构文档对应章节的精确链接**（只写章节标题/锚点，如“见 `docs/architecture/workstation-architecture.md` §5.3 与 §6.1”或“见 `docs/architecture/ui-stack-and-tsp.md` §2.1 与 §5”），让它**需要时自己 Read 对应区间**，而不是默认把 340KB 全文塞进上下文。
4. **runbook 相关小节**（涉及 Tern 插件、模拟器、glab 的任务必附 `docs/plan/runbooks/local-verification-and-spikes.md` 对应节路径——里面有实测踩坑结论，能省掉大量试错）。

### 9.2 执行前集成者准备命令（主 checkout 执行）
```bash
export WORKSTATION_PLAN_STATE_FILE="/Users/tbd/Git/Other/Workbench/.plan-state.json"
node scripts/plan/validate-and-render.mjs next --limit 6
node scripts/plan/validate-and-render.mjs claim M0-CON-01 --by worker-1

# 建集成分支（首次 M0 时）：git switch -c integration/M0
git worktree add /Users/tbd/Git/Other/workstation-worktrees/m0-con-01 -b task/m0-con-01 integration/M0
# 在新 worktree 里安装依赖（若 M0-ENG-01 已合入且有 package.json）：
cd /Users/tbd/Git/Other/workstation-worktrees/m0-con-01 && pnpm install
```

### 9.3 可直接复制的 Worker Prompt 模板
把 `<...>` 占位替换后发给独立 worktree 里的 coding agent（明确要求 cwd 为 `/Users/tbd/Git/Other/workstation-worktrees/<id小写>`）：

````markdown
你是 Workstation 项目的一名并行实现工程师（Worker Agent）。你的工作目录是：
`/Users/tbd/Git/Other/workstation-worktrees/<id小写>`（git 分支 `task/<id小写>`，基于集成分支 `integration/<M>`）。

# 你的唯一任务
完成任务 `<TASK_ID>`：<任务标题>。
任务完整任务卡（来自生成的任务卡文件，不要改该文件）：
---BEGIN TASK CARD---
<从 docs/plan/tasks/<M>-<slug>.md 粘贴本任务完整卡片>
---END TASK CARD---

# 必读契约（先读再动手）
- `docs/plan/contracts/interface-freeze.md`：必读 §1（包与 exports、分层纪律）以及 <列出与本任务相关的节号，如 §2 SQL 迁移 / §7 插件契约>。
- `docs/plan/runbooks/local-verification-and-spikes.md`：<若涉及 Tern/插件/模拟器/glab，指明必读节号，否则写“按需参考”>。
- 架构参考（需要细节时自行 Read 对应章节，不要凭想象编造外部 API）：
  - `docs/architecture/workstation-architecture.md`（相关章节：<如 §5.3、§6.1>）
  - <如涉及 UI/TSP：`docs/architecture/ui-stack-and-tsp.md` §2.1 与 §5>

# 硬性边界（违反任何一条都会被集成者直接打回）
1. **文件所有权白名单**：只允许创建或修改任务卡 `files` 字段中列出的精确文件或 `目录/**` 子树内的文件。严禁修改任何未列出的文件（包括但不限于 `package.json` 除非它在 `files` 中、`pnpm-lock.yaml`、`control/registry.ts`、`composition.ts`、`bin.ts`、`plugin.toml`、别人的测试文件）。
2. **绝不提交锁文件与临时产物**：`git add` 时显式列出 `files` 中的路径，**严禁 `git add -A` 或 `git add .`**；绝不 commit `pnpm-lock.yaml`（除非它在 `files` 中）、`dist/`、`node_modules/`、日志或临时 fixture。
3. **离线安全**：测试与 `verify` 命令默认离线运行；不调用付费模型（除非任务明确要求且已带 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 与成本上限）、不写真实 GitLab、不碰用户真实 Tern 配置/daemon、**绝不触碰或重启运行前已存在的模拟器**（只允许操作本测试自建且验证过 U0 差集的 `WS-`/`ws_` 设备）、不使用 `sudo`/`pkill`/`killall`/`--no-verify`。
4. **不改验收标准**：不得修改 `plan/tasks/*.json` 或生成的 `docs/plan/tasks/*.md`；不得为了通过测试而删除/注释测试、把类型改成 `any` 泛滥或使用 `@ts-ignore`、给命令加 `|| true`。发现契约或测试前提确实有误时，停止并在最终报告中明确写出冲突点与建议，交给集成者决策，不要擅自绕路。
5. **遵守 Port 注入与事务纪律**：跨并行模块依赖使用任务卡指定的结构化 Port 构造函数注入，不私加未声明的 workspace 依赖；SQLite 事务内不 `await`。

# 执行步骤要求
1. 先阅读 `interface-freeze.md` 指定章节、相关现有源码（依赖已合入的模块）和 runbook 提示，确认真实接口签名（不要臆造）。
2. 按任务卡 `steps` 与 `checkpoints` 顺序实现；优先为 `tests` 字段列出的场景编写测试。L 任务每完成一个 checkpoint 做一次本地 commit（只 add 白名单文件）。
3. 完成实现后在 worktree 内运行任务卡 `verify` 中的**每一条**命令，并额外运行相关受影响包的测试确保没有改坏上游模块。
4. 在 worktree 内提交你的代码到当前分支 `task/<id小写>`（commit message: `<type>(<id小写>): <简述>`，不 push 远端、不 merge 到 integration）。

# 最终回复格式（严格按以下结构汇报，供集成者自动/人工复核）
## 完成摘要
- 任务 ID / 当前分支 HEAD commit SHA / 变更文件清单（确认全部在 `files` 白名单内）
## 验证结果
- 每条 `verify` 命令的完整命令行、退出码（必须全为 0）与关键输出摘要（测试通过数、耗时）
- 除 `verify` 外额外运行的测试及结果
## 契约与偏差说明
- 实际落地的公开 Interface/函数签名（若与任务卡有细微差异必须列出并说明原因）
- 执行过程中做了哪些假设、哪些外部命令参数现场 `--help`/源码核实过（附核实结论）
## 未完成与风险
- `acceptance` 和 `checkpoints` 中任何未完全满足或仅部分覆盖的项（没有则写“全部满足”）
- 留给集成者接线/后续任务注意的坑
````

### 9.4 集成者验收打回/通过判定清单
- [ ] 变更文件 100% 落在 `files` 白名单内，commit 中**无 `pnpm-lock.yaml`、无 `dist/`、无临时垃圾文件**。
- [ ] 所有 `verify` 命令在 worktree 内真实退出码 0（worker 报告与集成者抽查复跑一致）。
- [ ] 合入 `integration/M<n>` 后（含 lockfile 再生后）跑**集成质量门**（受影响包 vitest + tsc + import boundary + `pnpm plan:check`；里程碑后期跑 `node scripts/ci/run-local-gates.mjs --with-integration`）依然全绿。
- [ ] `acceptance` 逐条有代码/测试证据支撑，`checkpoints` 全部落地。
- [ ] `interface-freeze.md` 核对通过（SQL 迁移文件名/版本号未撞车、错误码用 `ERROR_CODES` 常量、contracts 无内部 import、Luau 模块 require 上下文正确）。
- [ ] 全部通过后才执行 `complete <ID> --commit <mergeSha>`；不通过则保持 `in_progress`（或 `reopen` 若已误标）并把具体失败日志发回原 worker（resume 原会话保留上下文）修复。

---

## 10. 计划自身的维护规则（计划也会演进）

1. **什么时候改 `plan/tasks/*.json`**：任务拆得过大（执行中发现 M 任务实际需要 15+ 文件）→ 拆成两个 ID 顺延号或新流代码 3 位号（如 `M3-XYZ-01`），用 `dependsOn` 串起内部顺序并保持各自 `files` 不相交；发现缺一个跨任务契约 → 先加契约任务或扩展 `interface-freeze.md`，不要在 worker 里临时改别人文件。
2. **改完 JSON 必跑三连**：
   ```bash
   node scripts/plan/validate-and-render.mjs --self-test
   node scripts/plan/validate-and-render.mjs
   node scripts/plan/validate-and-render.mjs --check
node scripts/plan/audit-architecture.mjs                    # 架构一致性、层映射、exports 覆盖与 SQL 查询零全表扫审计（CI 必跑）
   ```
3. **已有 `done` / `in_progress` 任务的依赖变更要极其小心**：若改了已完成任务或修改了其 `files`，先检查 `status --json` 与 `.plan-state.json` 中正在跑的任务是否会与新声明撞文件（`next`/`claim` 只对新 claim 检查冲突，已 `in_progress` 的任务不会因为后加的文件声明自动暂停——所以**修改进行中任务的 `files` 或新增与其撞文件的依赖前，先确认运行中任务的真实改动范围**）。
4. 计划调整走 git commit 进仓库（与代码同评审），`.plan-state.json` 保持 gitignored。
