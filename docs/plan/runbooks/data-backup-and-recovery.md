# 数据备份、恢复、生命周期清理与损坏抢救操作 Runbook

> **适用对象**：本机/远程 Runner 上的工作台数据（主库 `workstation.db`、CAS `artifacts/`、池备份元数据、归档事件、配置）。
> **配套设计**：[`../../architecture/data-management-and-lifecycle.md`](../../architecture/data-management-and-lifecycle.md)（表级 SSOT/外键矩阵、Retention 默认参数、可逆 GC、连续前缀冷归档、快照与恢复净化契约）；冻结契约 [`../contracts/interface-freeze.md`](../contracts/interface-freeze.md) §2 与 §11。
> **状态说明**：本 runbook 同时给出 **(A) 今天无需等待实现即可执行的安全命令模板**（基于 Node 24 内置 `node:sqlite`，全部先写入独立临时/目标目录）与 **(B) `M1-DLC-01` 实现后的标准接口调用方式**。所有涉及生产路径的操作都先要求人工确认、先备份、绝不原地覆盖运行中的 `~/.workstation`。

---

## 0. 安全总红线（违反任何一条立即停止）

1. **绝不直接 `cp` / `rsync` 正在运行的 `workstation.db` 而不同步处理 `-wal`**：最新已提交事务在 WAL 里，裸拷主库可能丢失最近事务甚至页不一致。统一用 SQLite **`VACUUM INTO ?`**（或在线 Backup API）导出一致性单文件快照。
2. **绝不把恢复文件直接覆盖到正在运行的 `~/.workstation`**：恢复必须先落到**全新的空目录**校验 + 净化（清写者租约/重置 outbox lease/隔离池槽位），然后停掉所有 workstationd / workstation-runner 再人工切换目录，并保留原目录改名备份。
3. **绝不执行 `DELETE FROM tasks` 做日常清理**：`001_core.sql` 实测 `work_units`、`workspace_sets`（进而 `workspace_set_repos`）、`gates` 对 `tasks` 是 `ON DELETE CASCADE`，会直接抹掉审计历史；默认内容清除走“软清理保留审计壳”（见 §6）。
4. **绝不手工 unlink 任何锁文件/锁库文件**：包括 `<ftc>/.ftc/locks/*.lock`（flock inode）、`~/.workstation/host-locks/*.sqlite`（SQLite 宿主锁库）。CAS 文件清理绝不绕过 `artifact_links` / `.gc-trash` 流程手删 `artifacts/<aa>/<bb>` 下文件。
5. **所有删除目录操作先做 realpath 前缀白名单校验**：只允许清理以 `snap-` 开头且含合法 `snapshot.json` 的自建快照目录、`.staging-<id>` 临时快照目录、或确认 `.gc-trash` 内的孤儿文件；禁止模糊 `rm -rf`、禁止对根目录/用户目录做任何递归强删。
6. **权限红线**：所有数据目录 `0700`，所有 DB / WAL / CAS / bundle / manifest / 归档文件 `0600`（含敏感源码 git 历史的 bundle 按机密处理）。

---

## 1. 日常数据健康速查（今天即可只读执行）

以下命令默认把 `WORKSTATION_HOME` 指向 `~/.workstation`（也可改为任意测试 `stateDir`），**以只读方式打开 DB，不写源库、不跑写 SQL**：

```bash
WORKSTATION_HOME="$HOME/.workstation" node --input-type=module << 'EOF'
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const home = process.env.WORKSTATION_HOME;
const dbPath = path.join(home, 'workstation.db');
if (!fs.existsSync(dbPath)) {
  console.log('workstation.db 尚不存在（工作台未初始化）：', dbPath);
  process.exit(0);
}
// 只读打开（readOnly 选项在 node:sqlite 支持，避免任何写动作）
const db = new DatabaseSync(dbPath, { readOnly: true });
console.log('integrity_check:', db.prepare('PRAGMA integrity_check').all());
const fk = db.prepare('PRAGMA foreign_key_check').all();
console.log('foreign_key_check count:', fk.length, fk.slice(0, 5));
const tables = db.prepare("SELECT count(*) c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get().c;
console.log('logical tables:', tables);
const migrations = db.prepare('SELECT version, name, applied_at, min_reader_version FROM schema_migrations ORDER BY version').all();
console.log('migrations:', migrations);
for (const q of [
  ['events count / max seq', "SELECT count(*) c, COALESCE(MAX(seq),0) maxSeq FROM events"],
  ['FTS rows', "SELECT count(*) c FROM events_fts"],
  ['outbox by status', "SELECT status, count(*) c FROM outbox GROUP BY status"],
  ['active writer bindings', "SELECT count(*) c FROM session_bindings WHERE active_writer_key IS NOT NULL"],
  ['unreleased resource leases', "SELECT count(*) c FROM resource_leases WHERE released_at IS NULL"],
  ['artifacts count / bytes', "SELECT count(*) c, COALESCE(SUM(bytes),0) bytes FROM artifacts"],
  ['pool slots by state', "SELECT state, count(*) c FROM pool_slots GROUP BY state"],
  ['pool_backups active blobs', "SELECT tier, count(*) c FROM pool_backups WHERE cleaned_at IS NULL GROUP BY tier"],
]) {
  try { console.log(q[0], db.prepare(q[1]).all()); } catch (e) { console.log(q[0], 'skipped (table not migrated yet?):', e.message); }
}
// FTS 与 events 数量差检查（若差值巨大说明有非规范写入未走事务接口）
const evCount = db.prepare('SELECT count(*) c FROM events').get().c;
const ftsCount = db.prepare('SELECT count(*) c FROM events_fts').get().c;
console.log(`events=${evCount} vs events_fts=${ftsCount}（允许差值仅来自尚未回填索引的历史数据或白名单跳过项；应核对实现约定）`);
db.close();
EOF
```

> 注：若脚本提示只读打开失败且提示 `-wal` 需要写，可用 `immutable=1` URI 打开一个**副本**（§2 快照后检查），不要在活动库上强行只读直读。

---

## 2. 今天即可执行的无停机一致性 DB 快照（`VACUUM INTO`）

此脚本对源库只做 `VACUUM INTO`（内部一致性读导出）与只读校验，**产物写到独立备份目录**，不修改源库任何业务数据：

```bash
WORKSTATION_HOME="$HOME/.workstation" BACKUP_PARENT="$HOME/workstation-backups" node --input-type=module << 'EOF'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

const home = process.env.WORKSTATION_HOME || path.join(process.env.HOME, '.workstation');
const parent = process.env.BACKUP_PARENT;
fs.mkdirSync(parent, { recursive: true, mode: 0o700 });
fs.chmodSync(parent, 0o700);

const stamp = new Date().toISOString().replace(/[:.]/g, '-');
const snapDir = path.join(parent, `manual-db-${stamp}`);
fs.mkdirSync(snapDir, { mode: 0o700 });
const destDb = path.join(snapDir, 'workstation.db');

const src = new DatabaseSync(path.join(home, 'workstation.db')); // 正常打开只读会话，不开写事务
src.exec('PRAGMA busy_timeout = 5000;');
// VACUUM INTO 不能位于事务内部；保持 autocommit 调用
src.prepare('VACUUM INTO ?').run(destDb);
src.close();
fs.chmodSync(destDb, 0o600);

const sha256 = (f) => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const check = new DatabaseSync(destDb, { readOnly: true });
const ic = check.prepare('PRAGMA integrity_check').all();
const fk = check.prepare('PRAGMA foreign_key_check').all();
const artCount = check.prepare('SELECT count(*) c FROM artifacts').get().c;
check.close();
if (ic.length !== 1 || ic[0].integrity_check !== 'ok' || fk.length !== 0) {
  console.error('快照自检失败，保留现场供排查：', snapDir, ic, fk.slice(0, 5));
  process.exit(1);
}
const manifest = {
  createdAt: Date.now(),
  dbFile: 'workstation.db',
  dbBytes: fs.statSync(destDb).size,
  dbSha256: sha256(destDb),
  integrityCheck: 'ok',
  foreignKeyViolations: 0,
  artifactRowsInDb: artCount,
  note: '仅 DB 快照（不含 CAS 文件本身）。含 CAS 的完整快照请用 §3 脚本或 M1-DLC-01 createConsistentSnapshot。',
};
fs.writeFileSync(path.join(snapDir, 'snapshot.json'), JSON.stringify(manifest, null, 2), { mode: 0o600 });
console.log('DB 快照完成且自检通过：', snapDir, manifest);
EOF
```

### 3. 今天即可执行的“DB + CAS”完整一致快照（推荐人工备份方式）

关键点：**先导出 DB（`VACUUM INTO`）拿到快照时点 `artifacts` 清单 → 再按清单复制 CAS 文件并逐文件核对 sha256**。为保证复制期间 GC 不删这些文件，最稳妥的做法是**先临时退出 `workstationd`**（个人单机几秒的停机换绝对一致性），或者确保快照脚本执行时不触发 GC（推荐下述“短暂停 daemon”模式，最朴素也最可靠）：

1. 优雅停止 workstationd（只用记录过的精确 PID，禁 `pkill`）：
   ```bash
   # 若之前用 workstationd pid 文件启动：
   # PID=$(cat ~/.workstation/workstationd.pid) && ps -p "$PID" -o pid,lstart,command
   # 确认 PID 对应 command 确为 workstationd 后：kill -TERM "$PID" 并等待退出
   ```
2. 在**已停写**状态下执行完整快照脚本（`VACUUM INTO` + 按 manifest 复制 CAS + 全量 sha256 校验 + 原子发布）：
   ```bash
   WORKSTATION_HOME="$HOME/.workstation" SNAP_OUT="$HOME/workstation-backups" node --input-type=module << 'EOF'
   import fs from 'node:fs';
   import path from 'node:path';
   import crypto from 'node:crypto';
   import { execFileSync } from 'node:child_process';
   import { DatabaseSync } from 'node:sqlite';

   const home = process.env.WORKSTATION_HOME;
   const outRoot = process.env.SNAP_OUT;
   fs.mkdirSync(outRoot, { recursive: true, mode: 0o700 });
   const id = new Date().toISOString().replace(/[:.]/g, '-');
   const staging = path.join(outRoot, `.staging-manual-${id}`);
   const finalDir = path.join(outRoot, `snap-manual-${id}`);
   fs.mkdirSync(staging, { recursive: true, mode: 0o700 });
   const sha256File = (f) => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');

   try {
     const src = new DatabaseSync(path.join(home, 'workstation.db'));
     src.exec('PRAGMA busy_timeout = 10000;');
     src.prepare('VACUUM INTO ?').run(path.join(staging, 'workstation.db'));
     src.close();
     fs.chmodSync(path.join(staging, 'workstation.db'), 0o600);

     const snapDb = new DatabaseSync(path.join(staging, 'workstation.db'), { readOnly: true });
     const ic = snapDb.prepare('PRAGMA integrity_check').all();
     const fk = snapDb.prepare('PRAGMA foreign_key_check').all();
     if (ic[0]?.integrity_check !== 'ok' || fk.length) throw new Error('快照 DB 自检失败');
     const arts = snapDb.prepare('SELECT sha256, rel_path, bytes FROM artifacts ORDER BY sha256').all();
     snapDb.close();

     let copied = 0;
     for (const a of arts) {
       const srcFile = path.join(home, 'artifacts', a.rel_path);
       if (!fs.existsSync(srcFile)) throw new Error(`CAS 缺文件：${a.sha256} (${srcFile})`);
       const dstFile = path.join(staging, 'artifacts', a.rel_path);
       fs.mkdirSync(path.dirname(dstFile), { recursive: true, mode: 0o700 });
       // macOS APFS 优先 clonefile（cp -c），失败回退普通复制；argv 数组无 shell
       try { execFileSync('cp', ['-c', srcFile, dstFile]); }
       catch { fs.copyFileSync(srcFile, dstFile); }
       fs.chmodSync(dstFile, 0o600);
       if (sha256File(dstFile) !== a.sha256) throw new Error(`CAS sha256 校验失败：${a.sha256}`);
       copied++;
     }

     const manifestObj = {
       schemaVersion: 1, snapshotId: `snap-manual-${id}`, createdAt: Date.now(),
       dbSha256: sha256File(path.join(staging, 'workstation.db')),
       artifactCount: arts.length, copiedFiles: copied, verifyMode: 'all',
     };
     fs.writeFileSync(path.join(staging, 'snapshot.json'), JSON.stringify(manifestObj, null, 2), { mode: 0o600 });
     fs.renameSync(staging, finalDir); // 原子发布
     console.log('完整一致性快照完成：', finalDir, `DB + ${copied} 个 CAS 文件全部 sha256 校验通过`);
   } catch (e) {
     console.error('快照失败（staging 保留供检查，未发布正式目录）：', e.message);
     process.exit(1);
   }
   EOF
   ```
3. 重启 workstationd。建议保留最近 3 代人工完整快照；更老快照目录先确认 `realpath` 在备份根内且含 `snapshot.json` 后人工移除。

> `M1-DLC-01` 落地后：在线无停机路径由 `createConsistentSnapshot({ ..., leaseCoordinator })` 自动完成（通过 `cas-backup-gc` 租约暂停 GC 而非停业务写入，CAS 走 clonefile），无需手动停 daemon。

---

## 4. 标准恢复流程（人工确认停机切换）

### 4.1 恢复前检查清单
- [ ] 明确要恢复到**新的隔离目录**（例如 `/tmp/workstation-restore-check-$$` 或新机器上的空 `stateDir`），不直接在原 `~/.workstation` 上覆盖。
- [ ] 核对快照来源可信且 `snapshot.json` 存在、记录完整（含 `dbSha256`、`artifactCount`、时间戳、来源机器）。
- [ ] 检查磁盘可用空间 ≥ 快照目录总大小 × 1.2（`fs.statfsSync` 或 `df -h` 只读查看）。

### 4.2 恢复到隔离目录并做完整性与 CAS 校验

```bash
SNAP_DIR="/path/to/snap-xxx" TARGET_DIR="/tmp/workstation-restore-check-$(date +%s)" node --input-type=module << 'EOF'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

const snap = process.env.SNAP_DIR;
const target = process.env.TARGET_DIR;
if (fs.existsSync(target) && fs.readdirSync(target).length > 0) {
  throw new Error(`目标目录非空，拒绝覆盖：${target}`);
}
fs.mkdirSync(target, { recursive: true, mode: 0o700 });
const sha256File = (f) => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');

fs.copyFileSync(path.join(snap, 'workstation.db'), path.join(target, 'workstation.db'));
fs.chmodSync(path.join(target, 'workstation.db'), 0o600);
const manifest = JSON.parse(fs.readFileSync(path.join(snap, 'snapshot.json'), 'utf8'));
if (manifest.dbSha256 && sha256File(path.join(target, 'workstation.db')) !== manifest.dbSha256) {
  throw new Error('恢复 DB 的 sha256 与快照清单不符！');
}

let missing = 0, checked = 0;
if (fs.existsSync(path.join(snap, 'artifacts'))) {
  const db = new DatabaseSync(path.join(target, 'workstation.db'), { readOnly: true });
  const arts = db.prepare('SELECT sha256, rel_path FROM artifacts').all();
  db.close();
  for (const a of arts) {
    const dst = path.join(target, 'artifacts', a.rel_path);
    if (!fs.existsSync(dst)) {
      const srcFile = path.join(snap, 'artifacts', a.rel_path);
      if (fs.existsSync(srcFile)) {
        fs.mkdirSync(path.dirname(dst), { recursive: true, mode: 0o700 });
        fs.copyFileSync(srcFile, dst);
        fs.chmodSync(dst, 0o600);
      } else { missing++; continue; }
    }
    checked++;
  }
}
const check = new DatabaseSync(path.join(target, 'workstation.db'), { readOnly: true });
console.log('integrity_check:', check.prepare('PRAGMA integrity_check').all());
console.log('foreign_key_check:', check.prepare('PRAGMA foreign_key_check').all());
console.log('schema_migrations:', check.prepare('SELECT version, name, min_reader_version FROM schema_migrations ORDER BY version').all());
check.close();
console.log({ target, checkedArtifactFiles: checked, missingArtifactFiles: missing });
EOF
```

### 4.3 恢复副本的“租约/锁状态净化”（必须先做再上线）

校验通过后，对**隔离副本 DB**执行以下净化 SQL（与 `M1-DLC-01` `verifyAndStageRestore` 同事务规则一致；在 `BEGIN IMMEDIATE ... COMMIT` 内执行）：

```bash
node --input-type=module -e '
import { DatabaseSync } from "node:sqlite";
const dbPath = process.argv[1];
const db = new DatabaseSync(dbPath);
db.exec("PRAGMA foreign_keys = ON;");
const now = Date.now();
db.exec("BEGIN IMMEDIATE;");
try {
  db.prepare("UPDATE session_bindings SET active_writer_key = NULL WHERE active_writer_key IS NOT NULL").run();
  db.prepare("UPDATE session_bindings SET status = ? WHERE status NOT IN (?, ?, ?, ?)").run("restored_needs_reconcile", "closed", "ended", "done", "terminated");
  db.prepare("UPDATE outbox SET status = \x27pending\x27, lease_owner = NULL, lease_expires_at = NULL WHERE status = \x27leased\x27").run();
  db.prepare("UPDATE pool_slots SET state = \x27quarantined\x27, enabled = 0, updated_at = ? WHERE state IN (\x27reserved\x27, \x27active\x27, \x27releasing\x27)").run(now);
  db.prepare("UPDATE resource_leases SET state = \x27released\x27, released_at = ? WHERE released_at IS NULL").run(now);
  db.exec("COMMIT;");
  console.log("sanitization done");
} catch (e) { db.exec("ROLLBACK;"); throw e; }
console.log("post-check:", {
  activeWriters: db.prepare("SELECT count(*) c FROM session_bindings WHERE active_writer_key IS NOT NULL").get().c,
  leasedOutbox: db.prepare("SELECT count(*) c FROM outbox WHERE status = \x27leased\x27").get().c,
  liveLeases: db.prepare("SELECT count(*) c FROM resource_leases WHERE released_at IS NULL").get().c,
});
console.log("integrity:", db.prepare("PRAGMA integrity_check").get().integrity_check, "fk:", db.prepare("PRAGMA foreign_key_check").all().length);
db.close();
' "/tmp/workstation-restore-check-XXXXXX/workstation.db"
```

### 4.4 停机切换上线与回滚预案
1. 停止所有连接该数据目录的 `workstationd` 与 `workstation-runner`（核对 PID + start time 后 `kill -TERM`，确认进程退出，不靠杀名匹配）。
2. 确认目标 DB 的 `schema_migrations` 版本与 `min_reader_version` 被当前工作台代码接受（备份版本 ≤ 当前迁移器版本；旧库由代码正常执行迁移升级，且**迁移前会自动再做一次迁移前快照**）。
3. 原目录改名保留（**不要删**，留作回滚后路）：
   ```bash
   # 在确认路径无误后人工执行（示例，把 ~/Library/... 换成你的实际 stateDir）：
   # mv ~/.workstation ~/.workstation.pre-restore-$(date +%Y%m%d-%H%M%S)
   # mv /tmp/workstation-restore-check-XXXXXX ~/.workstation
   chmod 700 ~/.workstation
   ```
   检查 DB 与文件权限为 `0600`（跨机拷贝有时丢 mode，执行 `chmod 600 ~/.workstation/workstation.db*` 与 CAS 文件权限校正）。
4. 启动 workstationd，观察日志依次完成：
   - 正常迁移检查通过；
   - SessionService 把 `restored_needs_reconcile` 的 binding 与真实磁盘上的 omp session 文件/进程做只读对账；
   - Outbox 恢复调度（已重置 `pending` 的任务按 `dedupe_key` 与幂等回执安全推进）；
   - 目录池 `reconcileOnStartup` 对 `quarantined` 的槽位重新做“备份 → 精准还原 → 健康门禁”，全过才回 `available`。
5. 人工验证（抽查 3 项）：任务列表/详情事件回放正常；`pool list` 状态合理且无脏槽位被分配；跑一次只读 `status` 与一个小测试任务。
6. 若上线异常：停止进程，删除刚复制上线的新目录（仅限刚由你移入的目录），把第 3 步的 `~/.workstation.pre-restore-<ts>` 改回 `~/.workstation`，重新启动即回到恢复前原状。

---

## 5. 定期恢复演练清单（建议每两周或每次改存储层代码后做一次）

- [ ] 用 §3 方法在测试 `stateDir`（含若干 git fixture、bundle CAS 对象、`artifact_links`、未释放租约、leased outbox）生成快照。
- [ ] 恢复到全新空目录并通过 `integrity_check`、`foreign_key_check`。
- [ ] 全量 SHA-256 核对：快照中每个 CAS 文件实际 sha256 == 文件名 sha256。
- [ ] 执行 §4.3 净化后断言：`active_writer_key` 非空行 = 0、`outbox` `leased` 行 = 0、`resource_leases` `released_at IS NULL` 行 = 0、原非空闲 `pool_slots` 全部 `quarantined`。
- [ ] 在临时副本上启动测试版 `workstationd`（指向临时 UDS socket），跑一遍 `M0-STO-02`/`M1-LPB-01` 恢复对账测试无报错。

---

## 6. 用户主动清除某任务内容（`purge` 默认软清理）

> 只有用户明确要求清除某任务内容（如误贴了 token、隐私截图）时执行；日常 retention 绝不碰 `tasks` 行。

1. 前置确认：任务已终态，无未释放 `resource_leases`（`released_at IS NULL`），无 `active_writer_key IS NOT NULL` 的 `session_bindings`。
2. 建议在执行前先跑一次 §2 或 §3 的快照（若用户担心隐私泄露不希望保留在备份中，则明确告知哪些历史快照还包含旧数据，由用户决定是否一并销毁这些**完整快照目录**——销毁备份目录比手改单个 bundle 可靠得多）。
3. 使用 `M1-DLC-01`/存储层提供的显式 `purgeTaskContent` 接口（或运维在确认副本上演练后执行），单事务内：收集任务 `event_id` 与关联子记录 id → 删除 `events`（触发器自动清 FTS）→ 解该任务名下的 `task`/`work_unit`/`event`/`session_binding` `artifact_links` → 清 `context_blocks` 文本与 `prompt_deliveries` payload → 把 `tasks` 行 `title` 与 `objective` 改为占位文本并在 `spec_json` 写入 `purgedAt`（**`status` 保持原合法终态值不变**）。
4. 执行 `collectGarbage` 回收失去 links 的 CAS blob（仍过 `graceMs` 与 trash 校验）；在运维审计日志记录执行时间、任务 ID、操作者。

---

## 7. 损坏抢救（当 `integrity_check` 非 `ok` 时）

1. **立即停止写入该库的所有进程**，保留原目录不要做任何修复性覆盖（禁止直接在原库上跑 `VACUUM` 或“清空重建”）。
2. 先复制整个目录（含 `workstation.db`、`-wal`、`-shm`）到隔离救援目录（停进程后静态复制，不遗漏 WAL）。
3. 在副本上按顺序尝试（全程只对副本操作）：
   - 正常只读打开跑 `PRAGMA integrity_check` 与 `PRAGMA quick_check`，记录损坏页/表名；
   - 尝试 `VACUUM INTO` 导出到新文件（能导出说明逻辑页可读、空间树可修复）；
   - 若导出失败，用 SQLite 官方 `.recover`（若本机有 `sqlite3` CLI：`sqlite3 -readonly 副本.db .recover | sqlite3 新恢复.db`——注意 `.recover` 后必须人工重建 `schema_migrations` 元数据核对与索引/触发器：对比 `001_core.sql` 确保 `events_fts_ad` 触发器和全部部分唯一索引存在）；
   - 校验 `foreign_key_check`、事件连续性、`artifact_links` 指向 `artifacts` 是否存在；`events_fts` 若有独立残留/不一致（仅限 FTS 表异常且 `events` 主表完好时）可在副本上 `DELETE FROM events_fts; INSERT INTO events_fts(rowid, event_id, thread_id, body) SELECT seq, event_id, COALESCE(thread_id,''), json_extract(payload_json, '$.summary') FROM events;` 或交由存储层重建函数从 `events` 重算白名单 body（**只重建 FTS 不动主表**）。
4. 抢救成功的 DB 再按 §4.3 做租约净化，然后走 §4.4 切换上线；若 CAS 有文件损坏，对照 CAS `sha256` 命名与 `readSlice` 逐文件 sha 校验找出坏 sha，从最近一份完整快照补回对应文件，或在 `artifacts`/`artifact_links` 中标记不可达并如实告知哪些证据受影响（不伪造校验通过）。
