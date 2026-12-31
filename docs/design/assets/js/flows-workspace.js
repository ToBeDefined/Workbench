// Workspace isolation strategy for single-git and multi-git repositories + ChangeSet delivery.
globalThis.WORKSTATION_FLOWS = globalThis.WORKSTATION_FLOWS || [];
globalThis.WORKSTATION_FLOWS.push({
  id: 'workspace-strategy',
  group: 'workspace',
  title: '单仓 / 多仓工作区隔离策略与跨仓 ChangeSet 交付',
  shortTitle: '单仓/多仓工作区隔离',
  badge: '工作区新方案',
  lead: '不再把“一个任务 = 一个 git worktree”写死：先探测工程拓扑，单仓用轻量 worktree；多仓在统一任务根目录按原始相对路径 relPath 为每个仓各建隔离工作区（保持跨仓相对引用不串回原目录），不能用 worktree 的仓降级为 APFS CoW 快照（混合模式也可）。交付时按 ChangeSet 只为有改动的仓建 MR 并聚合各仓精确 headSha CI。',
  badges: ['relPath 布局不变保引用', 'CoW 快照兜底 worktree 禁用场景', 'ChangeSet 只推改动仓 · 定向自修'],
  width: 1800,
  height: 1170,
  groups: [
    { id: 'gw1', title: '第一步 · 只读探测工程拓扑与读取 `.workstation.yml`（不执行 repo sync、不跟随 symlink 逃逸）', x: 30, y: 16, w: 1740, h: 196 },
    { id: 'gwA', title: 'A · 单仓首选：单仓 git worktree（轻量 checkout，共享 objects）', x: 40, y: 248, w: 390, h: 268 },
    { id: 'gwB', title: 'B · 多仓首选：多仓聚合 worktree（各仓按原 relPath 拼成完整隔离目录树）', x: 465, y: 248, w: 420, h: 268, tone: 'accent' },
    { id: 'gwC', title: 'C · 不能用 worktree 时：reflink CoW 快照（APFS cp -Rc 写时复制）', x: 920, y: 248, w: 420, h: 268, tone: 'warn' },
    { id: 'gwD', title: 'D · 极端写死绝对路径：in-place 全局写锁兜底（显式配置才启用）', x: 1375, y: 248, w: 375, h: 268, tone: '' },
    { id: 'gw4', title: '交付层 · ChangeSet 跨仓变更集与 GitLab 多 Draft MR 聚合 CI（全程绝不自动 merge）', x: 30, y: 812, w: 1740, h: 330, tone: 'accent' },
  ],
  nodes: [
    { id: 'p-scan', x: 90, y: 74, w: 420, h: 92, title: 'RepoInventory 探测拓扑', sub: 'single-git · multi-git · submodules · repo-manifest', icon: 'search', desc: '扫描工程根识别单仓、平铺多独立 .git 目录、嵌套子仓、.gitmodules 或 .repo manifest。跳过 node_modules/Pods/build，不跟随 symlink，只读解析 manifest XML 中的 <project path>。', inputs: '工程根路径', outputs: 'WorkspaceTopology + 发现的 RepoEntry[]', invariants: ['只读探测，不改用户文件 mtime', '不执行 repo sync 回写用户 .repo'], tasks: ['M0-WSM-02'], ref: 'workspace-and-tern-native-ui.md §二.6' },
    { id: 'p-cfg', x: 575, y: 74, w: 420, h: 92, title: '读取 / 生成 `.workstation.yml`', sub: 'repos 清单 · isolationPolicy · 冻结基线开关', icon: 'file', desc: '有配置按配置来；无配置按探测生成草案让用户确认。声明每个仓的 relPath（相对路径）、默认分支与可选单仓 isolationOverride（例如只对 build-tools 用 reflink）。', inputs: '拓扑探测结果 + 用户配置', outputs: 'ProjectWorkspaceSpec', invariants: ['relPath 禁止绝对路径与 `..`（Zod 校验）', '用户确认后才作为任务输入'], tasks: ['M0-WSM-02', 'M0-CON-05'], ref: 'interface-freeze.md §9.1' },
    { id: 'p-route', x: 1060, y: 68, w: 330, h: 104, kind: 'decision', title: '策略路由选择 Adapter', sub: '显式 policy 优先 · auto 按拓扑与安全探测', icon: 'sliders', desc: 'isolationPolicy=auto 时：single-git → worktree；multi-git → multi-worktree（逐仓探测能力，某仓禁 worktree 可单仓降级 reflink 形成混合模式）；repo-manifest/显式 reflink → CoW 快照；仅显式 in-place-locked 才走原地锁。', inputs: 'ProjectWorkspaceSpec + 各仓文件系统探测', outputs: '每个仓各自的 RepoIsolationMode', invariants: ['允许同一工程内不同仓用不同隔离模式（混合）'], tasks: ['M3-WSM-01', 'M0-CON-05'], ref: 'interface-freeze.md §9.1' },
    { id: 'p-note', x: 1445, y: 74, w: 290, h: 92, kind: 'store', title: '冻结时机基线', sub: '任务启动时刻快照 · 后续互不影响', icon: 'lock', desc: '无论选哪种隔离方式，任务启动时刻的基线一旦冻结，用户在原目录后续继续改代码都不会串入任务工作区。', inputs: '原仓当前状态', outputs: '冻结基线引用', invariants: ['用户原工作区永远不被任务改动覆盖'], tasks: ['M0-WSM-03'], ref: 'interface-freeze.md §9.1' },

    // Column A
    { id: 'w-single', x: 65, y: 302, w: 340, h: 88, title: '单仓 git worktree', sub: 'git worktree add --detach <任务目录> <base>', icon: 'git-branch', desc: '复用 M0-WSM-01 单仓 worktree 能力，轻量 checkout 共享 objects，提交时才创建 workstation/<slug> 分支。', inputs: 'repoRoot + baseCommit + 目标隔离路径', outputs: '单仓隔离目录', invariants: ['初始 detach 不占分支名', 'git 原生禁止同分支同时被两个 worktree checkout'], tasks: ['M0-WSM-01'], ref: 'interface-freeze.md §9.1' },
    { id: 'w-single-base', x: 65, y: 412, w: 340, h: 84, title: '可选基线脏改动 overlay', sub: '冻结 binary diff + untracked 文件', icon: 'layers', desc: '若 includeBaselineChanges 为 true，把原仓当前未提交修改（staged+unstaged）与未跟踪文件在创建时刻冻结叠加进 worktree。', inputs: '原仓 git diff --binary HEAD + untracked', outputs: '含用户现场但已隔离的工作区', invariants: ['超大文件跳过并记 skipped 清单', '冻结后原目录后续改动传不进来'], tasks: ['M0-WSM-03'], ref: 'M0-WSM-03 interfaces' },

    // Column B
    { id: 'w-multi-layout', x: 490, y: 302, w: 370, h: 88, tone: 'accent', title: '每仓按原 relPath 各建 worktree', sub: 'workstation/<repo.relPath> · 目录相对结构与原工程一致', icon: 'git-fork', desc: '对 repos 清单里每个仓，在任务专属根目录下的同名相对路径执行 git worktree add（例如 workstation/shared/kmp 与 workstation/ios-client），组成一棵完整多仓工作区树。', inputs: 'repos[] + 各自 baseCommit', outputs: '多仓 linked worktree 集合', invariants: ['同 WorkspaceSet 内 relPath 唯一（DB 唯一约束兜底）', '并行创建受 GitLimiter 限流，中途失败清理已建项'], tasks: ['M0-WSM-03'], ref: 'workspace-and-tern-native-ui.md §二.3' },
    { id: 'w-multi-rel', x: 490, y: 412, w: 370, h: 84, title: '跨仓相对路径引用不串回原目录', sub: '../kmp-shared 自动指向隔离副本 · 每仓独立 treeHash', icon: 'route', desc: '因为每个仓的相对位置与原工程完全相同，Gradle includeBuild、Podfile :path、tsconfig paths 等相对引用都落在隔离副本上。每个仓用 GIT_INDEX_FILE 临时索引算自己的 treeHash。', inputs: '隔离目录树 + 各仓临时 index', outputs: 'perRepoTreeHash 字典 + BoundRepo[]', invariants: ['绝不修改原仓真实 .git/index 文件', '每仓 BoundRepo.mode 记录实际模式（支持混合）'], tasks: ['M0-WSM-03', 'M0-CON-05'], ref: 'interface-freeze.md §9.1' },

    // Column C
    { id: 'w-cow-cp', x: 945, y: 302, w: 370, h: 88, tone: 'warn', title: 'CoW 写时复制快照（不用 git worktree）', sub: 'macOS cp -Rc（clonefile）/ Linux --reflink=auto', icon: 'copy', desc: '文件系统级克隆整棵目录：秒级完成，未写部分几乎不占额外磁盘块。完整保留 .git 目录、当前分支、未提交改动、未跟踪文件与增量编译缓存。', inputs: '原仓库目录树', outputs: '任务隔离快照目录', invariants: ['非 CoW 文件系统且超默认 8GB 阈值默认拒绝复制防撑爆磁盘'], tasks: ['M3-WSM-01'], ref: 'workspace-and-tern-native-ui.md §二.4' },
    { id: 'w-cow-safe', x: 945, y: 412, w: 370, h: 84, title: '.git 指针文件安全红线', sub: '.git 是含 gitdir 的指针文件时严禁裸拷共用 gitdir', icon: 'shield', desc: '普通独立 clone 的 .git 是目录，复制后完全独立；但若源目录本身已是 worktree（.git 文件指向外部 gitdir），裸拷会让两个目录共用 HEAD 与 index！此时拒绝裸拷并自动回退为 git worktree。', inputs: '对源仓 .git 类型的检查', outputs: '安全隔离副本 或 自动回退 worktree', invariants: ['绝不出现两个工作目录共享同一外部 gitdir/index', '陈旧 index.lock 只清理副本内的'], tasks: ['M3-WSM-01'], ref: 'interface-freeze.md §9.1' },

    // Column D
    { id: 'w-inp-lock', x: 1400, y: 302, w: 325, h: 88, kind: 'gate', tone: 'bad', title: '工程级独占写锁（逃生门）', sub: '仅显式 in-place-locked 配置才进入', icon: 'lock', desc: '当脚本写死绝对路径且无法快照隔离时，在 Core SQLite BEGIN IMMEDIATE 事务中登记该工程根目录的占用记录，同工程其他任务报 WORKTREE_BUSY 或排队。', inputs: 'projectRoot 绝对路径 + taskId', outputs: '独占锁记录（占用互斥）', invariants: ['逻辑互斥非并行隔离：同工程同一时间最多 1 个原地任务'], tasks: ['M3-WSM-01'], ref: 'interface-freeze.md §9.1' },
    { id: 'w-inp-backup', x: 1400, y: 412, w: 325, h: 84, title: '只新增备份，严禁破坏性清理', sub: 'refs/workstation/backup/<ts> + CAS patch', icon: 'shield-check', desc: '开始前备份当前 HEAD 到只新增备份 ref 并保存 diff 到 CAS。全程禁止 git reset --hard、git clean、git checkout -- 丢弃用户改动。', inputs: '原目录当前状态', outputs: '可恢复备份点', invariants: ['代码与 verify 静态禁用破坏性 git 命令'], tasks: ['M3-WSM-01'], ref: 'interface-freeze.md §9.1' },

    // Middle unified WorkspaceSet band (no outer group box -> straight clean vertical arrows from 4 columns)
    { id: 's-bus', x: 60, y: 590, w: 1680, h: 52, kind: 'module', title: '统一抽象层 WorkspaceSet（上层只认接口：rootDir + BoundRepo[]（各自 mode）· 支持 worktree + reflink 混合）', sub: '', icon: 'layers', desc: 'WorkflowExecutor、SessionService 与验证层不再假设工作区是单个 worktree，而是消费 WorkspaceSet 接口。释放时只清理 DB 登记属于本任务的隔离目录，绝不触碰原仓引用。', inputs: '四种 Adapter 之一返回的绑定结果', outputs: '统一 WorkspaceSet 实例 + DB workspace_sets / workspace_set_repos 记录', invariants: ['workspace_sets 部分唯一索引保证同 (task_id, runner_id) 最多一个未释放集合', '释放后 released_at 标记，历史记录保留可审计'], tasks: ['M0-WSM-03', 'M3-WSM-01'], ref: 'interface-freeze.md §9.1' },

    { id: 's-snap', x: 110, y: 688, w: 480, h: 84, kind: 'store', title: 'computeSnapshot()：每仓 hash + 复合 hash', sub: 'perRepo[repoId] = treeOid · compositeHash = sha256(排序串)', icon: 'hash', desc: '每个仓用临时 GIT_INDEX_FILE 独立算 Git tree OID（不碰真实 index）；多仓 compositeHash 按 repoId 排序规范化拼接后 sha256，与遍历顺序无关。', inputs: 'WorkspaceSet 当前各仓文件内容', outputs: 'WorkspaceSnapshot（single treeHash 或 multi compositeHash + perRepo）', invariants: ['规范化拼接使用 NUL 分隔且按 repoId 字典序排序'], tasks: ['M0-WSM-03', 'M0-CON-05'], ref: 'M0-CON-05 interfaces' },
    { id: 's-ev', x: 660, y: 688, w: 480, h: 84, kind: 'store', title: 'Evidence 按 scope 绑定（不过度失效）', sub: '跨仓联调绑 compositeHash · 单仓测试只绑该仓 hash', icon: 'file-diff', desc: '端到端 UI 证据声明 EvidenceScope=composite（任一相关仓变即 stale）；KMP 纯单测等局部证据声明 scope 为指定 repoIds——iOS 仓自修时不强迫已绿的 KMP 单测证据作废。', inputs: '测试产物 + 当前 WorkspaceSnapshot + scope', outputs: 'VerificationEvidence（含 codeSnapshot 与 scope）', invariants: ['代码真变化一定能在对应 scope 上识别并标 stale'], tasks: ['M0-CON-05'], ref: 'interface-freeze.md §9.1' },
    { id: 's-rel', x: 1210, y: 688, w: 480, h: 84, title: '安全释放与清理', sub: '只 worktree remove 本任务 DB 登记目录', icon: 'trash', desc: 'release 校验每个目录都在本任务 stateDir 内且在 DB workspace_set_repos 中有记录，然后执行 worktree remove 或清理任务快照副本。用户原仓 branches/HEAD/未提交文件不动。', inputs: '释放请求 + DB 归属校验', outputs: '释放完成（released_at 落库）', invariants: ['拒绝删除任何不属于本 workspace_set 的路径'], tasks: ['M0-WSM-03'], ref: 'interface-freeze.md §9.1' },

    // Bottom ChangeSet row 1
    { id: 'c-diff', x: 50, y: 874, w: 280, h: 90, title: '逐仓比较判定 hasChanges', sub: '对比 base 与当前提交 / tree', icon: 'filter', desc: '检查每个 BoundRepo 是否有代码改动：无改动的仓标 hasChanges=false，不创建空 commit、不 push、不建空 MR。', inputs: 'WorkspaceSet 各仓状态', outputs: 'ChangeSet items（含改动仓标记）', invariants: ['落库 changesets / changeset_mrs 表，同仓 UNIQUE(changeset_id, repo_id)'], tasks: ['M4-CHS-01', 'M0-CON-05'], ref: 'interface-freeze.md §9.2' },
    { id: 'c-push', x: 370, y: 874, w: 275, h: 90, title: '有改动仓 push 同名分支', sub: '统一 workstation/<branchSlug> · 快进核对', icon: 'git-branch', desc: '只为有改动的仓生成 commit 并 push 到同名 workstation/<branchSlug> 分支（跨仓分支同名便于识别同一任务），沿用 ls-remote 快进与策略校验。', inputs: '有改动的 repoId 子集', outputs: '各仓远端 branch + baseSha/headSha', invariants: ['禁无 lease --force'], tasks: ['M4-CHS-01'], ref: 'interface-freeze.md §9.2' },
    { id: 'c-mrs', x: 685, y: 874, w: 285, h: 90, tone: 'accent', title: '每仓幂等 upsert Draft MR', sub: '复用 ForgeProvider · 一个仓一个 MR', icon: 'git-pull-request', desc: '通过组合调用 M4-GLB-04 的安全 Provider 为每个仓创建或更新 Draft MR（先查 open MR，超时重试先查后写）。验证报告附跨仓 scope 与相关仓证据截图。', inputs: '各仓 branch 与验证报告', outputs: '每仓 MR iid / web_url / head_sha 回写 changeset_mrs', invariants: ['绝不自动 merge'], tasks: ['M4-CHS-01'], ref: 'interface-freeze.md §9.2' },
    { id: 'c-link', x: 1010, y: 874, w: 300, h: 90, title: '跨仓链接矩阵写入描述', sub: '隐藏 marker 段原位 upsert · 合并顺序建议', icon: 'link', desc: '在每个 MR 描述中插入/更新带 <!-- workstation-changeset:id --> 标记的关联 MR 链接表，附各 MR 当前 head 短码、CI 状态与建议人工合并顺序（按仓间依赖拓扑排序）。', inputs: '当前 ChangeSet 全部 MR 元数据', outputs: '各 MR 描述中原位更新的链接段', invariants: ['保留用户手写正文，marker 恰好出现一次'], tasks: ['M4-CHS-01'], ref: 'interface-freeze.md §9.2' },
    { id: 'c-ci', x: 1350, y: 868, w: 380, h: 102, kind: 'decision', title: '聚合 CI 门禁：全部最新 head 绿？', sub: '按每个 MR 的精确 headSha 查 pipeline', icon: 'clock', desc: '若某 MR 远端 sha 与记录 head_sha 不一致则该仓标 superseded 等新 pipeline；所有 MR 最新 head pipeline 全绿才判 all_green，否则定位具体失败仓与失败类型。', inputs: '各仓 MR sha + listPipelinesBySha 结果', outputs: 'all_green / code_failed(仓列表) / infra_failed / waiting', invariants: ['单仓 CI 绿不代表多仓聚合绿'], tasks: ['M4-CHS-01'], ref: 'interface-freeze.md §9.2' },

    { id: 'c-fix', x: 260, y: 1034, w: 640, h: 84, tone: 'warn', title: '定向自修（在共享多仓 WorkspaceSet 内改，但只推失败仓）', sub: 'code 失败只修该仓并只重推该仓新 headSha · 未变已绿仓不重跑 · infra 只 retry job · ≤3 轮', icon: 'bot', desc: '例如 shared-kmp 已绿而 ios-client 红：Writer 在完整多仓隔离目录里修 ios-client 代码，本地验证后只给 ios-client 新 commit push；shared-kmp 的 headSha 没变，它的绿 pipeline 继续有效，然后回到聚合 CI 检查。', inputs: 'failedRepoIds + 失败 job trace', outputs: '仅失败仓的新 commit 与 head_sha 更新', invariants: ['代码自修硬上限 3 轮，超限转人工 pause_safe Gate'], tasks: ['M4-CHS-01'], ref: 'workspace-and-tern-native-ui.md §二.8' },
    { id: 'c-done', x: 1060, y: 1034, w: 670, h: 84, kind: 'terminal', tone: 'ok', title: '交付终点：所有 Draft MR 绿 + 链接矩阵完整 → 停止（不自动 merge）', sub: '汇报 ChangeSet 全部 MR URL 与建议合并顺序，交人工按序审阅合并', icon: 'shield-check', desc: 'ChangeSet 内全部 Draft MR 的最新 headSha CI 全绿后，输出跨仓交付总结报告（含每仓 MR 链接、证据与建议合并顺序）并停止，绝不调用 merge 端点。', inputs: 'all_green 判定 + 完整链接矩阵', outputs: '终态报告（任务 done）', invariants: ['测试断言 merge 调用次数为 0', '未改动仓保持原样无多余 MR'], tasks: ['M4-CHS-01', 'M4-DMN-01'], ref: '已拍板决策 #4' },
  ],
  edges: [
    { from: 'p-scan', to: 'p-cfg', fromSide: 'right', toSide: 'left' },
    { from: 'p-cfg', to: 'p-route', fromSide: 'right', toSide: 'left' },
    { from: 'p-route', to: 'p-note', fromSide: 'right', toSide: 'left', kind: 'dash' },

    // Fan out from router bottom into 4 columns via inter-group gap (gw1 bottom 212, columns top 248) -> channels y=222, 230, 238, 244? Keep clean distinct channels in y=214..246
    { from: 'p-route', to: 'w-single', fromSide: 'bottom', toSide: 'top', via: [[1225, 222], [235, 222]], kind: '' },
    { from: 'p-route', to: 'w-multi-layout', fromSide: 'bottom', toSide: 'top', via: [[1225, 229], [675, 229]], kind: 'accent' },
    { from: 'p-route', to: 'w-cow-cp', fromSide: 'bottom', toSide: 'top', via: [[1225, 236], [1130, 236]], kind: 'warn' },
    { from: 'p-route', to: 'w-inp-lock', fromSide: 'bottom', toSide: 'top', via: [[1225, 243], [1562, 243]], kind: 'bad' },

    { from: 'w-single', to: 'w-single-base', fromSide: 'bottom', toSide: 'top' },
    { from: 'w-multi-layout', to: 'w-multi-rel', fromSide: 'bottom', toSide: 'top' },
    { from: 'w-cow-cp', to: 'w-cow-safe', fromSide: 'bottom', toSide: 'top' },
    { from: 'w-inp-lock', to: 'w-inp-backup', fromSide: 'bottom', toSide: 'top' },

    // Straight vertical converge into wide s-bus (top y=590)
    { from: 'w-single-base', to: 's-bus', fromSide: 'bottom', toSide: 'top', via: [[235, 566], [235, 590]] },
    { from: 'w-multi-rel', to: 's-bus', fromSide: 'bottom', toSide: 'top', via: [[675, 566], [675, 590]] },
    { from: 'w-cow-safe', to: 's-bus', fromSide: 'bottom', toSide: 'top', via: [[1130, 566], [1130, 590]] },
    { from: 'w-inp-backup', to: 's-bus', fromSide: 'bottom', toSide: 'top', via: [[1562, 566], [1562, 590]] },

    // Fan out from s-bus bottom (y=642) to 3 nodes top (y=688) via channels y=658, 666, 674
    { from: 's-bus', to: 's-snap', fromSide: 'bottom', toSide: 'top', via: [[900, 656], [350, 656]] },
    { from: 's-bus', to: 's-ev', fromSide: 'bottom', toSide: 'top', via: [[900, 664], [900, 688]] },
    { from: 's-bus', to: 's-rel', fromSide: 'bottom', toSide: 'top', via: [[900, 672], [1450, 672]] },

    // Into ChangeSet row 1
    { from: 's-snap', to: 'c-diff', label: '代码现场就绪', fromSide: 'bottom', toSide: 'top', via: [[350, 794], [190, 794]], labelAt: [270, 794] },
    { from: 'c-diff', to: 'c-push', fromSide: 'right', toSide: 'left' },
    { from: 'c-push', to: 'c-mrs', fromSide: 'right', toSide: 'left' },
    { from: 'c-mrs', to: 'c-link', fromSide: 'right', toSide: 'left' },
    { from: 'c-link', to: 'c-ci', fromSide: 'right', toSide: 'left' },

    { from: 'c-ci', to: 'c-fix', label: '部分仓红（code 失败）', kind: 'warn', fromSide: 'bottom', toSide: 'top', via: [[1540, 990], [580, 990]], labelAt: [760, 990] },
    { from: 'c-fix', to: 'c-ci', label: '只推失败仓新 headSha', kind: 'accent', fromSide: 'right', toSide: 'top', via: [[980, 1076], [980, 848], [1540, 848]] },
    { from: 'c-ci', to: 'c-done', label: '全绿', kind: 'ok', fromSide: 'bottom', toSide: 'top', via: [[1540, 1014], [1395, 1014]], labelAt: [1475, 1014] },
  ],
  scenarios: [
    {
      id: 'multi-set-flow',
      title: '多仓工程演示：5 个仓混合隔离（3 仓改动建 3 MR、2 仓未改不建 MR、只修红的那仓）',
      steps: [
        { node: 'p-scan', text: '场景：你的工程根目录下有 5 个独立 git 仓库（shared/kmp、ios-client、android-client、pods/Tokens、tools/build），工程根自身不是一个单一 git 仓——这就是典型的 multi-git 多仓工程。' },
        { node: 'p-cfg', text: '读取 `.workstation.yml`：isolationPolicy=auto，5 个仓各自 relPath 记录在内，includeBaselineChanges=true（带上当前未提交的调试代码基线）。' },
        { node: 'p-route', text: '策略路由：4 个普通仓库支持 worktree → 用 worktree；其中 pods/Tokens 因路径绑定要求快照隔离 → 单独用 reflink CoW 快照（形成 4 worktree + 1 reflink 混合模式！）。' },
        { node: 'w-multi-layout', text: '多仓 worktree 编排器在任务目录 `<task>/workstation/` 下按原相对路径分别建目录：`<task>/workstation/shared/kmp`、`<task>/workstation/ios-client` 等。' },
        { node: 'w-multi-rel', text: '因为目录相对结构与原工程一模一样，ios-client 里的 `../shared/kmp` 引用自动指向隔离的 KMP 副本，而不是你主目录下正在改的 KMP！' },
        { node: 'w-cow-cp', text: 'pods/Tokens 使用 APFS `cp -Rc` 秒级克隆，保留它的 .git 与本地缓存。' },
        { node: 'w-cow-safe', text: '安全检查确认它的 .git 是独立目录（若是指向外部 gitdir 的指针文件会拒绝裸拷并回退 worktree，防止两个目录共享 index）。' },
        { node: 's-bus', text: '上层拿到统一的 WorkspaceSet，不需要关心每个仓底下是 worktree 还是 reflink。' },
        { node: 's-snap', text: '计算每个仓自己的 treeHash（临时 index，不改原仓 index），以及整体 compositeHash。' },
        { node: 's-ev', text: '验证证据分级绑定：KMP 纯单测报告只绑 KMP 仓 treeHash；端到端模拟器 UI 截图绑 compositeHash。' },
        { node: 'c-diff', text: '检查代码改动：shared/kmp、ios-client、android-client 三个仓有改动；pods/Tokens 和 tools/build 本次一行代码没改！' },
        { node: 'c-push', text: '只给 3 个有改动的仓 push 同名分支 `workstation/feed-refresh`；未改动的 2 个仓不产生任何远端动作。' },
        { node: 'c-mrs', text: '只创建 3 个 Draft MR（kmp!310、ios!482、android!198），未改动的仓绝不建空 MR。' },
        { node: 'c-link', text: '在每个 MR 描述里用隐藏 marker 段写入“跨仓关联变更集”表格，列出 3 个 MR 链接与建议合并顺序（先合 KMP 共享库，再合客户端）。' },
        { node: 'c-ci', text: '按每个 MR 各自的精确 headSha 检查 CI：kmp!310 绿了，android!198 绿了，但 ios!482 的 CI 红了！' },
        { node: 'c-fix', text: '定向自修：Writer 在同一个多仓隔离工作区里只修 ios-client 的代码（没碰 KMP），只给 ios-client push 新 headSha。KMP 的 head 没变，它的绿 CI 继续有效不重跑！' },
        { node: 'c-ci', text: '回到聚合 CI 门禁：ios 新 headSha 的 CI 也变绿，现在 3 个 MR 最新 head 全绿。' },
        { node: 'c-done', text: '到达交付终点：汇报 3 个 Draft MR 链接与建议合并顺序后停止，绝不自动 merge。' },
      ],
    },
    {
      id: 'single-cow-flow',
      title: '单仓工程与 CoW 快照回退路径（看怎么保护 .git 指针文件）',
      steps: [
        { node: 'p-scan', text: '先看常规单仓工程：根目录就一个 .git，没有其他子仓。' },
        { node: 'p-route', text: '路由到单仓 worktree：一条命令轻量建隔离工作区即可。' },
        { node: 'w-single', text: 'git worktree add --detach 到任务目录，共享 .git/objects 秒级完成。' },
        { node: 'w-single-base', text: '如果你原目录还有未 commit 的修改，冻结基线 overlay 会把它们带到隔离副本里，而你在原目录继续写代码互不干扰。' },
        { node: 's-bus', text: '同样封装为只有一个仓的 WorkspaceSet 交给上层。' },
        { node: 'w-cow-cp', text: '如果另一个场景明确不能使用 worktree（例如 repo 工具绑定或需要保留编译缓存），切到 reflink CoW 快照路线。' },
        { node: 'w-cow-safe', text: '安全护栏会检查 .git 类型：普通目录型 .git 直接克隆完全独立；若发现 .git 是指向外部路径的指针文件，拒绝裸拷并回退到 worktree，避免两个目录共用一个 index 互相写坏。' },
      ],
    },
  ],
});
