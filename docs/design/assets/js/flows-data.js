// Data management, retention, reversible CAS GC, capacity watermarks, and consistent snapshot/restore.
globalThis.WORKSTATION_FLOWS = globalThis.WORKSTATION_FLOWS || [];
globalThis.WORKSTATION_FLOWS.push({
  id: 'data-lifecycle',
  group: 'workspace',
  title: '数据管理全生命周期：引用收口、可逆 GC、冷归档与备份恢复',
  shortTitle: '数据生命周期与存储治理',
  badge: '数据管理专篇落地',
  lead: '补齐数据管理中“写入正确性”之后的“存多久、占多少盘、怎么安全回收、怎么一致备份与恢复”：28 张逻辑表各有唯一 SSOT 写入方；所有业务对 CAS 的引用同事务收口到 artifact_links；Retention 先验证归档/解 links 再删行，热事件只按连续前缀裁剪（不留洞导致订阅者静默丢事件）；CAS GC 用 .gc-trash 可逆 rename + 外键 NO ACTION 兜底 + COMMIT 后 unlink 并带崩溃自愈；快照用 VACUUM INTO + 暂停 GC 不停业务写做到不撕裂，恢复必须先净化历史租约再上线。',
  badges: ['FTS 触发器同步删 · 禁 DELETE tasks 防 CASCADE', '统一 artifact_links 收口 · .gc-trash 可逆 GC 不丢文件', '连续前缀冷归档 · 无停机 VACUUM INTO 快照 · 恢复净化'],
  width: 1900,
  height: 1340,
  groups: [
    { id: 'gd1', title: '1 · 数据存储全景与 SSOT 分工', x: 20, y: 10, w: 1860, h: 134 },
    { id: 'gd-write', title: '2 · 写路径同事务原子提交与引用收口', x: 20, y: 336, w: 1860, h: 166, tone: 'accent' },
    { id: 'g-ret', title: 'Retention 与事件冷归档', x: 20, y: 560, w: 920, h: 316, tone: 'accent' },
    { id: 'g-gc', title: 'CAS 可逆安全 GC', x: 960, y: 560, w: 920, h: 316, tone: 'warn' },
    { id: 'g-cap', title: '磁盘容量水位', x: 20, y: 960, w: 620, h: 360 },
    { id: 'g-bak', title: '一致性快照与恢复净化', x: 668, y: 960, w: 1212, h: 360, tone: 'accent' },
  ],
  nodes: [
    { id: 'd-principle', x: 44, y: 50, w: 570, h: 80, kind: 'gate', tone: 'accent', title: '七条数据总纲（SSOT 分层 · 同步事务 · 先验证后删）', sub: '元数据绝不写入被测 worktree · 大对象外置 CAS 不可变 · 软清理优先', icon: 'shield-check', desc: '持久权威只在 SQLite 主库与不可变 CAS；内存索引/UI/流式缓冲均为可重建投影。写路径在单个同步 BEGIN IMMEDIATE 事务内提交（禁 await/Promise）；网络/子进程副作用一律经 Outbox 在事务外执行。', inputs: '所有读写请求', outputs: '一致落盘的状态与事件', invariants: ['元数据写 worktree 会改变 treeHash 导致证据永远 stale（严禁）', 'inTransaction 内禁 await'], tasks: ['M0-STO-01', 'M0-STO-02'], ref: 'data-management-and-lifecycle.md §一' },
    { id: 'd-perm', x: 650, y: 50, w: 570, h: 80, title: '权限与隐私底线（0700/0600 · SecretRef · FTS 白名单）', sub: 'bundle 含完整源码历史按机密处理 · Secret 不进事件/FTS/日志', icon: 'lock', desc: '所有数据目录 0700，DB/WAL/SHM/CAS/备份/归档文件 0600（不受 umask 漂移影响）。SecretRef 只在 Job spawn env 注入时解析；FTS body 只写脱敏后白名单摘要文本（标题/preview），不索引工具原始 stdout。', inputs: '文件创建 / 事件写入 / 密钥引用', outputs: '受权限与脱敏保护的数据', invariants: ['CAS git bundle 按源码机密级别保护（0600 + 7d rolling TTL）', '权限测试断言 stat.mode'], tasks: ['M0-ART-01', 'M3-PRF-01'], ref: 'data-management-and-lifecycle.md §九' },
    { id: 'd-owner', x: 1256, y: 50, w: 608, h: 80, kind: 'gate', tone: 'warn', title: '禁直接 DELETE tasks / threads（实测 CASCADE 抹审计）', sub: '实测 work_units / workspace_sets / gates 对 tasks 为 ON DELETE CASCADE', icon: 'alert-triangle', desc: '物理删一行 tasks 会经 ON DELETE CASCADE 连带删除 work_units、workspace_sets（再连带 workspace_set_repos）与 gates，而 events 只 SET NULL 留下孤儿正文。日常清理只删显式白名单子表历史；用户主动清除内容走软清理保留审计壳。', inputs: '清理/purge 请求', outputs: '安全内容擦除或拒绝', invariants: ['运行期与 retention 绝不 DELETE tasks/threads', 'purge 软清理保持 tasks.status 原合法终态枚举不变'], tasks: ['M0-STO-01', 'M1-DLC-01'], ref: 'data-management-and-lifecycle.md §3.3' },

    { id: 'd-s-db', x: 28, y: 182, w: 440, h: 104, title: '主库 workstation.db（28 张逻辑表）', sub: 'WAL + synchronous=NORMAL（可配 FULL）· FK=ON · busy_timeout=5s', icon: 'database', desc: '001_core.sql 预置 28 张逻辑表（含 pool_backups 与 events_fts_ad 触发器）。meta 表存 storage.oldest_available_seq（初值 1 单调不减）。所有写事务单写者串行。', inputs: 'SQL 事务', outputs: '事件账本/投影/租约/CAS 元数据', invariants: ['迁移单事务 + checksum + min_reader_version，失败绝不删库', 'DB 目录 0700、文件 0600'], tasks: ['M0-STO-01'], ref: 'interface-freeze.md §2、§11.1' },
    { id: 'd-s-cas', x: 496, y: 182, w: 440, h: 104, title: 'CAS 文件树 artifacts/（不可变大对象）', sub: '<aa>/<bb>/<sha256> · .tmp 在途 · .gc-trash 隔离 · 0600', icon: 'box', desc: 'putStream 写 .tmp（0600）边算 sha256 边限大小（单对象默认上限 2GB）再原子 rename 进分片目录；元数据入 artifacts 表（含 keep_until 保护列）。', inputs: '流式日志/diff/bundle/截图/xcresult 字节', outputs: '按 sha256 寻址的不可变文件 + artifacts 行', invariants: ['重复内容秒返同对象；keep_until 只延长不缩短', 'readSlice 单次 ≤1MB 防 OOM'], tasks: ['M0-ART-01'], ref: 'data-management-and-lifecycle.md §五' },
    { id: 'd-s-arch', x: 964, y: 182, w: 440, h: 104, kind: 'store', title: '冷归档与一致性快照目录（长期留存）', sub: 'archive/events/*.jsonl.gz + manifest · snapshots/snap-*', icon: 'folder', desc: '冷归档与快照是独立于热库的长期可追溯文件（权限 0600/0700），不参与 CAS 自动 GC；只有用户显式清理冷归档或快照代数轮换（保留最近 3 代）才删除。', inputs: '冷归档事件流 / 快照 DB 与 CAS 副本', outputs: '带 sha256 manifest 的可验证归档', invariants: ['冷归档绝不自动删（必须显式人工/命令清理）', '快照轮换只删自建且含合法 snapshot.json 的 snap-* 目录'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §6.4、§八' },
    { id: 'd-s-ext', x: 1432, y: 182, w: 440, h: 104, title: '外部目录：槽位热缓存 / Git refs / 原生会话', sub: 'Pods/build 缓存 · refs/workstation/* · omp JSONL', icon: 'folder', desc: '池槽位与 worktree 的工作区文件、DerivedData（~/.workstation/derived-data/<slotId> 跨任务热缓存、跨槽位隔离）、Git 隐藏 refs（只新增）与 omp 原生 session JSONL（官方 pack/unpack 迁移）各有独立生命周期，不进主库 CAS GC。', inputs: '工作区登记行 / 租约状态', outputs: '受控的工作目录与编译缓存', invariants: ['池热缓存 Pods/build 在释放精准还原时保留', 'omp 跨机只走官方 pack/unpack + treeHash 对齐'], tasks: ['M1-LPB-01', 'M0-WSM-03'], ref: 'data-management-and-lifecycle.md §2' },

    // Band 2: write path chain (5 cards, w=340, x=28+374*i)
    { id: 'w-cmd', x: 28, y: 380, w: 340, h: 112, title: '① commitCommand 同步事务入口', sub: 'BEGIN IMMEDIATE · 禁嵌套 · 禁 Promise/await', icon: 'zap', desc: 'M0-STO-02 入口：先查 command_receipts（同 commandId 同 payloadHash 直接返回首次结果，不同 hash 抛 IDEMPOTENCY_CONFLICT），在同一同步事务内执行后续全部写入。', inputs: 'commandId + payloadHash + events + outboxEffects', outputs: '事务提交或整体 ROLLBACK', invariants: ['事务内绝无外部子进程/网络调用', '投影 applyProjection 抛错整笔回滚'], tasks: ['M0-STO-02'], ref: 'interface-freeze.md §2.2' },
    { id: 'w-ev', x: 402, y: 380, w: 340, h: 112, title: '② events + 触发器同步 FTS', sub: '显式 rowid=seq 写白名单脱敏 body · 删靠触发器', icon: 'list', desc: '同事务插 events（event_id UNIQUE、dedupe_key 部分唯一）并更新 thread_heads.last_seq；FTS 显式以 rowid=events.seq 写入且 body 只放脱敏标题/摘要 preview（>16KB 文本外置 CAS 存 preview+sha）。删除 events 全由 events_fts_ad 触发器清 FTS。', inputs: '规范化脱敏事件 + 可选 artifactRefs', outputs: 'events / thread_heads / events_fts 行', invariants: ['rowid 必须等于 events.seq（否则触发器失配）', '严禁把原始工具 stdout/完整 payload_json 塞 FTS'], tasks: ['M0-STO-02'], ref: 'interface-freeze.md §11.1' },
    { id: 'w-links', x: 776, y: 380, w: 340, h: 112, tone: 'accent', title: '③ 同事务写 artifact_links 收口引用', sub: 'event → (event, eventId) · outbox → (outbox, id)', icon: 'link', desc: '凡是业务里要引用的 CAS sha（events.artifactRefs、outbox payload 的 artifactRefs、jobs 完成时的 stdout_sha256/stderr_sha256）都在写业务行的同一事务写 artifact_links。owner_kind 只用冻结合法值（直接参数化 SQL 或 linkArtifactsInTx）。', inputs: '业务行主键 + 外置 artifact sha256 列表', outputs: 'artifact_links 引用行（同 sha 强保护）', invariants: ['有业务引用就必须有 link（否则 GC 无法知道它活着）', 'outbox 到 done 终态也不立刻解 link（留到 TTL 清理）'], tasks: ['M0-STO-02', 'M0-ART-01'], ref: 'interface-freeze.md §11.3' },
    { id: 'w-outbox', x: 1150, y: 380, w: 340, h: 112, title: '④ outbox + receipts 同事务入队', sub: '分 lane · dedupe_key UNIQUE · lease_owner/generation', icon: 'send', desc: '同事务写 outbox（lane、status=pending、not_before、dedupe_key 唯一）与 command_receipts(status=committed, result_json)。投影同步更新（失败则 receipt/outbox/events/links 全部回滚）。', inputs: 'effect 描述 + lane 配置', outputs: '持久化待执行副作用队列', invariants: ['cancel/control lane 永不被 build/agent lane 堵死', 'inbox_dedup(source, external_id) 防外部重复回调'], tasks: ['M0-STO-02', 'M0-KRN-03'], ref: 'interface-freeze.md §2' },
    { id: 'w-commit', x: 1524, y: 380, w: 340, h: 112, tone: 'ok', title: '⑤ COMMIT 后才跑 Outbox 副作用', sub: '事务外执行子进程/网络 · 租约心跳 · 崩溃安全重试', icon: 'check-circle', desc: '事务 COMMIT 后 OutboxDispatcher 按 lane 并发上限 claimOutbox（UPDATE ... RETURNING 或单事务领取未过期租约），完成时 completeOutbox 校验 leaseOwner 与 generation（过期旧 worker 提交被拒）；进程崩溃后 leased 过期项可被安全接管。', inputs: 'committed outbox 行', outputs: '外部副作用执行结果 + completeOutbox', invariants: ['副作用结果以 effect_failed/成功命令回到事件账本', 'TTL 过期不盲抢仍存活租约'], tasks: ['M0-KRN-03', 'M0-STO-02'], ref: 'data-management-and-lifecycle.md §一' },

    // Band 3 left: Retention (top row TTL track, bottom row archive track)
    { id: 'r-policy', x: 44, y: 610, w: 420, h: 104, title: '默认 TTL 参数表（M1-DLC-01 冻结）', sub: 'outbox 终态 7d / failed 14d · inbox 30d(≥7d) · receipts 30d', icon: 'clock', desc: 'DEFAULT_LIFECYCLE_POLICY：outbox done/cancelled/orphaned 7d、failed 14d（pending/leased 未过期永不删）；inbox_dedup 30d（下限强制 7d 防迟到重放）；command_receipts 终态 30d；released resource_leases 历史 90d（SQL 写死 released_at IS NOT NULL）。', inputs: '时钟 now + policy 覆盖配置', outputs: '各表安全清理候选条件', invariants: ['inboxDedupTtlMs 下限 7d 小于即抛 INVALID_INPUT', '禁 DELETE tasks/threads 与未释放租约'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §6.1' },
    { id: 'r-clean', x: 496, y: 610, w: 420, h: 104, title: 'sweepRetention 小批清理（≤1000 行/事务）', sub: '先同事务解 links 再删业务行 · 支持 dryRun 零写入预览', icon: 'filter', desc: '清理终态 outbox 时在同一事务先删除 owner_kind=outbox 的 artifact_links 再删 outbox 行（让 CAS GC 后续安全回收大日志/截图）；pool rolling 备份解 links 并标 pool_backups.cleaned_at（审计 manifest sha 保留）。dryRun 只返回候选统计。', inputs: 'sweepRetention({ db, now, policy, dryRun })', outputs: '清理计数报告（候选/删除/解 link 数）', invariants: ['单事务 ≤1000 行防长锁卡写者', 'storage 包通过注入 UnlinkOwnerPort 解 links，不反向 import 其他包'], tasks: ['M1-DLC-01'], ref: 'interface-freeze.md §11.4、§11.6' },
    { id: 'r-prefix', x: 44, y: 740, w: 420, h: 104, kind: 'decision', title: '连续前缀铁律（绝不留 seq 中间空洞）', sub: '为什么：删 [10,20) 会让 afterSeq=5 订阅者静默丢 10..19 且收不到旧游标错', icon: 'route', desc: '数学保证：已删集合必须是最小 seq 的连续前缀 [1, k)，则 afterSeq < oldestAvailableSeq-1 当且仅当客户端缺数据——零漏报零误报。安全 cutoff 取时间 cutoff 与非豁免 thread 的 context_boundary_seq 最小值；仅对已终态、闲置 >14d 且无活跃 binding 的 thread 记录归档后豁免，防废弃线程卡死全局清理。', inputs: '各 thread_heads.context_boundary_seq + 时间 cutoff', outputs: '安全连续裁剪区间 [fromSeq, toSeq)', invariants: ['thread context_boundary_seq 未覆盖的未交接上下文绝不裁', 'cutoff 必须沿连续前缀遇到首个受限 seq 即停'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §6.2、§6.3' },
    { id: 'r-archive', x: 496, y: 740, w: 420, h: 104, title: '先 gzip 归档验证，后单事务裁剪推进游标', sub: '写 .jsonl.gz + sha256 manifest fsync → 删 events 触发器清 FTS', icon: 'download', desc: '把 [fromSeq, toSeq) 按 seq 流式写 events-*.jsonl.gz（node:zlib createGzip，边写边算 gzip sha256，fsync 后 rename）并落 manifest.json（0600）。随后进 BEGIN IMMEDIATE 校验 meta oldest_available_seq 仍为 fromSeq → 分批 DELETE events（触发器自动清 FTS）→ 解对应 event links → 更新游标 → COMMIT。', inputs: '已选定安全区间事件行', outputs: '冷归档文件 + 连续热库后缀 + 新 oldest_available_seq', invariants: ['归档写失败绝不删热库', 'pageEvents 游标过旧抛 VERSION_CONFLICT(reasonCode=history_archived)，M5 映射 snapshot_required'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §6.4' },

    // Band 3 right: reversible CAS GC (serpentine 1 TL -> 2 TR -> 3 BR -> 4 BL)
    { id: 'g-orphan', x: 980, y: 610, w: 420, h: 104, title: '① 前置：备份租约检查 + 孤儿 link 对账', sub: 'cas-backup-gc 持有中则本轮推迟 · 只清已注册且表存在的孤儿 link', icon: 'shield', desc: 'GC 前先跑 recoverGcTrash 自愈，并检查 cas-backup-gc 租约（有一致性快照正在拷 CAS 则直接 deferred 返回不删）。对 ARTIFACT_OWNER_KINDS 内置 9 类（task/work_unit/event/outbox/job/session_binding/pool_backup/workspace_set/checkpoint）及后续注册单列映射：宿主表在 sqlite_master 存在才按 NOT EXISTS 小批删孤儿 link；未注册/表未建一律跳过保留。', inputs: 'artifact_links 全表（分页）+ sqlite_master 表清单', outputs: '清理掉无主孤儿 link 后的引用图', invariants: ['未注册 owner_kind 绝不盲删 link', '只删 link 行不动任何业务表'], tasks: ['M0-ART-01'], ref: 'interface-freeze.md §11.3' },
    { id: 'g-cand', x: 1432, y: 610, w: 424, h: 104, title: '② 纯 SQL 候选筛选（零 JSON 扫描）', sub: '无 link · keep_until 已过或 NULL · created_at < now - 15min', icon: 'database', desc: '一条参数化 SELECT：WHERE created_at < now-graceMs AND (keep_until IS NULL OR keep_until < now) AND NOT EXISTS (SELECT 1 FROM artifact_links l WHERE l.sha256=a.sha256) LIMIT maxItems(默认 500)。graceMs 默认固定 15 分钟（下限 1 分钟），保护 put 后尚未 link 的在途窗口；绝不 LIKE 扫 payload_json 也不用 ref_count。', inputs: 'now + graceMs(默认 900000ms) + 条数上限', outputs: '候选 sha256 / rel_path / bytes 列表', invariants: ['dryRun 只返回候选统计不动文件和 DB', 'keep_until 合并只延长不缩短'], tasks: ['M0-ART-01'], ref: 'data-management-and-lifecycle.md §5.2、§5.3' },
    { id: 'g-rename', x: 1432, y: 740, w: 424, h: 104, tone: 'warn', title: '③ 阶段 A：rename 到 .gc-trash（不 unlink）', sub: '同文件系统原子 rename · 文件 IO 在 DB 事务外执行', icon: 'rotate-ccw', desc: '对每个候选文件执行 fs.renameSync 从 artifacts/<aa>/<bb>/<sha> 移到同卷 <casRoot>/.gc-trash/<sha>（原子、瞬间、可逆）。绝对不在 DB 事务里 unlink 文件（否则回滚后 DB 记录还在而文件已没）。若源文件 ENOENT 则记录并仅清理元数据。', inputs: '候选 sha 的原路径', outputs: '.gc-trash 中的隔离文件（尚未真正删）', invariants: ['同卷 rename 原子可逆，保持 0600 权限', '文件 IO 绝不放在 BEGIN IMMEDIATE 写事务内'], tasks: ['M0-ART-01'], ref: 'data-management-and-lifecycle.md §5.3' },
    { id: 'g-delete', x: 980, y: 740, w: 420, h: 104, kind: 'decision', tone: 'ok', title: '④ 阶段 B：短事务 DELETE → 外键 NO ACTION 裁决', sub: '成功 COMMIT 后才 unlink trash · 失败/新 link 冲突则 rename 还原', icon: 'check-circle', desc: '开 BEGIN IMMEDIATE 执行 DELETE FROM artifacts WHERE sha256=?：若恰有并发事务在阶段 A 后插入了新 artifact_links，外键 NO ACTION 抛 FOREIGN KEY 错误 → ROLLBACK 并立即把 trash 文件 rename 回原路径（restored）！只有 COMMIT 成功返回后才 unlink trash（deleted）。启动 recoverGcTrash 按“DB 有行→rename 还原、DB 无行→unlink trash”覆盖任意时刻崩溃。', inputs: '.gc-trash/<sha> + 当前事务结果', outputs: '已安全回收 或 已完整还原的对象', invariants: ['四格崩溃矩阵（rename 前后/COMMIT 前后）全部收敛一致', '测试强制注入并发新 link 与两阶段崩溃验证不丢文件'], tasks: ['M0-ART-01'], ref: 'data-management-and-lifecycle.md §5.4' },

    // Band 4 left: capacity watermarks
    { id: 'c-meter', x: 40, y: 1010, w: 580, h: 86, title: '容量指标采集（零 shell df 子进程）', sub: 'SQL SUM(bytes) · fs.statfsSync(bavail*bsize) · DB/-wal stat', icon: 'activity', desc: 'M1-DLC-01 watermarks.ts 用 SQL SUM(artifacts.bytes) 算 CAS 总字节（带 objects 计数）、Node 24 内置 fs.statfsSync(stateDir) 的 bavail*bsize 算非 root 真实可用盘字节（已实测），并 statSync 读取 workstation.db 与 -wal 体积。', inputs: 'artifacts 表 + stateDir 文件系统', outputs: 'CapacityReport（casBytes / freeDiskBytes / dbBytes）', invariants: ['bavail 而非 bfree（扣除 root 保留块）', '只读探测无副作用'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §7.1' },
    { id: 'c-level', x: 40, y: 1122, w: 580, h: 86, kind: 'decision', title: '四级水位判定（高低水位迟滞防抖动）', sub: 'ok · warn(<40GiB free) · pressure(CAS>20GiB→清至<12GiB) · critical(<20GiB free)', icon: 'sliders', desc: '默认阈值：casHighBytes=20GiB、casLowBytes=12GiB（进入 pressure 后清理至低于 12GiB 才回 ok，防边界震荡）、warnFreeDiskBytes=40GiB、minFreeDiskBytes=20GiB。pressure 触发 collectGarbage + sweepRetention 清理安全项；连续清理后仍不降再升保护。', inputs: 'CapacityReport + 当前水位状态', outputs: 'level ∈ ok | warn | pressure | critical', invariants: ['迟滞回差防止在阈值边缘反复 GC', '清理只针对无引用/过期安全项'], tasks: ['M1-DLC-01'], ref: 'interface-freeze.md §11.4' },
    { id: 'c-act', x: 40, y: 1234, w: 580, h: 74, kind: 'gate', tone: 'warn', title: 'critical 降级保护（绝不强删 pinned 或活跃引用腾空间）', sub: '拒非关键 >1MB 大 artifact 写入走摘要降级 · 核心事件/租约小写不阻断', icon: 'alert-triangle', desc: '磁盘低于 minFreeDiskBytes 时 canAcceptArtifactWrite 对非必要大对象（录屏、非关键副本）返回 false，上层只写截断摘要并在 evidence 标注降级原因；核心 events/状态/租约小事务照常写入防状态机停摆。', inputs: '待写入 artifact bytes + level', outputs: '允许写入 / 降级跳过并记原因', invariants: ['绝不通过删 pinned/活跃备份来强降水位', '缓存 DerivedData 清理只针对非活跃槽位且需确认'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §7.2' },

    // Band 4 right: snapshot & restore
    { id: 'b-vac', x: 688, y: 1010, w: 380, h: 112, title: '① 暂停 GC + VACUUM INTO ?', sub: '持 cas-backup-gc 租约 · 参数绑定实测可用 · 不拷活库', icon: 'database', desc: '通过 LeaseCoordinator 申领 resourceKey=cas-backup-gc 的 custom 租约让 GC 推迟删除（业务事件写入照常！）。对源库另开连接 PRAGMA wal_checkpoint(PASSIVE) 后用 db.prepare("VACUUM INTO ?").run(stagingDb) 导出一致性紧凑 DB 到同卷 .staging-<id>（绝不 cp 主库漏 WAL）。', inputs: '源库连接 + outDir + GC 互斥租约', outputs: '.staging 下自洽的 workstation.db', invariants: ['只暂停 GC 不暂停业务写入', 'staging 目录 0700 且失败只清自己的 staging'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §8.2' },
    { id: 'b-cas', x: 1088, y: 1010, w: 380, h: 112, title: '② 按快照时 manifest 拷 CAS + sha 核对', sub: 'integrity/FK 过 → 取 artifacts 清单 → cp -c clonefile → 全量 sha256', icon: 'copy', desc: '只读打开 staging DB 跑 integrity_check（须 ok）与 foreign_key_check（须空），导出当时 artifacts 表全部 (sha256, rel_path, bytes) 生成 artifacts-manifest.json。因 GC 暂停，清单内源文件保证存在；macOS 用 cp -c（APFS clonefile 秒级低占用）拷贝后逐文件核对 sha256（默认全量 verifyMode=all），权限 0600。', inputs: 'staging DB 的 artifacts 快照清单', outputs: 'staging 下逐字节校验一致的 CAS 副本', invariants: ['manifest 外新 put 的对象不拷也不影响快照自洽', '任一文件 sha 不符即中止不发布'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §8.2' },
    { id: 'b-pub', x: 1488, y: 1010, w: 372, h: 112, title: '③ 原子发布快照与代数轮换', sub: 'snapshot.json → rename 为 snap-* → 原子写 latest.json', icon: 'check-circle', desc: '写 snapshot.json（dbSha256、artifactsManifestSha256、对象数/字节数、min_reader_version、verifyMode、schemaVersion=1）后释放 GC 租约，把 .staging-<id> 原子 rename 成正式 snap-<id>，tmp+rename 更新 latest.json。保留最近 keepGenerations=3 代，只删 outDir 内名为 snap-* 且含合法 snapshot.json 且非 latest 的旧目录。', inputs: '校验完成的 staging 目录', outputs: '原子可见的完整快照 + latest.json', invariants: ['轮换 realpath 前缀校验 + 双条件自证身份防误删', '迁移前自动强制快照（库非空且存在未应用迁移时）'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §8.2' },
    { id: 'b-rest', x: 688, y: 1150, w: 1172, h: 156, kind: 'gate', tone: 'warn', title: '恢复：只写全新空目录 → 校验 + 四类“租约/锁状态净化” → 停机人工切换留后路', sub: '直接拿旧备份上线最危险的是旧 active_writer_key / leased outbox / active pool_slot 变成“幽灵占用”——必须净化！', icon: 'shield-check', desc: 'verifyAndStageRestore 拒绝非空目标目录。拷贝后校验 DB sha、integrity/FK、CAS sha（all/size/sample）与 min_reader_version 兼容，然后在副本单事务净化：① session_bindings 所有 active_writer_key 置 NULL、非终态 status 改 restored_needs_reconcile；② outbox 所有 leased 重置 pending 并清 lease_owner/expires；③ pool_slots 所有 reserved/active/releasing 改 quarantined（enabled=0，交 reconcile 还原过健康门禁才回池）；④ resource_leases 未释放行全标 released。上线时停进程 → 原目录 mv 成 .pre-restore-<ts> 留回滚后路 → 换入净化目录查权限 → 启动跑 doctor 与 reconcile，异常可秒切回原目录。', inputs: '快照目录 snapshotDir + 全新空 targetDir', outputs: 'RestoreReport（净化行数统计 + 缺失 CAS 清单）与可回滚上线目录', invariants: ['绝不原地覆盖运行中的 ~/.workstation', '恢复副本里绝不留任何 active_writer_key 或未释放租约', '缺失 CAS 文件如实列入 missingArtifacts 报告'], tasks: ['M1-DLC-01'], ref: 'data-management-and-lifecycle.md §8.3；runbooks/data-backup-and-recovery.md §4' },
  ],
  edges: [
    // Band 1 storage -> Band 2 writers (vertical drops clear of group title box [30, 252.88])
    { from: 'd-s-db', to: 'w-ev', fromSide: 'bottom', toSide: 'top', via: [[248, 314], [572, 314]], kind: '' },
    { from: 'd-s-cas', to: 'w-links', label: 'CAS 对象引用同事务收口', fromSide: 'bottom', toSide: 'top', via: [[716, 322], [946, 322]], labelAt: [831, 322], kind: 'accent' },

    // Band 2 chain left -> right
    { from: 'w-cmd', to: 'w-ev', fromSide: 'right', toSide: 'left' },
    { from: 'w-ev', to: 'w-links', fromSide: 'right', toSide: 'left' },
    { from: 'w-links', to: 'w-outbox', fromSide: 'right', toSide: 'left' },
    { from: 'w-outbox', to: 'w-commit', fromSide: 'right', toSide: 'left' },

    // Band 2 -> Band 3 (drops at x=254 outside g-ret title [30,182.32]; x=1190 outside g-gc title [970,1081.04])
    { from: 'w-ev', to: 'r-policy', label: 'TTL 清理 / 事件归档', fromSide: 'bottom', toSide: 'top', via: [[572, 528], [254, 528]], labelAt: [413, 528], kind: '' },
    { from: 'w-outbox', to: 'g-orphan', fromSide: 'bottom', toSide: 'top', via: [[1320, 534], [1190, 534]], kind: 'warn' },

    // Retention group internal tracks (clean straight hops)
    { from: 'r-policy', to: 'r-clean', fromSide: 'right', toSide: 'left' },
    { from: 'r-prefix', to: 'r-archive', fromSide: 'right', toSide: 'left' },

    // Reversible GC group serpentine 1 TL -> 2 TR -> 3 BR -> 4 BL
    { from: 'g-orphan', to: 'g-cand', fromSide: 'right', toSide: 'left' },
    { from: 'g-cand', to: 'g-rename', fromSide: 'bottom', toSide: 'top' },
    { from: 'g-rename', to: 'g-delete', fromSide: 'left', toSide: 'right' },

    // Band 3 -> Band 4 (drops at x=330 outside g-cap title [30,118]; x=878 outside g-bak title [678,814])
    { from: 'r-prefix', to: 'c-meter', fromSide: 'bottom', toSide: 'top', via: [[254, 916], [330, 916]], kind: '' },
    { from: 'g-delete', to: 'b-vac', label: 'GC 与安全清理边界', fromSide: 'bottom', toSide: 'top', via: [[1190, 922], [878, 922]], labelAt: [1034, 922], kind: 'accent' },

    // Capacity vertical chain
    { from: 'c-meter', to: 'c-level', fromSide: 'bottom', toSide: 'top' },
    { from: 'c-level', to: 'c-act', fromSide: 'bottom', toSide: 'top' },

    // Snapshot top row + drop to restore gate
    { from: 'b-vac', to: 'b-cas', fromSide: 'right', toSide: 'left' },
    { from: 'b-cas', to: 'b-pub', fromSide: 'right', toSide: 'left' },
    { from: 'b-pub', to: 'b-rest', fromSide: 'bottom', toSide: 'top', via: [[1674, 1136], [1274, 1136]] },
  ],
  scenarios: [
    {
      id: 'gc-race-flow',
      title: '剧本 A：并发新 link 插入 GC 窗口 → 外键 NO ACTION 拦截 + 文件 rename 还原；崩溃也不丢一个已引用字节',
      steps: [
        { node: 'w-links', text: '一切安全的起点是写入纪律：所有业务要引用的 CAS sha 都在写业务行的同一事务写进 artifact_links。这样 GC 只需要查这一张表，不用去猜哪个 JSON 字段里藏着 sha。' },
        { node: 'w-commit', text: '事务 COMMIT 后才执行 Outbox 副作用。假如 worker 正在把一段构建日志 putStream 进 CAS：文件已经 rename 到正式目录了，但写 jobs 行和 job link 的事务还没提交——这段在途窗口靠 graceMs（默认 15 分钟）保护。' },
        { node: 'g-orphan', text: 'GC 启动先自愈上次可能残留的 .gc-trash，并检查快照备份锁（备份拷 CAS 时本轮直接推迟）。然后做孤儿 link 对账：只清理 9 类已注册且宿主表已存在的无主 link；未注册的 owner_kind 一律保留不动。' },
        { node: 'g-cand', text: '候选查询是一条纯索引 SQL：只挑出“零 link、keep_until 已过期或为空、创建时间超过 15 分钟 grace”的对象（默认最多 500 个），绝不拿 LIKE 扫业务 JSON。' },
        { node: 'g-rename', text: '阶段 A 只做同卷原子 rename：把候选文件挪到 artifacts/.gc-trash/<sha>。注意文件还没有被 unlink，而且在 DB 事务外面执行——随时能 rename 搬回去。' },
        { node: 'g-delete', text: '关键时刻！就在文件搬进 .gc-trash 后，另一个并发请求给这个 sha 插入了一条新的 artifact_links 引用。阶段 B 事务执行 DELETE FROM artifacts 时，SQLite 外键 NO ACTION 立刻报错拒绝删除（DB 层兜底，不靠应用层手速）！' },
        { node: 'g-delete', text: '捕获异常后 ROLLBACK（文件和 DB 记录都没动），并马上把 .gc-trash 里的文件 rename 回原路径，记为 restored。新引用完好、文件 sha256 不变——这就是为什么不能“在事务里先删记录再 unlink 文件”。' },
        { node: 'g-delete', text: '如果进程更倒霉：在 rename 进 .gc-trash 之后、COMMIT 之前被 SIGKILL？重启时 recoverGcTrash 查 artifacts 表发现这行还在 → 自动 rename 回原路径恢复。反之如果在 COMMIT 后、unlink 前被杀（DB 行已不在、trash 里有文件）→ 直接 unlink trash 收尾。四种崩溃时刻全部自洽！' },
        { node: 'd-s-cas', text: '最终沉淀在 CAS 正式目录里的永远是一致的对象与元数据，文件权限全程 0600，没有任何“DB 说有但磁盘没有”或“DB 已删但裸残留”的状态。' },
      ],
    },
    {
      id: 'retention-archive-flow',
      title: '剧本 B：池 bundle 7d/3 份滚存与热事件连续前缀冷归档（保护未交接上下文边界、不留 seq 空洞）',
      steps: [
        { node: 'd-owner', text: '先明确大禁区：绝不用 DELETE FROM tasks 来“清理旧任务”——实测这会 CASCADE 把 work_units、workspace_sets 和 gates 全部连带删掉。内容清除走保留审计壳的软清理。' },
        { node: 'r-policy', text: '生命周期 sweeper 按冻结的 TTL 表工作：outbox 终态 7 天、failed 14 天，inbox 去重 30 天（下限 7 天防重放），已释放租约历史只清 released_at 非空的行。池滚动备份默认每槽位留最近 3 份且不超过 7 天。' },
        { node: 'r-clean', text: '清理终态 outbox 时，在同一事务里先解掉它名下的 outbox artifact_links 再删 outbox 行；解链接和删文件分离，CAS blob 后续由安全 GC 回收。池备份只解 links 并把 pool_backups.cleaned_at 标时间，manifest sha 记录留下做审计，UI 诚实显示 blobAvailable=false。' },
        { node: 'r-clean', text: '两条安全例外：pinned 的手动置顶备份永不自动清；处于 quarantined 的槽位最新一份恢复备份在槽位成功 reconcile 回 available 之前也不清——确保隔离现场永远救得回来。' },
        { node: 'r-prefix', text: '轮到热事件账本了。为什么不能只删中间的 [10,20) 腾空间？如果删了 10..19 留下 1..9，游标 afterSeq=5 的远程订阅者会以为自己没掉队，结果永远漏掉 10..19！所以只允许删“最小 seq 的连续前缀”。' },
        { node: 'r-prefix', text: 'cutoff 还要保护各线程未交接上下文：某 thread 的 context_boundary_seq 还没到的事件绝不能裁（ContextFabric 还没把它消化进上下文边界）。只有已终态、闲置超 14 天且无活跃会话的陈旧线程才在记录归档后豁免，防止一个废弃线程把全库 cutoff 永远卡在很早的 seq。' },
        { node: 'r-archive', text: '确定区间 [fromSeq, toSeq) 后先落盘冷归档：流式 gzip 写 .jsonl.gz 并算 sha256，fsync 后原子 rename，再落含 sha 的 manifest.json。归档文件没写成功，热库一行都不会删！' },
        { node: 'r-archive', text: '归档就绪后进单个短事务：先核对 meta 里 oldest_available_seq 还等于 fromSeq（防崩溃重试重复推进），再 DELETE 这段 events——触发器 events_fts_ad 自动把对应 FTS 行也删掉，不残留可搜出的“幽灵内容”——然后解 event links、把游标推进到 toSeq 并 COMMIT。' },
        { node: 'd-s-arch', text: '结果是：热库里永远是连续无空洞的后缀 [新游标, 当前最大 seq]；之后老订阅者游标过旧时明确收到 history_archived / snapshot_required，而不是悄悄漏数据；完整历史随时可在冷归档 gzip 里查证。' },
      ],
    },
    {
      id: 'snapshot-restore-flow',
      title: '剧本 C：无停机一致性快照（只停 GC 不停写）→ 恢复时净化四类租约/锁状态，杜绝“幽灵占用”',
      steps: [
        { node: 'w-commit', text: '业务正在 7×24 跑，你希望在不停业务写入的情况下做一份能完整恢复的备份（含 DB 和 CAS）。难点：DB 最新事务在 WAL 里，CAS 又是另一堆文件，分开拷会撕裂。' },
        { node: 'b-vac', text: '第一步：申领 cas-backup-gc 互斥租约让 GC 暂停删文件（注意：业务事件写入完全不受影响！），然后执行 VACUUM INTO ? 参数绑定语句导出一致性 SQLite 快照——绝不用 cp 直接拷正在写的 workstation.db。' },
        { node: 'b-cas', text: '打开导出的 DB 副本跑 integrity_check 与 foreign_key_check，读出这一刻 artifacts 表的完整 sha 清单写进 manifest。因为 GC 被暂停了，这份清单里的 CAS 源文件绝对不可能被删掉；这期间新写入的 CAS 对象不在清单里，不拷它们完全不影响自洽。' },
        { node: 'b-cas', text: '按 manifest 用 macOS APFS clonefile（cp -c）把清单内 CAS 文件拷进 staging（秒级、几乎零额外磁盘占用），逐文件核对 sha256 与权限 0600。任何不一致直接报错不发布。' },
        { node: 'b-pub', text: '写 snapshot.json 后释放 GC 租约，把 .staging 目录原子 rename 成正式的 snap-<id> 并原子更新 latest.json。自动只保留最近 3 代，只删有合法清单自证的 snap-* 旧目录，绝不动你在备份盘放的别的文件夹。' },
        { node: 'b-rest', text: '几天后需要恢复。千万别直接把几天前的 DB 拷回 ~/.workstation 启动！因为备份那一刻可能有 binding 写着 active_writer_key（持锁进程早死了）、outbox 停在 leased、池槽位写着 active——直接上线就会变成“幽灵占用”，新实例谁也不给干、活也派不出去。' },
        { node: 'b-rest', text: '正确做法先恢复到全新空目录（非空直接拒绝）：校验 DB sha、完整性、CAS sha 与 min_reader_version，然后在副本 DB 一个事务里做四项净化：active_writer_key 全清 NULL；outbox leased 全重置回 pending 重新安全领取；pool_slots 的非空闲态全转 quarantined（让 reconcile 重新还原过门禁才回池）；未释放 resource_leases 全标 released。' },
        { node: 'b-rest', text: '最后停机切换：停掉 workstationd → 把原目录改名成 .pre-restore-<时间戳> 留作回滚后路（绝不直接删）→ 移入净化后的目录并核对 0700/0600 权限 → 启动后跑 doctor、session 对账与池 reconcile。万一异常，停进程把 .pre-restore 目录改回原名即可秒级回滚！' },
      ],
    },
  ],
});
