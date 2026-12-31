// Directory pool strategy (FutuClient1..N style multi-directory projects), four-layer mutex, and two-phase release.
globalThis.WORKSTATION_FLOWS = globalThis.WORKSTATION_FLOWS || [];
globalThis.WORKSTATION_FLOWS.push({
  id: 'pool-strategy',
  group: 'workspace',
  title: '多 Project 多工作区策略、目录池（DirectoryPool）与四层并行互斥',
  shortTitle: '目录池与并行互斥',
  badge: 'FutuClient 多目录定稿',
  lead: '正对 /Users/tbd/Git 下 FutuClient1..N 多本地目录 + 壳仓 ftc/脚本拉子仓的真实模式：每个 Project 在 .workstation.yml 选自己的工作区策略（单仓 worktree、普通多仓 multi-worktree、壳仓 ftc-worktree、本地目录池 directory-pool、CoW 快照、in-place）。目录池导入默认不抢用户正在用的目录，申领与释放由 LeaseCoordinator 四层互斥保护；两阶段释放先把改动（含未推送 commit 的 git bundle）备份到 CAS，再精准还原保热编译缓存，异常一律隔离 quarantine。',
  badges: ['导入默认 admission_pending 不抢 FutuClient1..6', 'SQLite 租约 + 宿主锁库 + realpath 祖先重叠 + 进程/设备互斥', 'git bundle 保未推送 commit · 零破坏还原保热缓存'],
  width: 1900,
  height: 1380,
  groups: [
    { id: 'gtop', title: '1 · Project 级多策略路由（每个 Project 在 `.workstation.yml` 选自己的隔离方式，互不强求一致）', x: 20, y: 10, w: 1860, h: 132 },
    { id: 'gpool', title: '2 · directory-pool 申领主链（导入默认 admission_pending；只有 available + enabled 可被 CAS 申领）', x: 20, y: 322, w: 1860, h: 166, tone: 'accent' },
    { id: 'gmutex', title: '3 · LeaseCoordinator 四层互斥防线（外加 git-common-meta 短租约保护共享 .git 元数据写）', x: 20, y: 512, w: 1860, h: 214 },
    { id: 'gb-quar', title: '异常隔离与对账恢复（Quarantine 永不自动回 available）', x: 28, y: 962, w: 560, h: 394, tone: 'warn' },
    { id: 'gb-ftc', title: 'FtcWorkspaceAdapter 硬契约（源码核实 ftc 机制：不卡交互、不乱发远端）', x: 612, y: 962, w: 630, h: 394, tone: 'accent' },
    { id: 'gb-script', title: '自定义“跟仓脚本拉子仓”沙箱（ScriptBootstrapAdapter）', x: 1266, y: 962, w: 606, h: 394 },
  ],
  nodes: [
    { id: 'n-cfg', x: 44, y: 48, w: 450, h: 82, title: '读取 `.workstation.yml`（Project 独立策略）', sub: 'isolationPolicy + pool(PoolSelector) + bootstrap', icon: 'file', desc: '每个 Project 独立声明 isolationPolicy（worktree / multi-worktree / ftc-worktree / directory-pool / reflink-snapshot / in-place-locked），可选 pool 选择器与 bootstrap（ftc 或 script）配置，由 M0-WSM-02 严格 schema 校验（未知键报错防拼写错）。', inputs: '工程根 .workstation.yml', outputs: 'ProjectWorkspaceSpec & { pool?, bootstrap? }', invariants: ['relPath/cwdRelPath 禁绝对路径与 `..`', '未知配置键明确报错不静默忽略'], tasks: ['M0-WSM-02', 'M0-CON-05', 'M0-CON-06'], ref: 'directory-pool-and-parallel-mutex.md §四' },
    { id: 'n-router', x: 554, y: 44, w: 380, h: 90, kind: 'decision', title: '纯函数策略路由 provider-router', sub: '显式 isolationPolicy 优先 · auto 按拓扑保守路由', icon: 'sliders', desc: 'M3-WSM-01 扩展为返回判别联合策略计划（纯函数不 import 池实现）：显式 directory-pool 返回 { strategy:"directory-pool", poolSelector }，ftc-worktree 返回 { strategy:"ftc-worktree" }，交由对应 Provider 执行。', inputs: 'topology + isolationPolicy + pool 配置', outputs: '判别联合策略计划 + reason', invariants: ['auto 检测到 .futuclient-root 且有已 admit 池时优先 directory-pool', '显式策略前置不满足时报错/排队，绝不静默降级 in-place 改用户目录'], tasks: ['M3-WSM-01'], ref: 'interface-freeze.md §10.1' },
    { id: 'n-rule', x: 994, y: 48, w: 862, h: 82, kind: 'gate', tone: 'warn', title: '现场核实结论：现有 FutuClient1..6 全是活跃工作区，默认绝不抢', sub: '实测 6 目录均在各自业务/release 分支；FutuClient1 还有未提交 build-logic 修改', icon: 'shield-check', desc: '本机只读核实：FutuClient1..6 各自有独立 .git 与不同活跃分支（如 feature/...split_kmp_framework_merge、release/2026/2612_4），FutuClient1 存在未提交修改。因此导入一律 admission_pending + enabled=0，PoolSelector.ownership 默认 dedicated；推荐为 AI 另建专用槽位目录（如 /Users/tbd/Git/FutuPool/A1..A4）。', inputs: '只读 git status / branch / .futuclient-root 探测', outputs: '默认隔离的用户现场保护策略', invariants: ['未经人工 admit 的用户目录接任务数为 0', 'selector.ownership=dedicated 时 borrowed 槽位不可见'], tasks: ['M0-CON-06', 'M1-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §二、§9.1' },

    { id: 's-wt', x: 28, y: 190, w: 440, h: 108, title: 'worktree / multi-worktree', sub: '普通单仓或普通多仓 git 工程（默认）', icon: 'git-branch', desc: '单仓建 linked worktree；多仓按原 relPath 逐仓建 worktree 保持跨仓相对引用；in-place 不可用时回退 CoW。释放 worktree remove 本任务目录。', inputs: 'single-git / 普通 multi-git spec', outputs: 'worktree WorkspaceSet', invariants: ['每仓 relPath 布局与原工程一致', '原仓 HEAD/index 不被修改'], tasks: ['M0-WSM-01', 'M0-WSM-03'], ref: 'workspace-and-tern-native-ui.md §二' },
    { id: 's-ftcwt', x: 496, y: 190, w: 440, h: 108, tone: 'accent', title: 'ftc-worktree（壳仓 worktree + ftc 子仓）', sub: 'git worktree 只拉壳仓 → 内部 ftc switch/挂载子仓', icon: 'git-fork', desc: 'M3-LPB-01 FtcWorktreeProvider：先 git worktree add --detach 壳仓（只有壳文件与 .futuclient-root），再在该 worktree 内用 FtcWorkspaceAdapter switch 恢复登记模块或授权 create；子仓 clone 走 ~/.ftc/repositories 对象缓存加速。', inputs: '含 .futuclient-root 的壳仓 + bootstrap(ftc)', outputs: '子仓齐备的独立 worktree WorkspaceSet', invariants: ['git worktree add/remove 加短时 git-common-meta 租约', '只清本任务 stateDir 下的 worktree'], tasks: ['M3-LPB-01', 'M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §三' },
    { id: 's-pool', x: 964, y: 190, w: 440, h: 108, tone: 'accent', title: 'directory-pool（本地目录槽位池）', sub: '正对 FutuClient1..N 模式 · 保留热编译缓存', icon: 'layers', desc: '每个槽位是长期存在的完整多仓目录（独立子仓 clone + ftc/脚本挂载），任务独占申领一个槽位作为工作区，用完备份并精准还原后归还池复用热缓存。', inputs: 'pool 选择器（tags/modules/ownership）', outputs: '被租约独占的池槽位（WorkspaceSet mode="pool"）', invariants: ['槽内每个子仓 gitCommonDir realpath 必须在槽内', '池满排队/报 pool_exhausted 而不抢别的目录'], tasks: ['M1-LPB-01'], ref: 'interface-freeze.md §10.2' },
    { id: 's-other', x: 1432, y: 190, w: 440, h: 108, title: 'reflink-snapshot / in-place-locked', sub: 'CoW 快照兜底 · 原地逃生门（显式开启）', icon: 'copy', desc: 'CoW 快照保留完整 .git 目录与缓存（.git 指针文件禁裸拷）；in-place-locked 本次修正为走 LeaseCoordinator 的 resource_leases（kind=in-place），与目录池槽位共享 realpath 祖先重叠互斥。', inputs: '不可 worktree 多仓 / 写死绝对路径工程', outputs: '快照副本 或 原地互斥租约绑定', invariants: ['in-place 占住 /Git 时 /Git 下池槽位互斥', 'in-place 启动前 bundle+patch 备份'], tasks: ['M3-WSM-01', 'M0-LPB-01'], ref: 'interface-freeze.md §9.1、§10.4' },

    // Row 2: pool lifecycle chain (x = 28 + i*314, w = 274)
    { id: 'p-import', x: 28, y: 368, w: 274, h: 100, title: '导入目录 importPool', sub: '默认 admission_pending + enabled=0', icon: 'download', desc: '导入候选目录（如 FutuClient1..6 或 FutuPool/A1..A4），realpathSync.native 去重落 pool_slots（canonical_path UNIQUE）。导入绝不自动可用，需人工 admit。', inputs: '目录路径 + ownership(dedicated|borrowed)', outputs: 'pool_slots 行（enabled=0）', invariants: ['canonical_path 全局唯一不重复登记', '祖先不得有 .futuclient-root；槽间互不包含'], tasks: ['M1-LPB-01'], ref: 'interface-freeze.md §10.2' },
    { id: 'p-admit', x: 342, y: 368, w: 274, h: 100, title: '人工准入 admit', sub: '健康检查 + 记录 PoolSlotBaseline → available', icon: 'check-circle', desc: '检查 .futuclient-root 普通非 symlink 文件、子仓独立 git、无外部构建锁冲突后，记录各仓基线 commit 与 treeHash 到 baseline_json，置 enabled=1, state=available。', inputs: 'admission_pending 槽位 + 人工确认', outputs: 'available 槽位 + 基线指纹', invariants: ['有未提交/未推送现场且未确认保护策略时保持待准入', '记录逐仓 baseline treeHash 供释放核对'], tasks: ['M1-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §五' },
    { id: 'p-pick', x: 656, y: 362, w: 274, h: 112, kind: 'decision', title: '候选过滤 + 条件 UPDATE CAS', sub: 'state=available & enabled=1 & !drain · ownership 匹配', icon: 'filter', desc: '只在 available 候选集中按 selector（tags/modules/ownership，默认 dedicated）筛选；BEGIN IMMEDIATE 事务内条件 UPDATE state=reserved 且 fencing_generation+=1（影响行数=1 才赢）。无候选按 maxWaitMs 有界排队或报 pool_exhausted。', inputs: '并发任务 acquireForTask 请求', outputs: '恰好一个赢家进入 reserved（或排队/拒绝）', invariants: ['同一时刻一个槽位最多一个申领者', '池满绝不改选 admission_pending 或 borrowed 目录'], tasks: ['M1-LPB-01', 'M0-CON-06'], ref: 'interface-freeze.md §10.2' },
    { id: 'p-lease', x: 970, y: 368, w: 274, h: 100, kind: 'module', tone: 'accent', title: 'LeaseCoordinator 取租约 → active', sub: '宿主锁 + resource_leases + 路径重叠 → fencingToken', icon: 'lock', desc: '先按字典序非阻塞抢宿主锁库 BEGIN IMMEDIATE，再进主库事务检查路径祖先重叠并插入 resource_leases（部分唯一索引兜底），提交后完成槽内预检置 active 并写 current_lease_id。', inputs: 'reserved 槽位 + dir-slot / path 资源请求', outputs: 'LeaseHandle（含 fencingToken）+ active 槽位', invariants: ['任何一步失败全部 ROLLBACK 并逆序放锁', 'DB 写事务外才跑外部子进程'], tasks: ['M0-LPB-01', 'M1-LPB-01'], ref: 'interface-freeze.md §10.4' },
    { id: 'p-prep', x: 1284, y: 368, w: 274, h: 100, title: '槽内基线/模块准备', sub: 'ftc switch（优先）/ 授权 add / 脚本 bootstrap', icon: 'terminal', desc: '按 bootstrap 类型进入目标需求范围：ftc 优先 switch 恢复登记模块（执行前先 bundle 备份）；脚本走 ScriptBootstrapAdapter 校验 sha256 后在槽内独立 pgid 运行。', inputs: 'active 槽位 + bootstrapSpec + 任务授权', outputs: '就绪的多仓源码工作区', invariants: ['create 绝不当补模块命令；add 发布 config/branch 须授权', '脚本非零/超时 → 直接 quarantined'], tasks: ['M1-LPB-02', 'M1-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §八' },
    { id: 'p-run', x: 1598, y: 368, w: 274, h: 100, tone: 'ok', title: '任务执行（WorkspaceSet）', sub: 'Agent cwd=槽根 · BoundRepo.mode=pool', icon: 'bot', desc: '上层 WorkflowExecutor / omp 会话只看到标准 WorkspaceSet：computeSnapshot 用临时 GIT_INDEX_FILE 算逐仓 treeHash 与 compositeHash，Evidence scope 与 ChangeSet 交付逻辑零改动。', inputs: 'active 池槽位', outputs: '代码改动 + 验证证据（绑 composite/perRepo hash）', invariants: ['模拟器验证另持 DeviceBroker UDID 租约（只动 WS-* 自有设备）', '交付只推 workstation/* 改动仓 Draft MR，不自动 merge/ftc push'], tasks: ['M1-LPB-01', 'M3-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §三.2' },

    // Four-layer mutex cards
    { id: 'm-l1', x: 28, y: 558, w: 440, h: 150, title: 'L1 · 主库原子租约 + fencingToken', sub: 'resource_leases 部分唯一索引 + 状态一致性 CHECK', icon: 'database', desc: 'CREATE UNIQUE INDEX ... ON resource_leases(resource_key) WHERE released_at IS NULL；CHECK ((state="released")=(released_at IS NOT NULL))；owner_task_id/workspace_set_id 外键 ON DELETE SET NULL（删任务绝不级联释放锁）。fencing_token 单调递增，旧 holder 操作被 STALE_GENERATION 拒绝；TTL 过期不盲抢活租约。', inputs: '资源请求 + ownerTaskId + ctx', outputs: 'resource_leases 行 + fencingToken', invariants: ['同 resource_key 全库最多 1 条未释放租约', 'inTransaction 同步铁律（事务内不 await/不跑子进程）'], tasks: ['M0-LPB-01', 'M0-STO-01'], ref: 'interface-freeze.md §2.3、§10.4' },
    { id: 'm-l2', x: 496, y: 558, w: 440, h: 150, title: 'L2 · 宿主锁库（跨实例/跨主库 DB）', sub: '~/.workstation/host-locks/<sha256>.sqlite · BEGIN IMMEDIATE', icon: 'key', desc: '解决两个不同 stateDir 的 workstationd 主 DB 互不可见问题：纯 node:sqlite 打开独立锁库（本机文件系统禁 NFS），busy_timeout=0 执行 BEGIN IMMEDIATE 持事务到租约结束；进程崩溃/SIGKILL 由 OS 释放 fcntl 锁。锁文件永不 unlink（unlink 会让两进程锁不同 inode 失效）。', inputs: '排序后的 resourceKey 列表', outputs: 'HostLockSet（内存持有事务）', invariants: ['按 resourceKey 字典序抢，失败立即全放（无 sleep 自旋、无 AB-BA 死锁）', '锁库文件终身保留不删除（已在本机 Node 24 实测互斥与崩溃释放）'], tasks: ['M0-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §六 L2' },
    { id: 'm-l3', x: 964, y: 558, w: 440, h: 150, title: 'L3 · realpath 祖先重叠互斥', sub: 'path.relative 分量边界 · 防 symlink 与路径包含', icon: 'route', desc: '一律用 fs.realpathSync.native 解析真实路径，在 BEGIN IMMEDIATE 内对所有未释放路径类租约做 pathsOverlap（path.relative 判祖先/后代）。FutuClient1 与 FutuClient10 互不重叠可并行；原地 /Users/tbd/Git 与池槽位 /Users/tbd/Git/FutuClient2 互为祖先后代强制互斥；in-place-locked 也走这套租约。', inputs: '请求路径 realpath 集合 + DB 现存 canonical_path', outputs: '重叠检查通过 / WORKTREE_BUSY(path_overlap)', invariants: ['分量边界判断，绝不裸 startsWith 字符串前缀', 'in-place 与 directory-pool 共享同一互斥表'], tasks: ['M0-LPB-01', 'M3-WSM-01'], ref: 'interface-freeze.md §10.4' },
    { id: 'm-l4', x: 1432, y: 558, w: 440, h: 150, title: 'L4 · 进程 / 编译 / 设备 / ftc 全局', sub: 'start token 防误杀 · build-permit 信号量 · UDID 独占', icon: 'cpu', desc: '清理只杀本租约 PGID 且核对 process_start_token（禁 pkill/killall/按端口杀）。重型编译用 build-permit:heavy:0..N-1 非阻塞试槽信号量（默认 N=2，防 N 槽并行全量编译打爆机器）。设备走 DeviceBroker UDID 独占防同模拟器 Bundle ID 互踩。跨资源固定顺序 slot→permit→device、释放逆序。', inputs: '任务构建/验证资源需求', outputs: '编译许可 + 独占模拟器 UDID', invariants: ['固定获取顺序防死锁，中途失败 finally 释放已拿资源', '~/.ftc/settings.yaml 个人配置默认禁写（须持 ftc-user-config 租约）'], tasks: ['M0-LPB-01', 'M3-LPB-01', 'M3-DEV-02'], ref: 'interface-freeze.md §10.4' },

    // Row 3: two-phase release right -> left
    { id: 'r-phase1', x: 1598, y: 790, w: 274, h: 116, title: '释放① 原子转 releasing', sub: '租约仍 held/releasing · released_at 仍 NULL', icon: 'clock', desc: 'release 第一步在 BEGIN IMMEDIATE 内把 pool_slots.state 改 releasing、resource_leases.state 改 releasing（保持 released_at IS NULL），不释放宿主锁。清理全程其他 acquire 在候选查询、唯一索引、宿主锁三层都拿不到。', inputs: 'release 请求 + leaseId + fencingToken', outputs: 'releasing 状态槽位（他人不可领）', invariants: ['fencingToken 不匹配拒绝释放（STALE_GENERATION）', '清理耗时子进程在 DB 事务外跑'], tasks: ['M1-LPB-01'], ref: 'interface-freeze.md §10.3' },
    { id: 'r-stop', x: 1284, y: 790, w: 274, h: 116, title: '释放② 停本租约进程/会话', sub: '核对 start token 杀本 pgid · 只 close 本租约 -T 会话', icon: 'square', desc: '遍历 lease.meta / managed_processes 记录的本租约进程组，先核对 process_start_token 一致再 SIGTERM（宽限 10s 后 SIGKILL）；对本租约记录的 ftc -T 会话 ID 执行 --close（并二次确认无残留子进程）。', inputs: '本租约进程清单与 session ID 清单', outputs: '已停止的本租约执行环境', invariants: ['绝不 pkill/killall/按端口杀（防误杀用户 dev server 与 PID 复用误杀）', '发现本租约进程未退 → quarantine'], tasks: ['M1-LPB-01', 'M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §六 L4' },
    { id: 'r-backup', x: 970, y: 790, w: 274, h: 116, tone: 'accent', title: '释放③ CAS 全量现场备份', sub: 'git bundle（含未 push commit）+ diff + untracked 归档', icon: 'box', desc: '对槽内每个 git 仓（含根壳仓、config/branch、子仓）：先验 gitCommonDir 在槽内；先查 rev-list --not --remotes：无未 push commit 的仓不打 bundle（只记 sha）；有未 push commit 的仓打增量 bundle（HEAD --not --remotes）并 bundle verify 后存 CAS（快且保住游离 HEAD！）；再存 diff --binary HEAD 与非忽略 untracked 归档（超大文件记 skippedUnarchived）。写 artifact_links 防 GC。', inputs: '槽内所有独立 git 仓当前状态', outputs: '可验证的 BackupManifest + CAS artifacts', invariants: ['备份未全部成功绝不进入清理（直接 quarantine）', '绝不只靠 git stash 保护未推送提交'], tasks: ['M1-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §7.2' },
    { id: 'r-restore', x: 656, y: 790, w: 274, h: 116, title: '释放④ 零破坏精准还原', sub: '按清单恢复 tracked + 只删已归档 untracked · 保热缓存', icon: 'refresh-cw', desc: '只针对相对 baseline 有差异的已备份 tracked 路径用 git restore --source=<base> --worktree --pathspec-from-file=- --pathspec-file-nul 恢复；只 unlink 当前 sha256 与归档一致的非忽略 untracked 文件；空目录仅非递归 rmdir；git read-tree 对齐 index 后 switch --detach 回基线 commit。', inputs: 'Baseline + 已验证 BackupManifest', outputs: '回到基线内容的工作树（Pods/build 缓存原样保留）', invariants: ['禁 git reset --hard / git clean / checkout -- . / 递归 rm -rf', '未归档 untracked 文件一个都不删（转 quarantine）', '不删 .ftc/locks/*.lock 与 workstation/* 分支 ref'], tasks: ['M1-LPB-01'], ref: 'interface-freeze.md §10.6' },
    { id: 'r-health', x: 342, y: 784, w: 274, h: 128, kind: 'decision', title: '健康门禁 6 项全过？', sub: 'treeHash=基线 · HEAD 对 · 无残留进程/锁/auto_stash · 磁盘够', icon: 'shield-check', desc: '① 每仓临时 index treeHash 严格等于 baseline.treeHash；② HEAD 等于基线 sha；③ 无本租约存活进程（start token 核对）；④ 无外部构建/index.lock 冲突（processProbe seam）；⑤ ftc 工程无 pending auto_stash；⑥ 磁盘可用空间达标。', inputs: '还原后的槽位现场', outputs: 'pass / fail(reasonCode)', invariants: ['任一不满足立即转 quarantined 并保留现场', '绝不把未核对干净的目录标 available'], tasks: ['M1-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §7.4' },
    { id: 'r-avail', x: 28, y: 790, w: 274, h: 116, kind: 'terminal', tone: 'ok', title: '单事务原子归还池（或 drain 归还人）', sub: '同事务改 state=available/disabled + released_at', icon: 'check-circle', desc: '健康门禁全过后在同一个 BEGIN IMMEDIATE 事务里同时写 pool_slots.state=available（若 drain_after_release=1 则写 disabled 且 enabled=0）、current_lease_id=NULL 与 resource_leases.state=released, released_at=now；COMMIT 后才释放宿主锁。下一任务拿到的是热缓存干净的槽位。', inputs: '健康门禁通过 + fencing 校验', outputs: 'available（带热缓存）或 disabled（用户收回）', invariants: ['不存在“槽位已 available 但租约未释放”的中间窗口', 'drain 收回的目录不会被下一个任务自动领走'], tasks: ['M1-LPB-01'], ref: 'interface-freeze.md §10.3' },

    // Bottom left: quarantine & recovery
    { id: 'q-quar', x: 48, y: 1010, w: 520, h: 104, kind: 'gate', tone: 'warn', title: '转 quarantined（enabled=0，永不自动入池）', sub: '树哈希不等 · 未归档 untracked · 残留进程 · pending auto_stash · 脚本失败', icon: 'alert-triangle', desc: '任何还原/健康/引导异常都把槽位置 quarantined 并写 last_health_json（失败原因、未归档文件清单、占用 PID、CAS 备份 sha256 引用）。quarantined 槽位对 acquire 永远不可见；不弹“强制清干净”危险按钮。', inputs: '释放/引导/对账任一阶段失败详情', outputs: '隔离槽位 + 可诊断报告', invariants: ['unarchived_untracked：未备份成功的大文件原地保留不删', 'gitdir_outside_slot：子仓 gitdir 指向槽外时拒绝任何清理写入'], tasks: ['M1-LPB-01', 'M1-LPB-02'], ref: 'interface-freeze.md §10.6' },
    { id: 'q-reconcile', x: 48, y: 1140, w: 520, h: 90, title: '崩溃恢复 reconcileOnStartup / ws pool reconcile', sub: '重启绝不把 reserved/active/releasing 直接清回 available', icon: 'refresh-cw', desc: 'daemon 启动先持 runner 单实例锁再扫非 available 的持有态槽位：若原 Agent/持锁进程仍存活（start token 匹配）则不抢；确认已死则重走“备份→精准还原→健康门禁”。人工 reconcile 同理：全过才回 available，不过留 quarantine。', inputs: '本 runner 上非 available 槽位记录', outputs: '已恢复槽位回 available（安全）或维持隔离', invariants: ['绝不因重启就盲目清空用户/任务现场', 'retain 策略归宿 disabled 供人工查看，不回 available'], tasks: ['M1-LPB-01', 'M3-LPB-01'], ref: 'directory-pool-and-parallel-mutex.md §7.5' },
    { id: 'q-cas', x: 48, y: 1250, w: 520, h: 90, kind: 'store', title: 'CAS 现场随时可找回（pool.inspect 给恢复命令）', sub: 'git bundle + patch artifact · artifact_links 引用防 GC', icon: 'file-diff', desc: 'pool.inspect 与 ws pool inspect 输出每个备份仓的 bundle/patch artifact sha256 与恢复命令（git fetch <bundle> refs/heads/*:refs/recovery/*），即使槽位被后续处理，未推送 commit 与 diff 也能精确找回。', inputs: 'lease.meta 中的 BackupManifest', outputs: 'bundle sha256、patch sha256、一键恢复指引', invariants: ['备份 artifact 必须挂 artifact_links 不被 GC', 'inspect 输出含真实分支/HEAD/baseSha 元数据'], tasks: ['M3-LPB-01', 'M1-LPB-01'], ref: 'interface-freeze.md §10.6' },

    // Bottom middle: ftc contract
    { id: 'f-env', x: 632, y: 1010, w: 590, h: 98, title: 'ftc 非交互与根定位环境硬约束', sub: 'FTC_WORKSPACE_ROOT=槽根 · FTC_PLAIN=1 + stdin ignore · 不设 CI=true', icon: 'terminal', desc: 'cwd 与 env.FTC_WORKSPACE_ROOT 同时钉死槽 canonicalPath（防从子目录向上找错根）；FTC_PLAIN=1 且 stdio stdin ignore 触发 plain 跳过 auto_stash 交互菜单；绝不设 CI=true（ftc repository_cache.py 见 CI 非空会禁用 ~/.ftc/repositories 克隆缓存！）；删除 FTC_CLI_ROOT 用槽自带 cli/（与分支 config/base 匹配）；FTC_AGENT_SESSION_ROOT 按槽隔离。', inputs: '槽 canonicalPath + stateDir', outputs: '受控 env 与 argv 前缀', invariants: ['.futuclient-root 必须 lstat 普通非 symlink 文件', '不卡 p.select 交互（plain 模式 + auto_stash 预检）'], tasks: ['M1-LPB-02'], ref: 'interface-freeze.md §10.5' },
    { id: 'f-ops', x: 632, y: 1128, w: 590, h: 98, title: 'switch / add / create / merge 授权矩阵', sub: 'create 重定义完整范围 · add 发布 config/branch · switch 前 bundle', icon: 'git-merge', desc: '切已有分支用 switch（恢复登记范围按 help 核实 --all，执行前先 bundle 防稳定版指针移动丢提交）；补模块只用 add 但 add 会发布 config/branch 故须显式授权 allowRemoteConfigPublish；create 只用于新需求分支且默认远端建分支+发布配置，local-only 仅当 help 确认才加 --no-push；merge 不自动 --force 丢 config/branch 本地提交。参数名由 ftc-help-cache 运行时读 --help 核实。', inputs: '操作意图 + auth 授权 + help 能力探测', outputs: '核实后的 argv / 授权拒绝 Gate', invariants: ['禁把 create 当“补模块/重置池”命令', '远端未授权写一律 POLICY_DENIED(remote_publish_unauthorized)'], tasks: ['M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §8.2' },
    { id: 'f-bans', x: 632, y: 1246, w: 590, h: 94, kind: 'gate', tone: 'bad', title: '硬黑名单：永不自动 push / 永不删 flock 锁文件 / 禁 wrapper 参数', sub: '禁 -W/--last-worktree/-S/--lab · -L 需全局租约 · .ftc/locks 文件永不 unlink', icon: 'lock', desc: 'spawn 前拒绝 -W/--worktree/--last-worktree（会把 CLI 指向别的目录并写 .ftc/last-worktree）、嵌套 -S/--sandbox 与 --lab；ftc push 只在用户显式发布 Gate 执行，自动清理/交付绝不调用（自动交付走 ChangeSet workstation/* Draft MR）；绝不 unlink .ftc/locks/*.lock（它们是长期保留 inode 的 fcntl.flock 文件，删了会产生两把并发锁！）。', inputs: '待执行 argv 与清理目标列表', outputs: '白名单放行 或 POLICY_DENIED(forbidden_ftc_flag)', invariants: ['.ftc/locks/*.lock inode 全程不变（测试断言）', '个人 ~/.ftc/settings.yaml 默认禁写'], tasks: ['M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §二、§8.1' },

    // Bottom right: script sandbox
    { id: 's-cfg', x: 1286, y: 1010, w: 566, h: 98, title: 'ScriptBootstrapSpec：脚本路径与指纹钉死', sub: 'argv 数组禁 sh -c · realpath 在槽内 · sha256 核对', icon: 'file', desc: '面向“跟仓通过脚本拉取各子仓”的非 ftc 工程：argv 强制数组（拒绝 sh/bash -c 拼接）；脚本相对路径 realpath 后必须组件边界在槽内（拒绝 symlink 逃逸到 FutuClient1），绝对路径须在白名单；配置 sha256 时实时哈希完全一致才允许执行。', inputs: 'BootstrapSpec(kind=script) + 槽 canonicalPath', outputs: '校验通过的脚本调用计划', invariants: ['sha256 不符抛 script_sha256_mismatch 且零执行', 'cwdRelPath 禁绝对路径与 `..`'], tasks: ['M0-CON-06', 'M1-LPB-02'], ref: 'interface-freeze.md §10.6' },
    { id: 's-run', x: 1286, y: 1128, w: 566, h: 98, title: '脚本沙箱运行与进程组回收', sub: '最小 env 白名单 · 独立 pgid 登记 managed_processes · start token 杀组', icon: 'cpu', desc: 'detached=true 独立进程组 spawn（shell:false, stdin ignore），env 只给 PATH/HOME 等基础项 + envAllowlist（不整包继承宿主 token）+ GIT_TERMINAL_PROMPT=0；启动即写 managed_processes(pid,pgid,process_start_token)。超时（默认 15min）或取消：核对 leader start token 后只对本 pgid SIGTERM→宽限→SIGKILL。', inputs: '脚本计划 + AbortSignal + timeoutMs', outputs: '退出码 / 超时事件 + 完整日志 CAS', invariants: ['绝不误杀同用户无关进程（token 不符不杀）', '所有输出有字节上限防撑爆内存'], tasks: ['M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §8.3' },
    { id: 's-check', x: 1286, y: 1246, w: 566, h: 94, kind: 'decision', tone: 'accent', title: '退出码 0 ≠ 槽位可用（落盘核验）', sub: 'exit≠0/超时→直接 quarantine；exit=0→验标记与 gitCommonDir 在槽内', icon: 'shield-check', desc: '脚本失败/超时/取消后目录可能只拉了一半子仓，一律转 quarantined(bootstrap_script_failed) 绝不还池。即使 exit 0，也要落盘核验 .futuclient-root 存在、声明子仓为 git 仓且各仓 gitCommonDir realpath 在槽内（独立 clone 而非指向外部仓的 worktree），全过才更新基线交任务使用。', inputs: '脚本退出状态 + 槽内文件系统实际状态', outputs: '就绪可用槽位 或 quarantined', invariants: ['拉了一半子仓的槽位绝不被下一个任务领到', '不信脚本自报成功，以 git 落盘核验为准'], tasks: ['M1-LPB-02'], ref: 'directory-pool-and-parallel-mutex.md §8.3' },
  ],
  edges: [
    { from: 'n-cfg', to: 'n-router', fromSide: 'right', toSide: 'left' },
    { from: 'n-router', to: 'n-rule', fromSide: 'right', toSide: 'left', kind: 'dash' },

    // Router fan-out (closest branches get deeper channel y to avoid crossing verticals)
    { from: 'n-router', to: 's-wt', fromSide: 'bottom', toSide: 'top', via: [[744, 148], [248, 148]], kind: '' },
    { from: 'n-router', to: 's-other', fromSide: 'bottom', toSide: 'top', via: [[744, 156], [1652, 156]], kind: '' },
    { from: 'n-router', to: 's-ftcwt', fromSide: 'bottom', toSide: 'top', via: [[744, 168], [716, 168]], kind: 'accent' },
    { from: 'n-router', to: 's-pool', fromSide: 'bottom', toSide: 'top', via: [[744, 178], [1184, 178]], kind: 'accent' },

    // Entry into pool flow
    { from: 's-pool', to: 'p-import', label: 'directory-pool 策略进入目录池申领主链', fromSide: 'bottom', toSide: 'top', via: [[1184, 312], [165, 312]], labelAt: [665, 312], kind: 'accent' },

    // Pool lifecycle chain left -> right
    { from: 'p-import', to: 'p-admit', fromSide: 'right', toSide: 'left' },
    { from: 'p-admit', to: 'p-pick', fromSide: 'right', toSide: 'left' },
    { from: 'p-pick', to: 'p-lease', fromSide: 'right', toSide: 'left' },
    { from: 'p-lease', to: 'p-prep', fromSide: 'right', toSide: 'left' },
    { from: 'p-prep', to: 'p-run', fromSide: 'right', toSide: 'left' },

    // LeaseCoordinator fans into 4 mutex layers (no node crossings, no vertical crossings)
    { from: 'p-lease', to: 'm-l1', fromSide: 'bottom', toSide: 'top', via: [[1107, 486], [248, 486]], kind: 'accent' },
    { from: 'p-lease', to: 'm-l4', fromSide: 'bottom', toSide: 'top', via: [[1107, 494], [1652, 494]], kind: 'accent' },
    { from: 'p-lease', to: 'm-l2', fromSide: 'bottom', toSide: 'top', via: [[1107, 502], [716, 502]], kind: 'dash' },
    { from: 'p-lease', to: 'm-l3', fromSide: 'bottom', toSide: 'top', via: [[1107, 510], [1184, 510]], kind: 'dash' },

    // Right gutter wrap from task execution to two-phase release
    { from: 'p-run', to: 'r-phase1', label: '任务完成 / 失败 / 取消触发 release', fromSide: 'right', toSide: 'right', via: [[1886, 418], [1886, 848]], labelAt: [1735, 742], kind: 'accent' },

    // Release chain right -> left
    { from: 'r-phase1', to: 'r-stop', fromSide: 'left', toSide: 'right' },
    { from: 'r-stop', to: 'r-backup', fromSide: 'left', toSide: 'right' },
    { from: 'r-backup', to: 'r-restore', fromSide: 'left', toSide: 'right' },
    { from: 'r-restore', to: 'r-health', fromSide: 'left', toSide: 'right' },
    { from: 'r-health', to: 'r-avail', fromSide: 'left', toSide: 'right', kind: 'ok' },

    // Health fail -> quarantine (two clean non-crossing routes)
    { from: 'r-health', to: 'q-quar', label: '任一不过', fromSide: 'bottom', toSide: 'top', via: [[479, 938], [308, 938]], labelAt: [394, 938], kind: 'warn' },
    { from: 'r-restore', to: 'q-quar', fromSide: 'bottom', toSide: 'right', via: [[793, 948], [590, 948], [590, 1062]], kind: 'dash' },

    // Quarantine panel internal + recovery path back to available
    { from: 'q-quar', to: 'q-reconcile', fromSide: 'bottom', toSide: 'top' },
    { from: 'q-reconcile', to: 'q-cas', fromSide: 'bottom', toSide: 'top', kind: 'dash' },
    { from: 'q-reconcile', to: 'r-avail', fromSide: 'left', toSide: 'left', via: [[14, 1185], [14, 848]], kind: 'ok' },

    // Reference panels internal chains
    { from: 'f-env', to: 'f-ops', fromSide: 'bottom', toSide: 'top' },
    { from: 'f-ops', to: 'f-bans', fromSide: 'bottom', toSide: 'top' },
    { from: 's-cfg', to: 's-run', fromSide: 'bottom', toSide: 'top' },
    { from: 's-run', to: 's-check', fromSide: 'bottom', toSide: 'top' },
  ],
  scenarios: [
    {
      id: 'pool-3-tasks-flow',
      title: '剧本 A：3 个并发任务来抢目录池 → 前 2 个拿专用槽位、第 3 个绝不抢 FutuClient1；A 释放后热缓存归还',
      steps: [
        { node: 'n-cfg', text: '你的 FutuClient 工程在 .workstation.yml 配 isolationPolicy: directory-pool，pool.ownership 默认 dedicated（只分 AI 专用槽位），bootstrap.kind=ftc。' },
        { node: 'n-rule', text: '为什么默认这么严？只读核实你本机 FutuClient1..6 全部在活跃分支上，FutuClient1 还有未提交的 build-logic 修改——它们不是空闲沙箱，默认绝不能派任务上去。' },
        { node: 's-pool', text: '推荐结构：为 AI 单独建专用槽位池目录（如 /Users/tbd/Git/FutuPool/A1..A4），与手用的 FutuClient1..6 物理分开，每个槽位预热挂载常用子仓并保留热编译缓存。' },
        { node: 'p-import', text: '即使你把现有 FutuClient1..6 登记进来（ws pool import），它们也只会落 admission_pending + enabled=0，在池里只读可见但一个任务也不会分到。' },
        { node: 'p-admit', text: '只有你对专用槽位 A1、A2 执行了 admit（健康检查通过并记录基线 treeHash），它们才变成 available；FutuClient1 保持 admission_pending。' },
        { node: 'p-pick', text: '现在同时来了 3 个并发任务：A1、A2 各被一个任务通过 BEGIN IMMEDIATE 条件 UPDATE CAS 抢到（state 改 reserved、fencing_generation 各 +1），另外两个请求即使同时到也更新 0 行失败。' },
        { node: 'p-lease', text: '抢到 CAS 的任务还要过 LeaseCoordinator：按字典序非阻塞拿宿主锁、在主库插 resource_leases 唯一活跃租约、fencingToken 单调递增，全部成功才转 active。' },
        { node: 'm-l2', text: '就算你另开了一个不同 --state-dir 的 workstationd 实例（不同主 SQLite DB），L2 的 SQLite 锁库 BEGIN IMMEDIATE 也由操作系统挡住第二个进程，绝不会两人同时进 A1。' },
        { node: 'm-l3', text: '如果有人想同时在父目录 /Users/tbd/Git 跑 in-place-locked，L3 会发现它与槽位 /Users/tbd/Git/FutuPool/A1 路径互为祖先后代而直接拒绝（path_overlap）；而 FutuClient1 和 FutuClient10 路径不重叠可以并行。' },
        { node: 'm-l4', text: '第 3 个任务此时：A1、A2 都不是 available，FutuClient1 又是未准入 borrowed/dedicated 非池目录——它绝不会去抢 FutuClient1，只会在 maxWaitMs 内排队或收到 pool_exhausted。' },
        { node: 'p-run', text: '前 2 个任务各自在独占槽位里改代码、跑模拟器（各自租不同 WS-* 模拟器 UDID，重型编译受 build-permit 默认 2 槽信号量控制），上层看到的只是普通 WorkspaceSet。' },
        { node: 'r-phase1', text: '任务 1 完成触发释放：第一步先在事务里把 A1 改成 releasing，租约 released_at 仍为 NULL、宿主锁不放——清理期间第 3 个排队任务照样领不到 A1！' },
        { node: 'r-backup', text: '释放③ 全量备份：先筛出含未推送 commit（含 ftc merge 在 config/branch 产生）的仓打增量 git bundle 并 verify 后存进 CAS（干净仓不打 bundle），外加 diff 和 untracked 归档。' },
        { node: 'r-restore', text: '释放④ 精准还原：只按清单恢复相对基线变化的 tracked 文件、只删已确认归档的 untracked 文件；Pods/、build/ 等热编译缓存完全保留，下一次增量编译依然很快！' },
        { node: 'r-health', text: '健康门禁核对：每仓临时 index 算出的 treeHash 与基线完全一致、无残留本租约进程、无 pending auto_stash。' },
        { node: 'r-avail', text: '全过后在同一个事务里把 A1 改回 available 并把租约标记 released，提交后才放宿主锁——现在排队的第 3 个任务立即领到干净且带热缓存的 A1！' },
      ],
    },
    {
      id: 'pool-fault-quarantine-flow',
      title: '剧本 B：外部异常 / 脚本拉一半失败 / 未归档大文件 → 隔离 quarantine 不连坐下一个任务，现场可从 CAS 找回',
      steps: [
        { node: 'n-router', text: '另一个非 ftc 工程也是“跟仓 + 脚本拉子仓”：bootstrap.kind=script，配 argv 数组与脚本 sha256 指纹。' },
        { node: 's-cfg', text: '脚本进入沙箱前先过指纹关：如果脚本文件被改过导致 sha256 不符，直接 POLICY_DENIED(script_sha256_mismatch)，一行脚本代码都不会执行。' },
        { node: 's-run', text: '指纹通过后脚本在独立进程组运行并登记 managed_processes(pid, pgid, process_start_token)，stdin 关闭防交互卡死。' },
        { node: 's-check', text: '脚本跑到第 8 分钟超时退出（或被取消）：只杀本 pgid（核对 start token，不误杀别的进程），并且因为子仓可能只拉了一半，直接把该槽位送进 quarantined！即使 exit 0 也要落盘验子仓 gitCommonDir 在槽内。' },
        { node: 'q-quar', text: '进入 quarantined 的槽位 enabled=0、state=quarantined，任何并发 acquire 都不会选它——绝不把半拉子工程交给下一个 Agent。' },
        { node: 'r-backup', text: '另一种情况：任务正常结束释放，但备份发现有个 120MB 的未忽略 untracked 文件超过归档上限（记入 skippedUnarchived）——备份不丢已提交内容，但未归档文件绝不删除。' },
        { node: 'r-health', text: '健康门禁或还原前置检查发现未归档 untracked / treeHash 不等于基线 → 判定不过，走 quarantine 分支，现场原封不动保留给人看。' },
        { node: 'q-quar', text: '如果是 ftc 工程检测到 .ftc/auto_stash 有上次未恢复的自动暂存记录，同样预检拦截进 quarantine 并挂恢复 Gate，绝不静默丢弃或让 ftc 卡在 p.select 交互菜单。' },
        { node: 'q-reconcile', text: '哪怕 workstationd 在释放清理中途被 SIGKILL 强杀，重启 reconcileOnStartup 也绝不把 reserved/active/releasing 槽位直接清回 available，而是重新走备份+还原+健康门禁。' },
        { node: 'q-cas', text: '你想找回刚才任务写的代码或未推送 commit？运行 ws pool inspect <slotId> 就能拿到 CAS bundle 与 patch 的 sha256 和 git fetch 恢复命令（备份挂了 artifact_links 不会被 GC）。' },
        { node: 'r-avail', text: '确认现场已备份、执行 reconcile 后 treeHash 与基线完全一致、残留进程清零，槽位才重新回到 available 接新任务；若你选择保留现场自己看，则转 disabled 而不进池。' },
      ],
    },
  ],
});
