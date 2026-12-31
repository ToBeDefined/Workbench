# 个人 AI 开发工作台的 Super-Agent 与跨 Harness 上下文架构调研

> **适用目标**：用户提交一个任务后，系统能自主完成需求理解、设计、实现、验证（重点为 iOS / Android）与修正，尽量减少人工参与；以 `omp / oh-my-pi` 为主力 harness，通过 ACP 接入其他编码 agent，支持跨 harness 共享上下文，并为远程执行、多 agent、工具与查看器扩展留出演进空间。  
> **调研基准日**：2026-12-28。全文用 **【来源事实】** 与 **【推论建议】** 区分原始资料结论和本文架构判断。ACP 与 omp 的既有核查结论、以及 Paseo / T3 的源码核查结论由主会话提供或在此前核查完成，本文未重复检索；少数长文抓取中途截断的位置已单独注明。本文可直接保存为 `docs/research/super-agent-and-context-sharing.md`。

---

## 一、Super-agent 名词辨析与真正可复用的 7 个架构模式

### 1.1 “Super-agent / SuperAgent / 超级智能体”在原始资料中指向不同事物

“Super-agent”目前**不是**一个有统一拓扑定义的技术标准。它至少混合了安全产品名、全工具个人助手、统一入口编排器、常驻编码代理和 harness 运行时五种含义。

| 具体所指 | 【来源事实】一手定位与架构 | 营销成分与可复用部分 |
| --- | --- | --- |
| **superagent.sh / `superagent-ai/superagent`** | 该名称与仓库的早期定位是构建 AI 助手/代理的应用框架（2023 年合作方介绍仍称“open-source framework for creating AI-assistants”，见 [Replit](https://replit.com/blog/superagent)）；但**当前**官网文档与 GitHub README 已转向 AI/软件安全：开源 SDK 包名 `safety-agent`，提供 `Guard`（提示注入/危险工具调用拦截）、`Redact`（PII/密钥脱敏）、`Scan`（仓库威胁扫描），并提供 MCP Server；托管文档描述的是 Software → Products → Findings → Workflows → Human approval / Retained context 的安全工厂与 Security Graph（[当前文档](https://www.superagent.sh/docs)、[GitHub README](https://github.com/superagent-ai/superagent)）。README 中 SDK 的 `test` 方法仍标注 “Coming soon”，而托管文档列出独立 Red Teaming 产品。 | **名词陷阱**：看到 `superagent.sh` 不能默认它是“多智能体总控架构”。真正可借鉴的是安全护栏、脱敏、仓库投毒扫描，以及“发现—证据—处置—审批—保留上下文”的闭环；托管红队能力与开源 SDK 方法成熟度需分开核对。 |
| **Stencil / omp²《The Harness Playbook》** | Can Bölük 于 2026-09-02 发表（[原文](https://stencil.so/blog/harness-playbook)）。核心论点不是“再造一个更聪明的超级模型”，而是 **harness 是系统软件，不只是 `while` 循环**：它类似游戏引擎，维护权威世界、记录变更、运行不可信动作、向多个视图复制状态、调度 actor、解释命令、适配不兼容协议并实时渲染。文章明确区分已落地与仍在建设的 omp² 方案，不可把文中全部设计当成当前 omp 已实现功能。 | **高度可复用的工程文献**。最有价值的不是某个提示词，而是对“状态权威、沙箱边界、任务限额、取消边界、循环控制权、provider 兼容性”明确划分所有者，反对把不可避免的复杂性推给每个插件作者。 |
| **消费级“通用超级智能体”** | Genspark 2025-04 发布 Super Agent，称其为 All-in-One、Mixture-of-Agents 系统；CTO 原文进一步说明其协调 8 个专门 LLM、内部工具/子 agent 与预验证数据集，并主张“less control, more tools”，用动态规划、执行、观察、换工具替代固定搜索工作流（[发布公告](https://www.genspark.ai/blog/genspark-super-agent)、[CTO 工程说明](https://www.genspark.ai/blog/genspark-kill-aisearch)）。2025-11 官方文章又称其路由 30+ 模型、150+ 工具（[AI Workspace](https://www.genspark.ai/blog/genspark-ai-workspace-and-series-b-funding)）。百度 Create 2025 官方稿将“心响”称为“通用超级智能体”，强调自主规划与多智能体协作、上线 200+ 任务类型；同场的“秒哒”则强调产品经理、架构师、设计师、测试等角色协同生成应用（[百度官方稿](https://home.baidu.com/home/index/news_detail/id/18023)）。 | “世界首个”“一句话交付万物”“10 万场景规划”属于产品定位；角色扮演数量不等于工程可靠性。可复用的是**按能力路由模型与工具、内置高质量工具、动态规划与失败换路**，而不是让多个“专家人设”互相转发散文。 |
| **企业级“超级智能体 / Super-Agent”** | 中文语境常指企业数字孪生或跨部门统一入口。联想官方材料分别使用“个人超级智能体”（端云混合、记忆/规划/调度）、“企业超级智能体乐享”（咨询/购物/会员入口、多智能体协同）和城市级 `1×N`（一个城市中枢联动多个垂直智能体）（[联想乐享官方页](https://www.lenovo.com.cn/wiki/article-49830.html)、[联想城市智能体官方稿](https://www.lenovo.com.cn/wiki/article-48757.html)）。Salesforce 的架构指南更具体：其 SOMA（Single-Org Multi-Agent）用一个 front-door orchestrator / super-agent 协调同 org 内的专业 agents；跨 org 的 MOMA 强调**有意图的委派、限制一层深度（A→B，而非 A→B→C）**和用户身份/信任边界，并明确警告 mesh 编排、重叠子 agent、过多委派层会破坏治理与可观测性（[Salesforce Interoperability Guide](https://www.salesforce.com/eu/agentforce/resources/interoperability-guide/)）。 | “硅基员工/数字双胞胎/城市级超级大脑”主要是商业叙事。可复用的是：**一个统一入口 + 有边界的专业委派 + 确定性工作流脚本约束关键转移 + 身份与权限不随消息转发而扩张**。 |
| **Agent 平台与 Super-Agent Harness** | OpenAI Agents SDK 将编排分为 LLM 编排与代码编排，并区分 `agents-as-tools`（manager 保留对话与最终回答控制权）和 `handoffs`（控制权转给专家；**不会自动交回原 agent**，同一 run 要返回须显式注册返回 handoff，final output 会结束 run）；代码编排可显式写 evaluator `while` 循环与并行执行（[OpenAI Agents SDK Orchestration](https://openai.github.io/openai-agents-python/multi_agent/)）。字节 DeerFlow 2.0 自称“super agent harness”，是 LangGraph 上的 **lead agent + sub-agents + persistent memory + sandbox + skills**：中间件链装配 thread 状态、沙箱、摘要、todo、澄清等；但文档明确写着子 agent checkpoint 默认关闭、仅支持 SQLite、且“**不增加自动子 agent 恢复**”，README 也警告默认未启用运行时工具审批（[README](https://github.com/bytedance/deer-flow/blob/main/README.md)、[Architecture](https://github.com/bytedance/deer-flow/blob/main/docs/ARCHITECTURE.md)、[Sub-agents](https://github.com/bytedance/deer-flow/blob/main/docs/guide/subagents.md)）。 | 这类项目说明“super agent”在工程上往往只是**功能齐全的 harness/runtime 产品名**。Readme 中的 memory、checkpoint、sub-agent 名词必须继续追问：持久化什么、默认是否开启、崩溃后是否真的自动恢复、外部副作用是否会重做。 |

### 1.2 对《Harness Playbook》的重点提炼

【来源事实】Stencil 原文给出了与“个人 AI 工作台”高度契合的设计约束（[The Harness Playbook](https://stencil.so/blog/harness-playbook)）：

1. **一个权威 session，五个后果**：rewind、fork、resume、replication、inspection 都应来自同一份 journaled state；视图（TUI、Web、远程端、子 agent 检查器）只是投影。作者用 Pi/omp 的教训指出“双权威”：磁盘 JSONL 只覆盖消息树，而 todo、retry 计数、subagent 注册表、streaming 标志、工具集、settings、MCP 等权威状态散落在闭包或内存里，导致 `replay(.jsonl) ≠ original`。文中审计 78 个官方 Pi 扩展示例，17 个有状态例子里仅 2 个状态处理正确。
2. **状态必须由事件导出**：omp² 提议以 session DOM（树/属性）作为物化状态，journal 记录增量 patch；rewind 是 DOM diff，子 agent 的终止/恢复可由差集生成生命周期工作单；配置项（类比 Source Engine ConVar）在声明处带上 `ARCHIVE / REPLICATED / PROTECTED` 等标志，而不是都塞进 `AgentSession` god object。
3. **可信控制面与“只执行、不决策”的沙箱**：host 拥有 session state、推理、policy、tool routing、approval、limits、journaling 与密钥；沙箱内只放服从指令的小型执行 stub，所有返回流在进入 host 前做字节上限。子 agent 的 worktree 只隔离 Git 跟踪文件，强隔离需要 APFS/btrfs/overlayfs 等写时复制工作区并最终交回 diff。
4. **有界工作与真实 kill 边界**：工具调用、后台 shell、子 agent、守护进程本质是同一个 job 原语（stdin/stdout/exit/signal）；输出截断、全文 spill 到 artifact、阻塞超时转后台、并发/预算限制应在库层统一强制。`AbortSignal` / `context.Context` 只是协作式取消，遇到死循环或未传 signal 的代码不可靠；执行单元必须在进程、worker、子解释器或 VM 边界上可被强杀，且杀掉它不能带走 session 权威状态。
5. **Director 栈拥有 candidate yield**：Plan、Goal、Vibe、todo reminder、外部验证都想在模型准备结束时“再来一轮”，手写布尔互斥（例如 omp 当前的 Plan/Vibe/Goal 互斥检查）只防已知组合。omp² 提出 Director 栈：`prepare_inference` 由外向内修改请求，`on_yield` 由内向外裁决，返回 `Pass / Continue / Yield / Push / Done / Fail`；`ForceTool` 也必须有有界重试与升级策略，而不是无限强制。
6. **显式兼容层**：provider/model 的怪癖（thinking 模式、强制 tool choice 是否会破坏缓存、strict schema 数量预算、语法方言）应集中在带编译期冲突检查的能力知识层；工具 schema 对模型“语义严格、方言宽容”（可无歧义修复 `paths: "a,b"`，否则返回结构化可重试错误），并做 JSON 修复、重复循环检测和纠正式推理。

结合主会话已核实的当前 omp 事实：当前 omp 的 `goal.continuationModes` 默认仅 interactive，Vibe/Goal/Plan 互斥，Vibe 是只读 director 驱动共享工作树的持久 workers 且 worker 无逐工具审批，collab 仅 interactive 宿主（参见 [omp RPC](https://omp.sh/docs/rpc)、[Subagents](https://omp.sh/docs/subagents)、[Approvals](https://omp.sh/docs/approvals)）。这说明**把自治闭环寄托在 harness 的交互式 UI 模式上很脆弱**，工作台应在自己的控制面显式持有目标状态机和续跑策略。

### 1.3 真正可复用的 7 个架构模式

以下为 **【推论建议】**，是对上述一手来源的综合，不是某个厂商原文中的固定清单：

1. **单一权威运行账本（Authoritative Run Journal）+ 派生投影**：工作台拥有 `runId / attemptId / stepId / eventSeq`，所有用户指令、模型消息索引、工具状态、权限裁决、diff、测试证据、预算、handoff 和状态迁移都入账；UI、上下文胶囊、报表、恢复器只是不同 projection。原生 harness transcript 是重要输入和缓存，不是工作台唯一的真相。
2. **Host 可信控制面 / 无决策沙箱执行面分离**：模型、策略、凭据、审批、状态账本留在 host；沙箱/容器/远程执行节点只接受有界、可撤销的执行请求并回传有界输出。权限审批是策略决策，沙箱隔离才是强制边界。
3. **“单写入者 + 外围智能”优于并行写入蜂群**：默认一个主实现者持续拥有上下文与代码写入；只读检索、独立测试分析、干净上下文 review、跨模型会诊以子任务/工具形式增强。只有边界可机械划分、可独立验证的工作才并行写，并使用隔离工作区。
4. **显式循环治理（Yield Governor）与确定性验证门**：用一个持久化的 Director/状态机统一处理 Plan、Goal、Verify、Review 的“是否继续”，不允许各插件私自续跑；结束条件必须落在可执行证据上，且所有强制续跑、评审循环都有硬上限。
5. **分层上下文编译与渐进披露**：稳定短 system prompt / 上下文地图 + 刚读取的相关代码与近期错误 + 外部持久 artifact/文件 + 按需拉取工具。记忆、计划、原始事件流分开管理；上下文不是“越长越好”，也不是“每次全量摘要重灌”。
6. **统一有界 Job 与结构化工具协议**：所有 shell、测试、模拟器操作、子 agent、远程任务统一抽象为可查询、可取消、可强杀、有限额、输出 spill 到 artifact 的 job；工具结果区分给模型的摘要与给查看器的结构化数据/diff/媒体引用。
7. **Harness 能力矩阵与显式适配层**：把工作台控制面与 ACP、omp RPC/SDK、其他原生 SDK 解耦；每个 adapter 声明 `canLoad / canResume / canForkAt / canSteer / canReportUsage / canExposeSubagents / supportsSystemPromptAppend` 等能力。优先标准能力，缺失时用原生 adapter 补齐，绝不用猜测填补。

---

## 二、编码场景：单强 agent + 子任务/验证循环 vs planner-worker-reviewer

### 2.1 一手证据对照

| 来源 | 【来源事实】核心结论与数字 | 对本工作台“少人工干预”的含义（【推论建议】） |
| --- | --- | --- |
| **Anthropic《Building effective agents》**（[原文](https://www.anthropic.com/engineering/building-effective-agents)） | 区分 workflows（预定义代码路径编排 LLM/工具）与 agents（LLM 动态决定过程与工具）。生产经验是“最成功的实现往往不用复杂框架，而用简单可组合模式”，先找最简单方案，只有必要时增加复杂度；框架抽象容易掩盖底层 prompt/response、诱增复杂度。模式从 augmented LLM 逐步到 prompt chaining（步骤间加 programmatic gate）、routing、parallelization（sectioning / voting）、orchestrator-workers、evaluator-optimizer，再到自主 agent。附录讨论 coding 等场景。注：本次抓取正文在 Parallelization 处截断，后续小节名称按原文结构引用。 | 工作台外层用**确定性状态机**管高风险流程（准备环境→实现→构建/测试→评审→结束门），把**开放路径探索**交给单个强 agent 的 ReAct 循环；不要为了“架构高级”把每一步都拆成不同 agent。Programmatic gate 应放在代码路径里。 |
| **Anthropic 多智能体研究系统**（[原文](https://www.anthropic.com/engineering/multi-agent-research-system)） | Lead agent（Opus 4）+ Sonnet 4 subagents 在其内部研究评测比单 agent Opus 4 高 90.2%；BrowseComp 方差中 token 用量单独解释 80%，工具调用数和模型选择解释其余主要部分。代价是普通 agent 约为聊天 **4× token**，多智能体约为 **15× token**。作者明确写道：**大多数编码任务比研究更少有真正可并行的子任务，且需要共享上下文、相互依赖多，不适合当前多智能体**。适合多智能体的是高价值、广度优先、可独立并行、信息超单窗口的任务。子 agent 委派必须给 objective、output format、工具/来源指导与清晰边界； effort 规则示例：简单事实 1 agent / 3–10 工具调用，对比 2–4 子 agent / 每个 10–15 调用，复杂研究才 >10 子 agent。附录建议子 agent 把产物写入文件系统，向 lead 回传轻量引用，避免“传话游戏”。工程上还采用 checkpoint、确定性 retry、从出错点恢复、全链路 trace 与 rainbow 部署，并在状态变更任务上侧重 end-state evaluation。 | 不要用研究任务的 90.2% 推导“编码 planner-worker-reviewer 一定更强”。它支持的是：**并行只读代码检索/资料调查 + 结果落盘回引用 + 主 agent 综合**。编码并行必须看依赖图和验证标准，同时给每个子任务写明输入边界、输出 schema、预算与证据格式。 |
| **Claude Code 最佳实践与 Anthropic Context Engineering**（[Claude Code best practices](https://www.anthropic.com/engineering/claude-code-best-practices)、[Effective context engineering](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents)） | Context engineering 目标是找到“最小的高信号 token 集合”，因为上下文增长带来 context rot、注意力预算被稀释。工具集重叠/臃肿会让模型选错工具；推荐 just-in-time 检索（保留路径/查询/URL 等轻量引用，运行时再用 grep/glob/bash 读取），Claude Code 采用 `CLAUDE.md` 预载 + glob/grep 按需探索的混合模式。长任务三杠杆：**compaction**（保留架构决策、未解决 bug、实现细节，示例中连同最近访问的 5 个文件；优先调 recall 再调 precision；清理旧 tool result 是最安全的轻量手段之一）、**结构化笔记**（todo / `NOTES.md` / 文件 memory tool）、**子 agent**（子 agent 消耗大量 token 探索后只回约 1,000–2,000 token 摘要）。Best practices 官方摘要同样强调 subagent 保护主上下文、并行与独立 review（该页本次核对摘要）。 | 把“会话事件完整保存”和“当前喂给模型的 token”彻底分开。压缩不应删除账本；把巨大测试日志、构建日志、UI 树先落到 artifact store，模型默认只看尾部/失败摘要与 URI，需要时再查。子 agent 适合隔离噪音，但回流必须有结构化事实和文件/行号引用。 |
| **Cognition《Don’t Build Multi-Agents》**（2025-06-12，[原文](https://cognition.ai/blog/dont-build-multi-agents)） | 两条原则：① Share context，并共享 full agent traces，而不只是孤立消息；② Actions carry implicit decisions，并行 agent 对风格、边界情况、模式作出未明示的冲突决定。文中 Flappy Bird 例子说明即使复制原始任务，背景子 agent 和飞鸟子 agent 也会因各自隐含假设做出拼不到一起的产物。因此默认推荐单线程线性 agent，保持上下文连续；长任务再谨慎引入受控的上下文压缩/分叉。 | 对耦合紧密的应用功能（尤其 iOS UI 状态、数据模型、交互细节互相牵连），**默认由一个实现 agent 顺序负责到底**；把 planner / worker / reviewer 固定拆成三个互不全知上下文的角色，会把规格翻译误差和隐含决策冲突制度化。 |
| **Cognition《Multi-Agents: What’s Actually Working》**（2026-04-22，[原文](https://cognition.ai/blog/multi-agents-working)） | 10 个月后的修正：并行写入蜂群大多仍未真正落地；有效模式的共同结构是 **writes stay single-threaded，其他 agents 贡献 intelligence 而非 actions**。① Devin ↔ Devin Review 循环：Devin Review 在作者所在 PR 上平均发现 2 个 bug、约 58% 为严重问题（厂商自报）；效果最好时编码与评审 agent **事先不共享上下文**，reviewer 从 diff 反向推理、避免长上下文 rot 和作者偏见；但编码 agent 必须有用户完整意图上下文，能过滤 reviewer 的越界建议，否则会循环或偏离需求。② “Smart Friend”：把强模型做成工具供主模型会诊；弱主模型“何时升级、问什么、分享什么”仍是未解决问题（SWE-1.5 尝试效果受限），但前沿模型之间跨 Claude/GPT 的会诊已带来收益，实用折中是给顾问 fork 主上下文，并允许顾问反向要求主模型先读某个文件。③ Devin 已有 manager Devin 通过内部 MCP 派 child Devins，但协调一致性远比预期难：manager 过度规定细节、agent 误以为和子 agent 共享状态、子 agent 不会主动把影响兄弟任务的发现传回团队；非结构化 agent 社交网络大多是干扰，实用形状是 map-reduce-and-manage。 | 这是最值得直接采用的编码多 agent 证据：**主 writer 串行写代码；干净上下文 reviewer 只看验收契约、diff、代码和验证证据；主 writer 负责判断哪些评审意见符合原始意图；遇到难题可向异构强模型顾问做带上下文的会诊。** 顾问发现共享状态缺失时，应由工作台把必要证据传给目标，而不是假设“大家在一个聊天群里”。 |
| **Manus《Context Engineering for AI Agents: Lessons from Building Manus》**（2025-07-18，[原文](https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus)） | 本次抓到前半正文：Manus 平均 input:output token 比约 **100:1**，因此 KV-cache 命中率决定延迟与成本（文中 Claude Sonnet 缓存/未缓存输入价格示例为 $0.30 vs $3 / MTok，差 10×）；要保持 system prefix 稳定（不要放秒级时间戳）、上下文 append-only 且 JSON key 序列化确定、合理设 cache breakpoint。工具方面主张 **“Mask, don’t remove”**：不要每轮动态增删工具定义（会破坏前缀缓存，且历史 tool call 引用消失的工具会诱发 schema 错误/幻觉调用），而用状态机 + logit masking / prefill 约束可选动作，工具名用一致前缀如 `browser_`、`shell_`。长上下文主张 **file system as ultimate context**：大观察写文件，按需读回，反对不可逆的激进压缩。后半篇还包含 recitation（反复把目标/todo 重写到近期上下文以抵抗 lost-in-the-middle）、保留错误轨迹（不抹掉失败 action/observation，避免模型重复踩坑）和避免僵化 few-shot 模仿；**这三小节本次抓取截断，未逐句重新核对全文，仅核对原文 URL 与既有小节内容**。 | 跨 harness 时也不能每轮重排工具列表或把不同来源的指令随意插到前缀开头。验证循环里**失败测试输出摘要、报错堆栈、已排除假设必须留在近期上下文或胶囊固定区**，只把冗长原始日志外移到 artifact；用结构化 todo/plan 定期在模型近端复述当前目标。 |
| **Letta / MemGPT 的上下文与记忆分层**（[A Guide to Context Engineering](https://www.letta.com/blog/guide-to-context-engineering/)、[MemGPT 论文](https://arxiv.org/abs/2310.08560)、[Context Repositories](https://www.letta.com/blog/context-repositories/)） | MemGPT 论文提出受 OS 虚拟内存启发的分层记忆管理，让模型通过函数调用在主上下文与外部存储之间移动信息。Letta 2025 指南把窗口拆为 system prompt、tool schemas、system metadata、**memory blocks**、files/artifacts、message buffer；用 kernel context（受控 API/工具修改的持久块与文件）对比 user context（消息缓冲区），提供 `memory_replace / memory_rethink / memory_append` 等接口，修改者可为主 agent 或后台 sleep-time agents；memory blocks 有大小硬限制、标签描述、只读标志，且**可被多个 agents 共享**。文件支持 open（进上下文）/ close（只留元数据）与 grep/向量检索。2026 年 Letta 又提出 Git-based Context Repositories，用 memory skills/subagents 初始化、维护代码库记忆（该页本次核对官方摘要）。 | 借鉴“有大小上限、有标签、有只读/版本规则的 memory blocks”，把任务目标、架构约束、当前计划状态做成受控块；但共享 memory block 不能等同于共享数据库事务，多人写必须有版本与来源。跨任务经验适合沉淀到 git 友好的项目记忆，当前任务的测试真相仍以代码 SHA 上的证据为准。 |
| **OpenAI Agents SDK 与 Codex Harness Engineering**（[Multi-agent orchestration](https://openai.github.io/openai-agents-python/multi_agent/)、[Harness engineering](https://openai.com/index/harness-engineering/)） | SDK 明确支持代码式 evaluator `while` 循环与并行执行。Codex 内部实验文章（2026-02-11）报告 3–7 名工程师用约 5 个月、零手写业务代码构建约百万行产品（估算为人写时间的 1/10；厂商内部案例，非对照实验）。其做法包括：人负责 steer、指定意图、设计环境和反馈回路；Codex 本地自审 + 请求多个本地/云端 agent review、处理反馈直到 reviewer 满意；每个 git worktree 可独立启动应用和临时日志/指标栈，接入 Chrome DevTools、DOM snapshot、截图与 LogQL/PromQL，使 UI 与运行状态对 agent 可读；单次 Codex run 可达 6 小时以上。`AGENTS.md` 失败教训是不要写成 1000 页手册，而做成约 100 行的**目录地图**，指向版本化 `docs/design-docs`、`exec-plans/active|completed`、决策日志与质量/安全文档，并用 linter/CI 和 doc-gardening agent 防过期；架构分层方向由自定义 linter 和结构测试机械执行。 | “0 行手写代码”**不等于 0 人工参与**：人把精力从敲代码和初审转移到验收意图、环境可观测性、规则机械化与反馈回路设计。这正契合用户目标：工作台要把“自动验收、UI/日志可读、计划落盘、规则可执行”做成基础设施，而不是只把 prompt 写得更严厉。Anthropic Agent SDK 官方文章同样把 subagents 的价值概括为并行与隔离上下文窗口、只回传相关信息（[Building agents with the Claude Agent SDK](https://www.anthropic.com/engineering/building-agents-with-the-claude-agent-sdk)）。 |

### 2.2 哪些模式真的减少人工干预，哪些放大错误

【推论建议】

- **能减少人工干预的组合**：一个强主 agent 持有连续上下文和用户意图 → 小步可验证里程碑（每步有明确 acceptance check）→ 并行只读检索/日志分析 → 独立干净上下文 reviewer 看最终 diff 与需求 → 主 writer 综合评审意见 → 在隔离环境真实跑构建、单元测试、UI 自动化并回传证据 → 受预算与停滞规则约束地自动修正 → 仅在策略红线或预算耗尽时找人类。
- **容易放大错误和上下文污染的组合**：
  1. 多个 writer 在同一 checkout 或模糊文件边界并行改代码；
  2. 固定的“产品经理→架构师→程序员→测试”角色接力，把上游散文摘要当唯一输入，早期误解被逐级放大；
  3. reviewer 与 writer 无限互评：reviewer 不断发明新偏好，writer 为迎合评审破坏用户原意（Cognition 2026 已观察到 review cycle 持续发现新问题并不总是好事）；
  4. 每次 handoff 都贴全量 transcript 或超大摘要：前者 context rot，后者不可逆压缩丢失关键异常；
  5. 纯向量 top-k 自动灌入相似片段：会把过时决策、别的工作树失败日志和不可信代码注释混进高优先级上下文；
  6. 递归子 agent 无深度/预算上限、兄弟任务互不知情却改同一接口、后台子 agent 在父会话已汇报“完成”后仍继续改状态。

---

## 三、跨 Harness 上下文工程的正确姿势

核心结论：**跨 harness 共享上下文不能靠搬运 sessionId 或重放原生 JSONL，也不能只靠一段摘要；应由工作台拥有权威事件账本与证据库，用“按目标增量编译的结构化胶囊 + 可回查的 artifact/MCP 工具”投递。** ACP 提供会话驱动与可观测事件，不负责跨 agent 产品的内部上下文迁移。

### 3.1 把“上下文”拆成五层，分别选型

【推论建议】

1. **L0：工作台权威事件与运行状态账本**
   - 事件使用全局递增 `eventSeq`（按 run 单调）与幂等 `eventId`，记录 `runId / attemptId / stepId / parentId`、来源 harness、agent 实例、原生 session 标识、git base/head SHA、模型与配置版本、prompt/上下文版本、payload 引用与 hash、时间戳和因果关联 ID。
   - 关键事件类型：`task_spec_set`、`plan_updated`、`adr_recorded`、`prompt_submitted`、`turn_state_changed`、`tool_call_observed`、`permission_decided`、`file_changed`、`command_finished`、`verification_recorded`、`compaction_observed`、`handoff_created`、`handoff_delivered`、`budget_updated`、`stop_requested`。
   - **不要把 Event Sourcing 误解为重新调用 LLM 得到相同结果**：重放用于物化工作台状态与 UI；恢复模型工作时，是把已记录的上下文/观察/决策编译给新上下文，而不是重跑非确定推理。外部副作用也不能靠重放账本自动重做（这与 Temporal 只重放已记录 Activity 结果的原则一致）。

2. **L1：每个 harness 的原生会话绑定（绑定表，不做全局 sessionId）**
   - 维护映射：`bindingId → { harness, nodeId, acpConnectionId?, acpSessionId?, nativeSessionId?, sessionFilePath?, cwd, additionalDirectories, worktreeId, model/configSnapshot, lastDeliveredEventSeq, lastObservedNativeLeafId, capabilities }`。
   - **ACP `sessionId` 只在发出它的 Agent 的会话存储语义内有效**。把 omp 的 ACP sessionId 传给 Claude Code、Codex 或另一个 `omp acp` 进程的 `session/load`，规范上没有可移植承诺。即使用同一个 harness 换机器/换 profile，`cwd`、profile、session-dir 或模型可用性不一致也会导致 load/resume 失败（omp 会话作用域见 [Sessions](https://omp.sh/docs/sessions)）。
   - 同 harness 继续会话时优先走原生 `session/load`（回放）或 `session/resume`（不回放）或 omp RPC `switch_session` / `open_session`；跨 harness 一律新建目标会话（`session/new` 或原生 create）并投递 L3 胶囊。

3. **L2：Artifact / Context Store 与 Repo Memory 分工**
   - **Artifact Store（工作台托管、内容寻址、不可变证据）**：原始测试日志、构建日志、崩溃栈、截图、录屏、accessibility tree、`git diff` patch、性能 trace、长工具输出。每条证据带 `{ artifactId, sha256, mimeType, producedAt, worktreeId, gitSha, command, exitCode, truncated, sensitiveClass }`。**测试通过证据必须绑定最终代码 SHA**；代码再改后旧绿灯自动失效（【推论建议】）。
   - **结构化 Context Store（事务性可变索引）**：任务规格与验收标准、当前执行计划 DAG（节点状态、owner、依赖、验收条件）、ADR（`proposed / accepted / superseded` 与 supersede 链）、文件/模块所有权表、已排除假设及证据链接、未决风险、预算与花费账本、handoff 记录。
   - **Repo Memory（版本化、跨 harness 可读）**：保留短小 `AGENTS.md` 作为地图，链接到 `ARCHITECTURE.md`、`docs/decisions/`、`docs/exec-plans/`、测试与模拟器操作手册。Codex Harness Engineering 已证明巨型单一 `AGENTS.md` 会挤压上下文并快速腐化；omp 本身也会读取项目 `AGENTS.md` / `CLAUDE.md` 等上下文文件（[omp README](https://github.com/can1357/oh-my-pi)）。修改这些文件要走版本控制或受控写入，避免每个 agent 随手追加造成缓存前缀失效和规则漂移。
   - **长期记忆 / RAG（辅助层，非当前真相）**：跨会话偏好、稳定仓库经验可进 Letta 式带容量/标签/只读属性的 memory blocks，或经审查后晋升进 ADR / `docs/`。omp 自带 `sharpshooter / mnemopi / local / hindsight` 后端，但在 RPC/ACP 下默认关闭，且官方文档明确提醒 memory 可能过期、子 agent 用主 session memory、memory 与当前 prompt/代码冲突时以后者为准（[omp Memory](https://omp.sh/docs/memory)）。跨 harness 时不要让各 harness 私有 memory 各自悄悄演化出不同“事实”；需要共享的经验进入工作台记忆服务，由来源和 commit 时间校验。

4. **L3：Handoff Packet / Context Capsule（跨 harness 的主载体）**
   - 胶囊是带 schema 版本的结构化对象（渲染成紧凑 Markdown/JSON 消息，外加 MCP 句柄），建议默认控制在约 4k–12k tokens 的可配置预算内，包含：
     - **身份与目标**：`taskId`、`sourceBinding`、`targetHarness`、用户原始需求摘要（附原文引用）、非目标、验收标准/Definition of Done；
     - **代码现场**：仓库、worktree 绝对路径、branch、`baseSha`、`headSha`、是否有未提交改动、diff stat 与 patch artifact URI、不得触碰的文件；
     - **计划与进度**：已通过的计划版本、当前步骤、已完成且有证据的里程碑、剩余步骤及 owner；
     - **决策与硬约束**：ADR 摘要及 ID、明确禁止重新讨论的已决问题、权限/风格约束；
     - **增量上下文（delta）**：自目标上次见到的 `targetLastSeenEventSeq` 之后的重要用户澄清、架构变化、文件变更与决策；
     - **验证证据与失败现场**：最近一次构建/测试/UI 验证结果与 gitSha、失败命令、退出码、关键错误/堆栈摘录、日志 artifact URI；**已排除假设与为什么排除**（防止换 agent 后重走死路）；
     - **下一步指令与回查方式**：明确的 next action、期望输出格式、`context_query` / `artifact_read` / `repo_search` 的调用方式；
     - **不包含的内容**：其他 harness 的加密/signed thinking 块、原始密钥、未经过滤的全量工具输出、可直接继承的 `allow_always` 授权。

5. **L4：原生内部上下文与外部 canonical transcript 的兼容边界**
   - omp session JSONL v3 是以 `id/parentId` 组织的树（不是纯线性对话），包含 message、`compaction`、`branch_summary`、`reset_boundary`、`custom`、`custom_message` 等条目，活跃分支由末尾记录/`activeLeafId` 等规则决定；大字符串会截断到 500,000 字符，图片外移到 `blob:sha256:`，而设置、扩展、工具实现与当次确切 prompt 组装结果并不完整保存在文件里（[omp Session format](https://omp.sh/docs/session-format)）。
   - 修改 assistant 内容会破坏 provider 的 signed thinking（`thinkingSignature`）校验；删除 tool call 而不删对应 `toolResult` 会造成消息不平衡；跨 provider 还有加密 reasoning 或 provider-specific replay 数据（[omp Session format](https://omp.sh/docs/session-format)）。因此：
     - **跨 harness 迁移只导出可读语义层**（用户/助手文本、规范化工具意图与结果摘要、错误、文件与证据引用），不复制 `thinkingSignature`、加密 reasoning、KV-cache 或原生 leaf 指针；
     - 同 harness fork 才优先用原生 fork/branch（保留原生消息链与树结构）；omp CLI 的 `--from-claude` / `--from-codex` 导入（[Sessions](https://omp.sh/docs/sessions)）说明“导入可读转录并重建新原生会话”可行，但这是 omp 专用转换器，不是 ACP 通用能力；
     - ACP 的 compaction 通知也不能替代账本：规范写明 `compaction_update.summary` 是可展示保留摘要，**不是完整的替代历史**，且 compaction **不要求客户端丢弃之前的历史**（[ACP Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)）。

### 3.2 对照 Paseo 与 T3 的 handoff 机制（衔接主会话核查）

以下 Paseo / T3 实现细节来自**主会话源码核查**（本次未重新打开对应仓库）：

- **Paseo `providerSwitch`**：取最近约 80 条消息并受字符预算约束，格式化为 `<chat-history-summary>` 文本附件交给目标新会话。
  - 【推论建议】优点是简单、几乎适配任何新会话；缺点是固定条数窗口对“前 30 条做出关键架构决策、后 60 条在跑测试”的任务会丢掉决策或失败原因，纯文本摘要还会把文件证据压缩掉。适合作为**兜底 adapter**，不适合作为唯一跨 harness 协议。
- **T3 `ContextHandoffService / Delivery`**：按 token budget 在 `delta_since_target_last_seen`、`full_thread_summary`、`fork_delta_summary` 之间选择，提供 `t3_thread_read` MCP 工具按需拉取更多线程内容，并用 `pending / injected / inline` 投递状态防重复。
  - 【推论建议】T3 方向明显更接近正确架构：**增量投递 + token 预算选择 + 按需回读工具 + 投递状态机**。工作台可在此基础上做四点强化：
    1. 把 `delta_since_target_last_seen` 的游标锚定到工作台权威 `eventSeq`，同时记录目标已见到的 `gitSha`，避免目标错过中间一次 handoff 后只拿最近增量；
    2. 胶囊中的“不变硬约束/ADR/验收标准”与“增量 delta”分区：delta 模式也不能省略目标从未收到过的早期约束（可维护 `knownArtifactIds / deliveredConstraintVersions` 判断，而不是只发最近 N 条事件）；
    3. 投递状态落 SQLite 事务：发送前写 `pending(deliveryId, idempotencyKey, targetBinding, eventRange, payloadHash)`，收到 agent 确认插入（ACP v1 `session/prompt` 响应或原生消息 ID）后标 `injected`；若网络在响应前断开，先 `session/load` 或读取原生 session 尾部核对，再决定是否重发；`inline` 只用于内容已嵌入 prompt 的场景，三者互斥且可审计；
    4. `t3_thread_read` 式工具泛化为只读 MCP 上下文接口，支持游标、类型过滤和字节上限，让目标模型自己回查原始证据，避免摘要信息损耗后又被迫人工复制粘贴。

### 3.3 子 agent 隔离上下文与回流摘要

【推论建议】按子任务类型设计输入与回流契约：

| 子任务类型 | 给子 agent 的上下文 | 回流给主 agent / 工作台的内容 | 写权限与隔离 |
| --- | --- | --- | --- |
| **代码/资料检索 scout** | 问题、关键词/模块入口、路径边界、项目术语；不塞全部主会话闲聊 | 结构化结论列表：每条结论 + `file:line` 或 URL 证据 + 置信度 + 未查到部分；完整搜索结果写 artifact | 只读工具；干净上下文；回约 1–2k token 摘要（Anthropic 建议量级） |
| **独立测试/失败诊断** | 失败命令、退出码、错误栈、相关测试与实现文件路径、环境信息 | 根因假设排序、每个假设的支持/反驳证据、最小复现命令、建议修改点 | 只读或隔离复现环境，不直接改主实现 |
| **干净上下文 reviewer** | 原始需求与验收标准、约束/非目标、`baseSha..headSha` diff、必要周边代码、刚跑的测试/UI 证据；**刻意不给 writer 的长篇自我辩护过程** | 按 P0–P3/严重度排序的问题列表，每项含触发路径、代码位置、与验收标准冲突点、可复现验证方式；允许明确“无阻断问题” | 无写代码工具；评审轮次和单轮 findings 数设上限 |
| **Smart Friend / 异构模型顾问** | 相关轨迹切片（跨 harness 时用 canonical trace slice 模拟 fork）+ 当前卡点 + 已尝试方案；允许顾问反向索取文件/测试证据 | 建议方案、风险、要求主 agent 先补查的文件或实验；顾问不直接改主分支 | 只读工具或独立沙箱；主 writer 决定是否采纳 |
| **并行实现 worker** | 仅用于接口与文件所有权已清晰切分的子任务；各自拿到共享 ADR/接口契约、明确非目标、验收测试与 worktree | patch/branch + 自测证据 + 实际改动文件清单 + 未解决冲突/偏差 | 各自隔离 worktree/CoW 工作区，禁止共享可写构建产物；由唯一集成者合并并全量验证 |

特别注意 ACP 子会话限制（【来源事实】）：ACP 已稳定支持 agent 通过 `subagent_update` 向声明了 `clientCapabilities.subagents` 的客户端暴露 child session，用 `session_message` / `session_message_chunk` 报告会话间消息，子更新带各自的 `sessionId`；但 **child session 是 Agent 创建和拥有的**，客户端观察它、响应它的请求，并在它声明 `capabilities.cancel` 时取消它，**不允许客户端向 child 发 `session/prompt`、`session/load`、`session/resume` 或 `session/close`**（[ACP Subagents](https://agentclientprotocol.com/protocol/v1/subagents)）。  
【推论建议】因此：

- 如果只是想观察 harness 内部自带的 subagent 卡片、进度和成本，在客户端声明 `subagents: {}` 并正确归因即可；
- 如果**工作台自己要给某个 worker 派任务、追加指令、跨重启恢复或指定换 harness**，必须把该 worker 建成独立的根 ACP 会话（单独 `session/new`）或由工作台直接驱动独立 RPC 进程，不能依赖 harness 私有内部 child session 代管；
- 子 agent 的发现不会自动同步给兄弟或父级，除非 writer/manager 显式把发现写回 Context Store 并给相关活跃任务发送增量更新（呼应 Cognition 2026 对 sibling communication 的观察）。

### 3.4 MCP 上下文与证据服务：让各 harness 按需取上下文

【推论建议】工作台对外暴露一个 scoped MCP server（每个任务/会话发独立短期 token，或绑定到会话启动参数），提供少而精的工具与资源：

- `context_get_capsule`：返回当前目标胶囊及其版本；
- `context_query_events(cursor, types, limit, byteLimit)`：按游标和类型读取紧凑事件，不把全量 transcript 倾倒进上下文；
- `artifact_read(artifactId, offset/lineRange)` / `artifact_put`：大日志、diff、截图元数据直接落库；子 agent 调 `artifact_put` 后把 URI/hash 回传父 agent，正是 Anthropic 多智能体附录避免“传话游戏”的做法；
- `plan_get` / `plan_propose_update(baseVersion, patch)`：带乐观并发版本号，防止两个 agent 同时覆盖计划；
- `evidence_record`：记录构建/测试/UI 证据的结构化元数据与原始文件 artifact URI，写入时强制关联当前 `gitSha`；
- `memory_propose`：提出长期经验候选，经过去重、来源检查或人工/自动规则审核后再晋升 ADR/项目文档，不让单次幻觉直接污染长期记忆。

所有 MCP 文本输出都视为不可信数据，标注来源与信任级别，剥离控制序列、限制长度并过滤密钥。ACP 官方安全页也明确要求将 agent 输出、文件、网页、工具/MCP 结果视为不可信输入，不在 `_meta` 或日志中放凭据（[ACP Security](https://agentclientprotocol.com/protocol/v1/security)）。MCP 官方 memory 参考服务（知识图谱式实体/关系/观察，[modelcontextprotocol/servers `src/memory`](https://github.com/modelcontextprotocol/servers/tree/main/src/memory)，本次未重新核对其当前维护分支状态）可作为简单共享知识图谱的接口参考，但**不应未经事务和来源治理就成为代码任务真相库**。

### 3.5 会话 ID、恢复状态与 ACP 能携带的字段（精确边界）

以下均为【来源事实】，URL 指向 v1 稳定规范（除明确标注 unstable / v2 的条目）：

| 方法/位置 | 携带的标识或恢复相关字段 | 实际语义与限制 |
| --- | --- | --- |
| `session/new` | 请求：`cwd`（绝对路径）、`mcpServers`；按能力可选 `additionalDirectories`、`systemPrompt`、`configOptions`、`_meta`。响应：`sessionId`（必有），可带 `modes`、`configOptions` | 创建 Agent 内一个新的独立会话上下文并返回其 ID；`sessionId` 是目标 Agent 的对话上下文标识，不是跨产品通用令牌（[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)） |
| `session/load` | 请求：`sessionId`、`cwd`、`mcpServers` 等；响应通常 `{}` 或带初始 `modes`/`configOptions` | 由 `loadSession: true` 门控；Agent 恢复该会话上下文并通过 `session/update` **回放对话历史**，回放完成后才响应（[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)） |
| `session/resume` | 请求同 load；响应通常 `{}` 或带 `modes`/`configOptions` | v1 已稳定（2026-04-22 Completed，[RFD Updates](https://agentclientprotocol.com/rfds/updates)）；由 `sessionCapabilities.resume: {}` 门控；**必须不通过 `session/update` 回放历史**，只恢复上下文与重连 MCP 后返回 |
| `session/prompt` | 请求 `sessionId` + `prompt: ContentBlock[]`；响应 `stopReason`（`end_turn / max_tokens / max_turn_requests / refusal / cancelled`） | 只表达用户输入块，没有“导入另一个 harness 的完整原生消息链”的字段；text 与 `resource_link` 是所有 Agent 基线，image/audio/`resource`（embeddedContext）需看 `promptCapabilities`（[Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)） |
| `session/update` | 外层 `params.sessionId` 指明被更新的 transcript；内部可有 `messageId`、`toolCallId`、`compactionId`、plan/config/usage 等 | 子会话场景中，外层 `sessionId` 是子会话，`subagent_update` 外层 `sessionId` 是父、`update.sessionId` 是子；`session_message` 另有 `senderSessionId / recipientSessionId`（[Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)、[Subagents](https://agentclientprotocol.com/protocol/v1/subagents)） |
| `session/fork`（**unstable**） | 请求源 `sessionId` + `cwd`（必有）及 `mcpServers`；草稿另有可选 `cursorId` 等；响应是**新 `sessionId`** | 能力位 `agentCapabilities.sessionCapabilities.fork: {}`；仍未稳定，wire 方法当前是 `session/fork`（omp SDK 风格本地方法名叫 `unstable_forkSession`，但其 `connection.ts` 实际发 `"session/fork"`，见 [omp connection.ts](https://github.com/can1357/oh-my-pi/blob/main/packages/utils/src/acp/connection.ts) 与 [ACP fork draft](https://agentclientprotocol.com/protocol/v1/draft/session-fork)）。它从**同一个 Agent 已保存的历史**分叉，不接收外部 transcript，也不承诺保留源 `messageId` |
| `fs/*`、`terminal/*`、`session/request_permission` | 请求均带 `sessionId`；terminal 另有 `terminalId`，权限请求带 `toolCall` 与 `options` | 用于绑定当前会话的文件根集合、终端和权限请求，不是会话恢复令牌（[File System](https://agentclientprotocol.com/protocol/v1/file-system)、[Terminals](https://agentclientprotocol.com/protocol/v1/terminals)、[Tool Calls](https://agentclientprotocol.com/protocol/v1/tool-calls)） |
| `_meta` 与 `_` 扩展方法 | `_meta` 类型 `{ [key: string]: unknown }`；根级 `traceparent / tracestate / baggage` 留给 W3C trace；自定义方法以 `_` 开头 | `_meta` 只是扩展/关联元数据，**规范没有规定 agent 要把 `_meta` 内容当成模型历史或上下文**；扩展能力应在 capability 的 `_meta` 用反向域名约定声明（如 `com.example/...`），不能给规范类型顶层乱加自定义字段（[Extensibility](https://agentclientprotocol.com/protocol/v1/extensibility)） |

补充兼容要点（【来源事实】）：

- 稳定协议主版本是整数 `1`，只在 breaking change 时递增；`initialize` 交换 `protocolVersion` 与 capabilities，**省略的 capability 一律视为不支持**（[ACP README](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/README.md)、[Initialization](https://agentclientprotocol.com/protocol/v1/initialization)）。v2 于 2026-11-20 进入 Preview，官方建议保持 opt-in、与 v1 并存，且 Preview 尚不含远程 transports 和完整的 prompt steering/queueing（[ACP v2 Preview](https://agentclientprotocol.com/announcements/acp-v2-preview)）。
- `session/set_model` 从未稳定，已于 2026-06-01 从协议产物移除；模型、推理强度、mode 等优先走 Session Config Options（`category: "model" / "model_config" / "thought_level" / "mode"`，`session/set_config_option`），旧 `session/set_mode` 进入弃用过渡（[RFD Updates](https://agentclientprotocol.com/rfds/updates)、[Session Config Options](https://agentclientprotocol.com/protocol/v1/session-config-options)、[Session Modes](https://agentclientprotocol.com/protocol/v1/session-modes)）。`session/options` 与 setup 上的初始 `configOptions` 已于 2026-12-15 标记 Completed（[RFD Updates](https://agentclientprotocol.com/rfds/updates)），但实际接入仍须按目标 agent 能力位与返回的完整 `configOptions` 校验，因为选项可能被忽略或联动变化。
- 稳定 ACP 传输**只有 stdio**（JSON-RPC 一行一条 UTF-8 消息）；Streamable HTTP / WebSocket 仍处 RFD 阶段、未进稳定规范，其修订记录经历过 Active/Draft 流程阶段调整（[Transports](https://agentclientprotocol.com/protocol/v1/transports)、[Transport RFD](https://agentclientprotocol.com/rfds/streamable-http-websocket-transport)）。Proxy Chains 也在 `unstable_proxy_chains` feature 后，Rust SDK 有实现与参考 conductor（[Proxy Chains RFD](https://agentclientprotocol.com/rfds/proxy-chains)）。

### 3.6 omp 作为主力 harness 时的双通道策略

【来源事实】omp 原生提供 `omp acp`（stdio ACP v1）与 `omp --mode rpc` / `rpc-ui`：

- `omp acp` 官方文档确认支持创建、列出、加载、恢复、fork、关闭会话，接受 image/embedded context，支持 stdio/HTTP/SSE MCP；若客户端声明 fs/terminal 能力则走客户端，否则自行落盘/执行；只连接 ACP 请求传来的 MCP servers，不加载 omp 自己的 MCP 配置（[omp Editors (ACP)](https://omp.sh/docs/acp)）。源码 `acp-agent.ts` 返回 `protocolVersion: 1`、`loadSession: true`、list/resume/close 与 unstable `fork` 能力，`configOptions` 暴露 `mode`、`model`、`thinking`（[acp-agent.ts](https://github.com/can1357/oh-my-pi/blob/main/packages/coding-agent/src/modes/acp/acp-agent.ts)）。
- ACP 模型下，`protocolSessionId`（ACP handle）与底层持久 session 的 `session.sessionId` 分开保存；当扩展调用 `ctx.newSession` 替换持久会话时，omp 通过 `~/.omp/agent/acp-session-handles.json` 记录 handle → 新持久 session 的映射，保证以后 `load/resume` 原 handle 能打开新会话。omp 还实现了与 Claude/Codex ACP adapter 一致的 `_meta.steering.supported` 与 `_session/steering` 扩展：它只向**正在运行的**会话注入 steering/follow-up，空闲会话返回 `promptRequired` 由客户端自己发起 prompt（[acp-agent.ts](https://github.com/can1357/oh-my-pi/blob/main/packages/coding-agent/src/modes/acp/acp-agent.ts)）。
- RPC 比 ACP 多出的关键宿主能力包括：`steer / follow_up`、`prompt_result`（agent 已答完）与 `session_settled`（后台 job/subagent 不再能唤醒 session）的区分、`set_host_tools` 宿主直接工具回调、`set_host_uri_schemes` 自定义只读/可写虚拟 URI、`fork / branch / navigate_tree`、分页 `get_messages_page`、`handoff`、`goal` 操作、`set_subagent_subscription` 与 `get_subagent_messages / steer_subagent`、RPC v2 大帧分块（[omp RPC](https://omp.sh/docs/rpc)）。

【推论建议】

- **ACP v1 作为跨 harness 公共基座**：统一 `initialize`、`session/new/load/resume/prompt/cancel`、`session/update`、`request_permission`、`fs/*`、`terminal/*`、MCP 注入和 `configOptions`。自定义 omp 客户端若要收 ACP 子会话事件，需自行声明 `subagents` 并处理 child 限制；omp 当前源码中的本地 `ClientCapabilities`/`SessionUpdate` 类型子集较精简，对 compaction、subagent_update 等新稳定更新要实测线级行为，不能只看类型列表。
- **omp 保留原生 RPC sidecar/adapter 作为增强通道**，但同一会话同一时刻只让一个控制器拥有 prompt/steer 写入权，避免 ACP 进程与另一个 RPC 进程同时写同一个 session JSONL。omp 官方会话格式文档明确说 “omp is the only writer it expects”，并发写会导致分支分叉或续写到新文件；检查归属可用 `omp session lease`（[Session format](https://omp.sh/docs/session-format)、[Sessions](https://omp.sh/docs/sessions)）。
- 若希望少维护一层双协议，优先把 RPC sidecar 用于**单进程同会话增强**（例如通过 MCP 包装 host tools/uri schemes，或在自有 Bun 进程中用 omp SDK），不要无隔离地外部读写正在运行的 JSONL。

---

## 四、持久执行与自治安全边界

### 4.1 Durable execution 的正确借鉴方式

| 方案 | 【来源事实】机制 | 对工作台的适用点与代价（【推论建议】） |
| --- | --- | --- |
| **Temporal Workflows**（[Workflows 文档](https://docs.temporal.io/workflows)） | Workflow 代码发出 Commands、接收 Events，完整有序记录进 **Event History**。崩溃恢复时不只是恢复内存快照，而是从函数开头重跑 workflow 代码、用历史中的已记录事件结果重建状态（已缓存时不一定从头），因此重放必须做相同决策，不能直接调 `Date.now()`、随机数或未记录的网络请求；时间与 timer 要用 workflow API。外部 API、数据库、LLM 调用、文件 I/O 应放在 **Activity** 中，Activity 结果记入历史后 replay 不再重算。 | Temporal 解决“确定性编排代码 + 非确定性副作用步骤”的崩溃恢复、timer、重试与长周期状态，适合大规模多节点调度。但对个人本地优先工作台，引入 Temporal Server、worker、命名空间、确定性代码约束和运维升级成本较重；且不能把带随机决策的 LLM agent loop 原样塞进 workflow 代码重放，必须把每次模型调用当 Activity/外部步骤，状态转移显式化。 |
| **Restate Durable Execution**（[官方文档](https://docs.restate.dev/concepts/durable_execution)） | 用 journal 记录每个步骤（服务调用、DB 更新、timer、副作用）及结果，崩溃重放 journal 跳过已完成步骤；handler 可指数退避重试，请求头带 idempotency key 可去重并返回首次结果；flow control 支持按 scope 限制并发以封顶 AI 调用成本；单二进制 Rust Server 或 HA 集群，配嵌入式 K/V 状态。 | 比写确定性 workflow DSL 更接近普通服务代码，适合未来多机执行/HTTP 任务网关。但当前仍多了一个有状态服务组件；第一阶段如果所有执行都在一台 Mac 上，用 SQLite 即可拿到 80% 收益。 |
| **轻量 SQLite 事件账本 + 状态机 + transactional outbox/inbox** | （【推论建议】综合 Temporal/Restate 原理与本地需求）单写者 WAL SQLite 表：`events`、`run_state`、`steps`、`session_bindings`、`artifacts`、`jobs`、`outbox`、`inbox_dedup`、`leases`、`budget_ledger`。状态转换与 outbox 命令在同一事务提交；外部 worker 拉取 outbox 执行，回执用 `inbox` 唯一键去重。 | **推荐第一版采用**。零额外常驻数据库服务，天然支持本地检查点、备份和单机崩溃恢复；但 SQLite 不会自动赋予外部命令“恰好一次”语义，必须由下面的幂等与对账协议补齐。未来只有出现多机高可用 worker 调度、跨机持久 timer 或每秒大量并发任务时，才迁移/接入 Temporal 或 Restate。 |

### 4.2 Checkpoint、幂等与“不知道上次做到哪了”

【推论建议】长任务最危险的时刻不是进程立刻报错，而是**副作用已经发生但确认消息丢失**。规范与源码依据：

- ACP v1 的 `session/prompt` 没有稳定的 `idempotencyKey` 参数；`idempotencyKey` 是 v2 Preview 才有的机制（[ACP v2 Preview](https://agentclientprotocol.com/announcements/acp-v2-preview)、[Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)）。因此工作台重发 `session/prompt` 可能真的插入第二条用户消息并触发第二轮工作。
- omp 会话文档建议 abrupt stop 后检查标记为 `interrupted` 的会话、阅读 pending-tool 警告，并**在重跑命令前确认外部副作用**（[omp Sessions](https://omp.sh/docs/sessions)）。

具体落地规则（【推论建议】）：

1. **三层 checkpoint**：
   - 事件游标 checkpoint：每处理一批事件更新 `lastPersistedEventSeq`，成本极低；
   - 里程碑状态 checkpoint：每个 step 结束时原子写入状态机状态 + 计划版本 + git commit/patch（含未跟踪文件清单）+ 验证证据引用 + 原生 session 文件路径与 branch leaf 标识；
   - 环境 checkpoint：仅对耗时环境做快照（如 Android emulator snapshot、依赖缓存卷、模拟器已安装 build 标识），iOS 模拟器状态优先靠可重复安装构建产物恢复，而非依赖内存快照。
2. **outbox/inbox 与 fencing lease**：
   - 每条外部命令生成确定性的 `commandId = hash(taskId, stepId, attemptGeneration, logicalAction)`；outbox 表持久化后再发送；
   - 每个 worktree 同一时刻只允许一个 active writer lease，lease 带单调递增 `generation`（fencing token）；旧 worker 醒来提交结果时若 generation 已过期，结果只能存档为孤儿证据，**不能更新权威状态或自动合并代码**；
   - 心跳 + lease TTL 检测假死，但 lease 超时后接管前必须先确认旧进程/子进程已停止或已被隔离，避免两个进程同时写代码。
3. **外部副作用分级幂等**：
   - 可安全重试：读文件、搜索、只读 lint（无副作用缓存外写）、拉取 artifact；
   - 需去重/先查后做：创建 PR（按 head branch 查询已有 PR）、发评论（嵌入唯一 handoff/run marker 并先查重）、上传 artifact（按内容 hash）、安装依赖到任务私有缓存；
   - 不可盲重试：通用 `bash` 脚本、`git push`（非 fast-forward 或远端分支已被改）、删除文件、模拟器内不可逆点击。超时或断线后先读取现场（`git status/log`、PR 列表、模拟器当前页面、进程列表）再决定补偿或继续，绝不“超时就把整个 shell 命令再跑一遍”。
4. **Prompt 对账协议**：发送 prompt 前落库 `promptIntent(localPromptId, sessionBindingId, payloadHash, status='sending')`；若发送后连接断开且没拿到响应，重连后先 `session/load`（若支持）或读取原生 session 尾部消息（omp 可通过只读分页接口/`message_end` 核对，注意未持久化流式增量限制），确认用户消息是否已进入历史；只有确认未进入时才重发。取消时必须按 v1 规范给所有 pending `session/request_permission` 回 `cancelled` outcome，并把未完成 tool call 标为 cancelled（[Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)）。

### 4.3 预算、终止条件与停滞检测

【来源事实】可用的现成信号与教训：

- ACP `usage_update` 报告当前上下文 `used / size` 与可选累计 `cost`（`amount / currency`）；`session/prompt` 有 `max_tokens` 和 `max_turn_requests` 等 stop reason（[Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)）。ACP 子会话文档特别规定：父会话 `cost` 已包含后代成本，**客户端不能再把子成本加到父成本上**，而未知成本不等于 0（[Subagents](https://agentclientprotocol.com/protocol/v1/subagents)）。若 agent 不报 cost 或 cost 不完整，工作台要用自有 token 估算/模型价目表记账，并标记估算值。
- omp 已有的预算护栏可作参数参考：子 agent 默认 `task.maxConcurrency: 32`、`task.maxRecursionDepth: 1`、`task.softRequestBudget: 200`（1.5 倍预算时停止并取部分发现），但 `task.maxRuntimeMs` 默认 `0`（无 wall-clock 上限）（[omp Subagents](https://omp.sh/docs/subagents)）。Advisor 有 `immuneTurns` 冷却、`maxNotesPerUpdate` 预算、重复 note 去重、强制继续严重度门槛，以及工具重复调用 loop guard；advisor 连续失败 backlog 有重试/丢弃/暂停上限（[advisor-watchdog.md](https://github.com/can1357/oh-my-pi/blob/main/docs/advisor-watchdog.md)）。这些机制说明“ reviewer/advisor 必须有去抖、预算和冷却”已在真实 harness 中被验证必要。

【推论建议】工作台应在 host 层设置互相独立的硬预算（不依赖模型自觉）：

- **资源维度**：wall-clock deadline、总成本上限、总输入/输出 token 上限、单 turn 模型请求上限、工具调用次数、单命令超时与输出字节上限、并发 job/subagent 数、递归深度上限。无人值守运行必须把 omp `task.maxRuntimeMs` 等默认“无限”项显式改为有限值。
- **递归成本归集**：自建按 `rootRunId` 聚合的真实账本，区分“直接消耗”和“含后代总计”，展示时避免重复相加。
- **停滞/无进展检测（No-progress detector）**：滑动窗口看最近 K=3–5 个逻辑迭代是否产生可验证进展，而不是只看模型还在输出 token：
  1. **代码进展**：工作树内容 hash / diff 是否变化，还是同一文件在 A→B→A 间振荡（维护最近 N 个 tree/diff hash 环检测）；
  2. **验证进展**：失败测试集合是否缩小、是否出现新通过测试或新的有效失败；若连续多轮出现**相同 failure signature hash**（规范化异常类型、消息模板、栈顶帧），视为未突破；
  3. **动作重复**：规范化 `(toolName, canonicalArgsHash)` 高频重复（排除正常的有限次轮询），或连续多次读同一未变文件区间；
  4. **评审收敛**：reviewer 连续两轮提出的问题经规范化/语义聚类后没有新的阻断问题，或者同一问题被 writer 反复标记已修但仍复现。
- **分级干预阶梯（自我修正上限）**：
  - 第 1 次停滞：向主 agent 注入紧凑的“失败指纹 + 已排除假设 + 必须更换验证/实现策略”提示；
  - 第 2 次停滞：强制做一次不同形式的诊断（如先写最小复现测试、读运行日志/LLDB/布局层级，而非继续盲改 UI），或调用一次 Smart Friend 顾问；
  - 第 3 次停滞：回退代码到上一个**已验证 checkpoint**（保留失败证据，不抹除账本），做一次 bounded replan；
  - 仍不收敛：终止为 `stagnated` / `budget_exhausted`，生成可审阅的诊断报告和续跑胶囊，绝不无限循环。
  - 建议默认硬上限（可调）：每个里程碑 **3 轮 verify-fix 外循环**、**2 轮无新阻断问题的 review-fix**、每个平台期 **1 次 replan**；任何外循环都不因模型说“应该好了”而豁免最后一次确定性 gate。

### 4.4 分级自治、审批策略与隔离

**审批不是沙箱，ACP 权限请求也不是强制边界。**【来源事实】ACP 官方安全文档明确写道：Agent 以其进程权限运行，ACP 本身不做沙箱；permission requests 是 advisory，Agent 自己执行操作并负责遵守决定；Agent 发起权限请求也不能替代 Client 自己对 `fs/*`、`terminal/*` 的检查（[ACP Security](https://agentclientprotocol.com/protocol/v1/security)）。`allow_always` 的范围和期限由 **Agent 自己**记忆与解释（[Tool Calls](https://agentclientprotocol.com/protocol/v1/tool-calls)）。

omp 侧也有必须注意的规则（【来源事实】）：

- 默认配置层 `tools.approvalMode` 是 `yolo`，但 ACP 会话若没有显式 yolo opt-in，会把未匹配的 `bash` 与删除/移动类操作送到编辑器权限提示；headless 无 UI 下需要 prompt 的调用会 fail closed（[omp Approvals](https://omp.sh/docs/approvals)）。
- `bash.patterns` 只管 `bash` 工具，`eval` 可以另起 shell 子进程绕过 bash pattern；自定义工具默认 `exec` 层，MCP 工具默认 `write` 层；worktree 隔离只分离文件修改，不是安全沙箱，子 agent 仍能联网；子 agent 以无人交互方式运行，逐工具 prompt 会失败关闭（[omp Approvals](https://omp.sh/docs/approvals)、[Subagents](https://omp.sh/docs/subagents)）。

【推论建议】工作台的自治分级由**自己的策略引擎**执行，不交给模型自评：

| 自治级别 | 允许自动执行的动作（在任务隔离环境内） | 需要的门禁 |
| --- | --- | --- |
| **A0 观察/规划** | 读代码、搜索、LSP 查询、读文档、生成计划与 ADR 草案 | 只读策略；外发代码片段到第三方 API 仍受数据策略约束 |
| **A1 工作区实现** | 在专属 worktree/沙箱内写源码和测试、跑项目内格式化/lint/单元测试、编译 debug 包 | 限制路径在 root set 内；禁止改 `.git/hooks`、agent 配置、MCP 配置、审批规则；命令超时与输出限额 |
| **A2 沙箱验证与调试** | 启动任务私有模拟器/模拟设备、安装 debug 包、驱动 UI、抓截图/日志、运行有网络依赖的测试（经 egress allowlist） | 容器/VM/独立模拟器实例隔离；网络域名与端口策略；凭据代理注入短期测试身份，不给宿主个人钥匙串 |
| **A3 有限外部协作** | push 到专用任务分支、创建/更新 Draft PR、回贴测试报告、下载白名单依赖 | 策略预授权 + 作用域限定（指定 repo/branch prefix）；用短期 token；所有外部写入带 run marker 可审计；可配置为“每任务批量批准一次”以减少打断 |
| **A4 高爆炸半径** | merge 主干、生产部署、发布制品、删非任务目录、改宿主机安全配置/钥匙串/审批策略、付费/发外部消息给非测试对象 | **默认硬拒绝或必须真人显式批准**；不允许用 `allow_always` 永久放宽；双人/二次确认按项目策略配置 |

策略实现要点（【推论建议】）：

- 在工作台实现 ACP Client 时，`session/request_permission` 接策略引擎而非一律转发弹窗；匹配依据是结构化 `command + args + cwd + 解析后的真实路径 + env 键 + tool kind`，**不能只看 title / option name**（ACP 规范安全节也明确这么说）。
- 对 `fs/write_text_file` 和 `terminal/create` 做真实路径解析（处理 symlink 与 `..`），校验在 `[cwd, ...additionalDirectories]` 内。ACP 规范特别强调 root set 只有配合沙箱才能约束 shell 命令（[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)、[File System](https://agentclientprotocol.com/protocol/v1/file-system)）。
- 无人值守策略：不为了省事全局传 `--yolo` 到宿主机裸跑；而是把工作台 client 的权限 handler 配置成“策略内自动 allow_once、策略外自动 reject 并返回可操作的拒绝原因（让模型换路径或停止）”，同时底层用 OS 容器/沙箱做第二道防线。需要模型询问人类时走 ACP `elicitation/create` 或工作台例外收件箱，并设**超时与默认策略**：达到截止时间仍未回答就安全暂停到 `blocked_human`，而不是让 turn 永久挂起（[ACP Elicitation](https://agentclientprotocol.com/protocol/v1/elicitation)）。omp ACP 只有在客户端声明 `elicitation.form` 时才启用交互式 prompts（源码 `acp-agent.ts`），宿主可按自治档位决定是否声明。

隔离技术选型（【推论建议】）：

- **通用代码执行**：macOS 上优先考虑轻量 VM（如 Virtualization.framework 类方案）或受限容器/沙箱配置；Linux 远程节点用 rootless 容器/微 VM。工作区只挂载本任务 checkout，不挂整个 `$HOME`、不挂 Docker socket、不继承个人 shell profile 与云凭据环境变量；网络默认拒绝或经代理白名单。扩展/自定义工具若在 host 进程内跑（omp 官方文档明确扩展与宿主同权限、无沙箱，[Extension authoring](https://omp.sh/docs/extension-authoring)），不可信项目必须禁自动加载项目扩展或用 `--untrusted-project` 类机制，并且把执行放到 worker 进程。
- **iOS 的特殊性**：Xcode 与 iOS Simulator 依赖 macOS 宿主，Linux 容器无法替代。远程 iOS 执行需要 **macOS runner 池**；每个并发任务使用独立 worktree（或 CoW 副本）、独立 `DerivedData` 路径、独占的模拟器设备 UDID（克隆/新建→启动→安装→测试→按策略 erase/回收），避免两个任务抢同一个 Simulator 实例。可以使用宿主机进程隔离（模拟器服务按设备隔离）+ 受限用户/沙箱 profile，而不是幻想把 iOS 构建放进普通 Linux Docker。参考 Apple 模拟器工具链文档（[Xcode simulators](https://developer.apple.com/documentation/xcode/running-and-debugging-your-app-on-simulated-devices)，本次作为平台工具入口引用，未展开抓取）。
- **Android 的特殊性**：每个并行 job 使用独立 AVD 或不同 emulator `-port`、独立 `ANDROID_AVD_HOME`/临时 data 分区，测试前用干净 snapshot 或 wipe-data 恢复基线；远程 Linux 节点需配置 KVM/硬件加速或专用设备池（[Android emulator command-line](https://developer.android.com/studio/run/emulator-commandline)，平台工具入口引用）。

### 4.5 Verification Gate：自我修正循环靠什么闭环

【推论建议】将验收拆成四层，全部绑定代码版本并作为证据入账：

1. **机械静态与构建门**：编译、类型检查、lint、架构依赖规则（如 Codex 案例中的自定义 linter/结构测试）、格式化检查。失败输出结构化 diagnostic（文件、行、规则 ID），给模型只看聚合摘要，完整日志存 artifact。
2. **单元/集成测试门**：优先由 agent 为新行为补可失败的测试（先证明测试能抓住缺陷，再实现修复），再跑相关测试与全量回归。测试命令必须从项目 wrapper/配置解析，不硬编码假设 Gradle task 名。测试重试仅限明确识别的环境抖动，最多 1–2 次且记录“原始失败 + 重试通过”，**绝不能把 flake 重跑到绿后隐藏第一次失败**。
3. **真实 UI/设备验证门（iOS / Android 核心差异化）**：
   - 通过 MCP 暴露标准化移动验证工具（或包装现有 CLI 到统一 job 原语）：`build_and_install`、`launch`、`ui_tree`、`tap_by_id`、`type`、`swipe`、`wait_for_condition`、`screenshot`、`app_logs`、`crash_reports`、`reset_environment`。优先按 accessibility identifier / testTag 定位，坐标点击只作补充；
   - 每次验收用例产出“步骤 + 期望断言 + 实际 UI 断言结果 + 关键截图 + 系统/应用日志片段 + crash 状态”的证据包。截图与视图树给 reviewer 模型看，原始大图走 artifact URI；
   - 对 iOS 同时收集应用日志与系统 crash report，对 Android 收集 `logcat` 与 ANR/tombstone 线索；UI 上“看起来出现了”不等于状态正确，尽量同时断言可观察状态或后端假服务收到的请求。
4. **独立语义验收门**：干净上下文 reviewer 根据原始验收标准、diff、测试结果与 UI 证据判断是否满足需求与是否引入越界改动；它只能提出带证据的 findings，不能替代编译/测试退出码。最终通过条件写成确定逻辑：`buildOk && requiredTestsOk && requiredUiScenariosOk && blockingReviewFindings == 0 && evidence.gitSha == currentHeadSha`。只有满足这条逻辑，状态机才进入 `ready`（是否自动 merge/push 再由 A3/A4 策略决定）。

---

## 五、MCP、ACP、A2A 各自解决什么，第一版引入哪些

### 5.1 三者不在同一层

| 维度 | MCP（Model Context Protocol） | ACP（Agent Client Protocol） | A2A（Agent2Agent） |
| --- | --- | --- | --- |
| 核心关系 | Agent（作为 MCP client）↔ 工具/数据服务（MCP server） | Client（编辑器、工作台或另一个编排程序）↔ Coding Agent 会话 | 外部 Client Agent / 编排方 ↔ 独立、黑盒 Remote Agent |
| 一句话定位 | 给 agent **工具和上下文资源** | 驱动 agent **交互式会话、流式 UI、工具展示与权限请求** | 把**长任务委派给拥有独立推理/执行环境的 agent**，拿回任务状态与产物 |
| 核心对象 | Tools、Resources、Prompts、Content；tool arguments/results；progress/elicitation 等（依版本协商） | `initialize` capabilities；Session（`sessionId`）；Prompt Turn；Tool Call（含 diff、terminal、status）；Plan；Permission；Mode/Config；Subagent child session | Agent Card（skills、endpoint、capabilities、auth 声明）、Task（ID 与生命周期）、Message / Part、Artifact、`contextId` |
| 状态与上下文 | MCP server 暴露工具/资源供 agent 按需拉取；不负责承载编辑器里的会话历史回放语义 | 会话属于某个 Agent，支持会话内上下文连续、可选 `load` 回放或 `resume` 附加；**不支持跨 harness 迁移内部上下文** | `contextId` 是服务端生成的分组 ID，用来把一系列相关 Task 归组；**不意味着调用方能读取或导入远端 agent 的内部记忆与 transcript** |
| 发现与契约 | client 连接 server 后 `list` 工具/资源等；工具 schema 由 server 提供 | 启动时 `initialize` 协商 protocolVersion、capabilities、authMethods；静态进程/命令配置或 Registry 分发 agent | HTTP 暴露 Agent Card 描述技能、端点和认证要求，面向跨平台发现 |
| 人在回路/权限 | 工具返回结果或请求 elicitation，具体审批 UI 由 host 实现 | 一等公民 `session/request_permission`、client `fs/*` 与 `terminal/*` 能力、流式 diff/plan/tool call，专为持续参与的 client 设计 | 面向跨网络任务委派与异步状态同步，远端 agent 内部循环通常对调用方黑盒 |
| 传输与异步 | stdio、Streamable HTTP 等（按 MCP 版本规范；SSE 旧传输已被取代） | 稳定版仅 stdio JSON-RPC 2.0；远程 HTTP/WS 仍在 RFD | HTTP(S) JSON-RPC 2.0，支持普通请求/响应轮询、SSE streaming、webhook push notification |

依据 URL（【来源事实】）：

- ACP 官方 `related-protocols` 直接给出这张分工图：MCP 给 agent 工具与数据，ACP 连接 client 与该 agent（大多数 ACP Agent 本身也是 MCP client），Client 在 `session/new` 传 MCP servers 给 Agent 直连，Client 也可以通过自带 MCP server 给模型提供工具；A2A 面向委派独立 agent（常为不同主体运行），A2A agent 发布 Agent Card、接收任务并独立完成后返回结果与 artifacts。**该页还明确说**：Client 不必是编辑器，一个 agent 也可以充当 ACP Client 去驱动其他编码 agents（[ACP and other protocols](https://agentclientprotocol.com/get-started/related-protocols)）。
- A2A 官方核心概念页确认：Remote Agent 对 client 是 **opaque（黑盒）**，内部 workings、memory、tools 保持隐藏；提供 Agent Card、Task、Message/Part、Artifact、`contextId`、轮询/SSE/webhook push 和标准 HTTP 认证（凭据走 HTTP headers，不放在业务消息体里）（[A2A Key Concepts](https://a2a-protocol.org/latest/topics/key-concepts/)，完整规范入口 [A2A Specification](https://a2a-protocol.org/latest/specification/)）。
- MCP 规范按日期版本演进并协商版本（ACP 当前文档链接的 MCP 版本为 [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/index)）；落地时应固定客户端支持的规范版本并按对端协商结果处理，不硬编码最新草案特性。

另外注意名字撞车：IBM BeeAI 早期也叫 ACP（Agent Communication Protocol），用于 agent 消息通信，2025-08 已合并进 Linux Foundation 的 A2A 并归档仓库。本报告与用户所指的 ACP 是 Zed 发起、现由 `agentclientprotocol` 组织维护的 **Agent Client Protocol**（[ACP related protocols](https://agentclientprotocol.com/get-started/related-protocols)）。

### 5.2 为什么第一版应是“内部同步协议 + ACP + MCP”，不引入 A2A

【推论建议】

1. **UI ↔ 工作台 Core：用自定义版本化 WS/IPC 协议，不强行套 ACP**
   - 工作台 UI 要展示的不只是单个 coding agent 的对话流，还包括跨 harness handoff、任务 DAG、预算/停滞状态、证据库检索、diff 合并视图、审批策略配置、多执行节点在线状态、模拟器实时画面等。
   - ACP 的 session/update 很适合作为**某个 harness 会话的输入事件源**，但不是工作台全局 UI 协议。自定义内部协议采用 `{ protocolVersion, eventSeq, runId, type, payload, _meta }` 与“快照 + 增量 patch / resync on seq gap”，正好落实 Stencil 的“Views are projections”。ACP Proxy Chains 的中间件思想可借鉴（在核心与 harness 之间做上下文注入、策略过滤、artifact 落盘），但第一版不必实现其 unstable wire 协议（[Proxy Chains RFD](https://agentclientprotocol.com/rfds/proxy-chains)）。

2. **工作台 Core / 本地执行节点 → 编码 Agent：ACP v1 为主，原生 adapter 为辅**
   - ACP 已经覆盖跨 harness 最痛的标准化点：不用为 Claude、Codex、Gemini、OpenCode 等分别重写一套会话流 UI 解析器；`configOptions` 统一模型/思考档位/mode 选择，`session/update` 提供 plan/diff/tool/usage 等查看器数据，`session/request_permission` 给策略引擎接入点，`mcpServers` 能把工作台自己的工具注入所有兼容 agent。
   - 用能力探测和 adapter profile 管理差异。omp 作为主力时额外支持原生 RPC/SDK adapter（`steer`、`session_settled`、`get_messages_page`、原生 `fork/branch`、`handoff`、host tools/URI schemes、goal/subagent 控制），解决 ACP v1 尚未标准化或目标 agent 尚未实现的控制动作。未来 v2 稳定后，可在 adapter 内按连接协商双栈，而不影响工作台领域模型。

3. **工作台给 Agent 的共享能力 → MCP**
   - 上下文胶囊查询、artifact 读写、证据记录、计划协同、移动设备验证工具、沙箱浏览器/日志查询等都通过 MCP 暴露，所有支持 MCP 的 ACP agent 都能复用。MCP 调用是“模型决定何时调用的工具/资源接口”，不会自动进入每轮模型上下文，天然符合渐进披露。
   - 注意远程/多进程下的 MCP 位置：`session/new` 中 stdio MCP 的 `command` 是在 **agent 所在机器**启动的绝对路径；HTTP MCP 的 `url` 是 agent 所在环境能访问到的地址。因此远程 worker 节点应在该节点本地启动 MCP sidecar（stdio）或暴露带鉴权的节点内网/loopback 转发地址，并把任务级权限 token 绑定到 MCP 连接，而不是把宿主 Mac 的 `/Users/...` 路径发给远端 Linux agent（[ACP Session Setup — MCP servers](https://agentclientprotocol.com/protocol/v1/session-setup)）。MCP `env`/`headers` 里是凭据，禁止写入事件账本、session updates、`_meta` 或日志（同页安全节）。

4. **为什么第一版不做 A2A**
   - 你的多 agent 场景主要是**你自己控制的本地/远程编码 harness**，工作台需要深度观察工具调用、转发 diff、处理审批、控制 cwd/终端、随时 steer/cancel、并在会话中断后接管。ACP 正好提供这种“client 持续参与”的控制面；ACP 官方也明确允许一个编排程序/agent 充当 ACP Client 驱动多个编码 agents。
   - A2A 的核心抽象是 opaque remote agent + Agent Card + Task/Artifact。引入它不能替你解决跨 harness 上下文迁移（`contextId` 不能导出远端内部上下文），反而在第一版增加服务发现、Agent Card 维护、Task 状态映射、SSE/webhook 基础设施、跨主体 OAuth/身份传播和第二套进度模型两套并行的问题。
   - 企业指南同样建议：当远端只是一个能力/工具时用 MCP；只有远端真正拥有自己的推理/规划、作为合作 agent 伙伴跨边界工作时才用 A2A（[Salesforce Interoperability Guide](https://www.salesforce.com/eu/agentforce/resources/interoperability-guide/)）。
   - **触发引入 A2A 的明确条件**：未来要接入不属于你运维的第三方专业 agent 云服务（对方自己管理沙箱、模型与凭据，只按任务/产物交付）、需要跨组织服务发现与标准 webhook 长任务回调时，再把 A2A 放在**远程专家节点边界**上：工作台 orchestrator ↔（A2A）↔ 远端专家服务 ↔（该节点内部 ACP）↔ 它自己的编码 harness。内部本机/自有远程节点仍走 ACP + MCP。

### 5.3 为未来远程执行预留的正确分层

【推论建议】既然稳定 ACP 目前只有 stdio，远程执行第一版不要自造一个公开裸 ACP-over-WS 就声称兼容标准：

```text
Workstation UI
   │  内部版本化 WS/JSON-RPC（eventSeq + snapshot/patch + 本地认证）
   ▼
Workstation Control Plane (host/Mac)
   │  Run 状态机、SQLite Journal/Outbox、Policy Engine、Context/Artifact Store、MCP 网关
   │  自有受信节点通道（Agent Node 主动 outbound WSS/gRPC，mTLS 或短期节点令牌）
   ▼
Remote Agent Node Daemon（Mac for iOS，Linux/Mac for Android/通用代码）
   ├── ACP Client ──stdio JSON-RPC──► `omp acp` / 其他 ACP coding agent 子进程
   ├── Native Adapter ──stdio NDJSON──► `omp --mode rpc`（可选增强通道，单会话单写者）
   ├── Sandbox / Job Supervisor ──► 容器/VM/worktree/模拟器/AVD（可强杀进程组、限额、截断）
   └── 本地/节点内 MCP 启动器 ──► 上下文/证据/设备验证 MCP servers（任务级短期凭据）
```

这样做的好处是：Agent Node 只接收工作台签发的、有范围和有截止时间的工作请求，上传增量事件与 artifact hash；本地 ACP 生命周期、stdio 背压、子进程信号和模拟器资源全在同一台机器闭环。未来官方 Streamable HTTP/WS transport 稳定后，只需替换 Node Daemon 内部或边界的一段 transport adapter，工作台的事件账本、策略、上下文胶囊与验证门都不必重写。

---

## 六、给本工作台的 10 条直接设计规则

以下全部为 **【推论建议】**，依据是前文对应的【来源事实】与主会话已核实的 omp / ACP / Paseo / T3 事实：

1. **先建工作台自己的单一权威账本，再谈多 agent。** 所有运行状态、计划版本、权限裁决、diff、测试证据、预算、handoff 游标都从持久事件流导出；UI 和 prompt 都是 projection。禁止把 todo、预算、子任务状态只放在扩展闭包或 UI 内存里。同一会话目录同一时刻只允许一个 writer lease 和单一生成代际（参考 [Stencil Playbook](https://stencil.so/blog/harness-playbook)、[omp Session format](https://omp.sh/docs/session-format)）。

2. **第一版协议边界固定为：内部 WS 同步 + ACP v1 驱动会话 + MCP 提供工具/上下文。** 不要第一版同时引入 A2A；不要依赖未稳定的 `session/fork`、ACP v2 Preview、远程 HTTP/WS RFD 或 Proxy Chains 作为核心正确性前提。ACP 会话 ID 一律视为 `(agentInstance, sessionId)` 作用域内句柄，跨 harness 绝不复用（[ACP related protocols](https://agentclientprotocol.com/get-started/related-protocols)、[Session Setup](https://agentclientprotocol.com/protocol/v1/session-setup)）。

3. **omp 采用“ACP 公共通道 + 原生能力补差”，但严守单写者。** ACP 负责跨 harness 会话/流式事件/权限/模型选项；omp 的深度 steering、`session_settled`、原生 fork/branch、消息分页、handoff 与后台子 agent 观测用受控的 omp RPC/SDK adapter 补齐。不要用外部进程同时写另一个活跃 ACP 会话的 JSONL；扩展 `_session/steering` 只用于运行中会话（[omp ACP](https://omp.sh/docs/acp)、[omp RPC](https://omp.sh/docs/rpc)）。

4. **跨 harness 迁移走“结构化胶囊 + delta 游标 + MCP 按需回读”，不走全量回放。** 胶囊必须包含原始验收标准、ADR 决策及版本、git base/head、文件所有权、剩余计划、近期关键错误、已排除假设和证据 URI；实现 T3 式 `delta_since_target_last_seen` 与 `pending/injected/inline` 去重状态机（比 Paseo 最近 N 条文本摘要更可靠），但始终保留完整硬约束校验。跨 harness 不复制 signed/encrypted thinking 块，不把原生 JSONL 直接当新 agent 输入（[omp Session format](https://omp.sh/docs/session-format)、[Anthropic Context Engineering](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents)）。

5. **代码写入默认串行：一个主 writer + 只读并行 scout + 干净上下文 reviewer + 可选强模型顾问。** 主 writer 持有用户原始意图并过滤 reviewer 建议；reviewer 看验收契约、diff 与验证证据而不共享 writer 的自我合理化过程。只有接口和文件所有权清晰可分时才派并行实现 worker 到隔离 worktree，由唯一集成者合并验证。不要建非结构化 agent 群聊（[Cognition 2025](https://cognition.ai/blog/dont-build-multi-agents)、[Cognition 2026](https://cognition.ai/blog/multi-agents-working)）。

6. **把工作台控制面写成显式、持久化的 Yield Governor / Director 状态机。** Plan、Goal、Verify、Review 的续跑/让出规则统一进入 host 状态机，明确优先级与互斥，不依赖 omp interactive 模式下的 Goal 自动续跑或插件私有 mutex。`VerifyBeforeYield` 必须调用真实构建/测试/UI 工具而非提示词祈祷；任何 `ForceTool`、续跑和 replan 都有次数上限（[Stencil Directors](https://stencil.so/blog/harness-playbook)）。

7. **把“完成”定义为绑定最终代码 SHA 的外部证据包，并把自我修正关进硬预算与停滞断路器。** 通过条件 = 构建/静态检查通过 + 必需单测通过 + 必需的 iOS/Android 模拟器 UI 场景断言通过且有截图/日志证据 + 无阻断 review findings + 证据 `gitSha == currentHead`。默认外循环上限（如每里程碑 3 轮 verify-fix、2 轮收敛 review、1 次平台期 replan）与 diff 振荡、重复动作、同失败指纹检测联动；ACP 父会话 cost 已含后代，未知成本不当 0（[OpenAI Harness Engineering](https://openai.com/index/harness-engineering/)、[ACP Subagents](https://agentclientprotocol.com/protocol/v1/subagents)）。

8. **权限策略放在工作台与 OS 沙箱两层，不在模型提示词层；审批是 advisory，沙箱才是 enforcement。** 用 A0–A4 自治分级：沙箱内读/写/测试/模拟器自动做，专用任务分支 push/建 Draft PR 可按策略预授权，merge/部署/密钥/改配置永远人工或拒绝。在 `request_permission` 和 `fs/terminal` handler 内检查真实路径、完整命令参数与 env，不把 `allow_always` 跨任务无限继承；headless prompt 宁可拒绝并反馈原因也不挂死。同时防止 `eval` 绕开 `bash` 规则、项目扩展与 hook 投毒（[ACP Security](https://agentclientprotocol.com/protocol/v1/security)、[omp Approvals](https://omp.sh/docs/approvals)）。

9. **持久执行先用 SQLite WAL + 状态机 + transactional outbox/inbox + 幂等对账，不急着上 Temporal/Restate 集群。** 发送 prompt 或执行 shell 前先持久化 intent 与确定性 `commandId`；断线/崩溃后先恢复现场（查消息是否已插入、`git` 状态、已有 PR、模拟器当前状态、lease/进程是否存活）再补偿或继续，绝不盲目重放有副作用的 `bash` 或重复 prompt。保留完整事件历史用于审计和 UI，按模型窗口做工具结果清理与有损摘要但从不删账本（[Temporal Workflows](https://docs.temporal.io/workflows)、[Restate](https://docs.restate.dev/concepts/durable_execution)、[ACP Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)）。

10. **把 iOS/Android 验证环境做成“可编排、可复位、可观测”的一等基础设施，并为远程执行保留节点代理边界。** 每个并行任务绑定独立 worktree 与独立模拟器/AVD 实例、独立构建目录与端口/日志流；把编译、安装、按 accessibility id 驱动 UI、截图、视图树、崩溃与系统日志封装成统一有界 MCP/job 工具。iOS 放到带 Xcode 的 macOS runner 节点本地跑 `omp acp`（stdio），Android/通用任务可扩展到 Linux/容器节点；工作台与远程节点之间走自有的认证 Agent Node 通道同步事件与 artifact，等官方 ACP 远程 transport 稳定后再平滑替换底层传输（[ACP Transports](https://agentclientprotocol.com/protocol/v1/transports)、[OpenAI Harness Engineering](https://openai.com/index/harness-engineering/)）。

---

> **来源可靠性与使用提醒（供架构评审参考）**
>
> - **最可靠的一手依据**：ACP 官方规范页与 `schema/v1`、官方 RFD Updates/Preview 公告；`oh-my-pi` 当前文档与对应源码文件（`acp-agent.ts`、`connection.ts`、session format 文档）；Temporal/Restate 官方概念文档；A2A 官方概念页；MemGPT 原论文。规范中的 **MUST/SHOULD/MAY** 与“capability omitted = unsupported”可直接作为协议测试断言。
> - **高价值但属于厂商特定经验的工程博客**：Anthropic（multi-agent 15× token、编码并行边界、context engineering）、Cognition（2025 原则与 2026“writes single-threaded”修正）、Manus（KV-cache、mask tools、文件系统外存）、OpenAI Harness Engineering。它们的方法论高度一致，但具体百分比与模型搭配是内部评测/自报案例，不能直接外推到本工作台模型组合；上线前用自有任务集做 20–50 个端到端 eval（构建+测试+UI 证据通过率、人工介入次数、每任务成本与恢复成功率）验证。
> - **最需要警惕的来源类型**：`superagent.sh` 旧框架教程与现安全产品混用的文章；把“超级智能体/硅基员工/1×N 大脑”当技术标准的中文营销稿；DeerFlow/omp² 等项目中“文档写了设计/选项”被误读成“默认开启且崩溃可自动恢复”；以及把 ACP `sessionId`、`session/load`、`_meta` 或 A2A `contextId` 误认为可跨 harness 无缝迁移完整模型上下文的说法。