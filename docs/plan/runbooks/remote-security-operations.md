# 远程控制安全运维与应急 Runbook

> **适用对象**：Workstation 运维者/主人（在个人 Mac、tailnet、跨机 Runner、公网 VPS 上开启远程审批或远程 Runner 时使用）。
> **配套规范**：[`../../architecture/remote-security-architecture.md`](../../architecture/remote-security-architecture.md)（C1–C12 控制体系与数值来源）；[`../../research/remote-security-and-control-research.md`](../../research/remote-security-and-control-research.md)（攻击案例与标准依据）；`interface-freeze.md` §13（冻结契约）。
> **重要边界**：本文所有 curl / 压力 / 篡改测试命令**只允许对你在本机 `/tmp` 临时目录或自建隔离测试环境启动的实例执行**。永远不要拿这些测试去打别人或正在承载真实生产任务的实例；生产应急操作前先在 DB 只读副本上验证查询。

---

## 1. 十条安全红线（背下来，任何配置例外都先对照）

1. **TCP 永不裸奔**：只要监听的是 TCP 端口（哪怕 `127.0.0.1`），就**必须**有 token/session 认证；`authMode = "none"` 只允许出现在 0700/0600 Unix domain socket 场景，代码 `assertSecureRemoteExposure` 会硬拒 TCP `none`。
2. **`funnel` 永不开启**：Tailscale Funnel 会把端口暴露给全互联网。Workstation 代码硬拒 `tailscaleMode: 'funnel'`，你手动在 shell 里开 `tailscale funnel` 指向工作台端口同样禁止。
3. **`tailscale serve` 不等于已登录**：Serve 只是帮你做了 tailnet 内 HTTPS 反代，**所有访问者仍必须过 Workstation 自己的邀请码/Passkey/会话认证**。tagged 设备来的请求 Tailscale 甚至不附身份头。
4. **`127.0.0.1` 不是可信身份**：恶意网页 DNS rebinding 发起的请求源 IP 也是 `127.0.0.1`。本机 TCP 一律做 Host 精确含端口白名单 + Origin/CSRF + 失败限流（loopback 不豁免封禁）。
5. **永不看 `User-Agent` 放行请求**：`User-Agent` 是调用方随手可写的字符串（Ray CVE-2025-62593 就死在这上面）。
6. **私钥与长期 token 不进 URL、不进 DB、不进聊天**：邀请码放 `#t=` fragment 且 ≤10 分钟有效、一次用完即废；WSS 用 ≤30 秒一次性 ticket；设备私钥只存本机 `0700` 目录下的 `0600` 文件或 Keychain。
7. **远程 session 默认只读**：新配对的 session 默认只有 `gate:read, task:read, evidence:read`；`gate:resolve` 要显式给；高危操作（`riskClass=high` gate、`grantScopes`、隔离/恢复 Runner、远程绑新 Passkey）必须 **5 分钟内做过 Passkey UV（Touch ID/Face ID/硬件 key 验证）**。
8. **跨机 Runner 双向不信任**：Runner 只接受 `audience = 'runner:<自身ID>'` 的凭证；用户 Web token 拿到 Runner 上无效；Runner 本地 `allowedProjectRoots`、PolicyEngine、git `core.hooksPath=/dev/null` 和 env 白名单不被远端关闭。
9. **凭证代理不转发用户 SSH/上游 Key**：Runner 子进程默认无 `SSH_AUTH_SOCK`；模型真 API Key 只留在 Runner 本地 auth-gateway 进程内，且上游地址锁死本地配置，客户端传 `baseUrl` 无效。
10. **高危操作审计写不进去就不执行**：`riskClass = high` 的变更要求审计哈希链成功落库（fail-closed）；发现审计链断裂立即停止远程服务并保护现场。

---

## 2. 首次开启远程功能：可勾选安全检查清单

### 2.1 通用前置（所有形态必做）

- [ ] **确认 Workstation 版本与迁移已应用**：备份/确认主库迁移账本已跑到版本 `5`（`005_remote.sql` 的 11 张表已建），运行迁移自检或确认启动日志无 migration checksum 报错。
- [ ] **确认状态目录权限正确**：
  ```bash
  # 将 $WORKSTATION_STATE_DIR 替换为你的实际状态目录（默认 ~/.workstation，测试用临时目录）
  WORKSTATION_STATE_DIR="${WORKSTATION_STATE_DIR:-$HOME/.workstation}"
  stat -f '%Sp %N' "$WORKSTATION_STATE_DIR"        # 期望 drwx------ (0700)
  ls -la "$WORKSTATION_STATE_DIR/keys" 2>/dev/null # 若已生成设备密钥，目录应为 0700，私钥文件应为 -rw------- (0600)
  ```
  若权限偏宽：`chmod 700 "$WORKSTATION_STATE_DIR" && chmod 700 "$WORKSTATION_STATE_DIR/keys" 2>/dev/null; chmod 600 "$WORKSTATION_STATE_DIR/keys/"*.pem 2>/dev/null`（Workench 启动时也会自动收紧并告警）。
- [ ] **确认默认监听面**：执行 `workstation doctor`（或启动后 `lsof -nP -iTCP -sTCP:LISTEN | grep -E 'workstation|node'`）核对**只**监听了你预期的地址。远程 Web 默认不启动；未显式开启时连 `127.0.0.1` 随机端口都不应该开 `web-remote`。
- [ ] **确认 UDS socket 权限**：本机 UDS socket 位于 `$WORKSTATION_STATE_DIR/` 下（0700 目录），文件权限为 `0600`（`srw-------`）。
- [ ] **确认浏览器/客户端不走系统不受信代理**：若本机装了全局 HTTP 代理/VPN 抓包软件，确认它不会拦截或记录 `https://*.ts.net` 与内网地址的 Cookie 头。

### 2.2 形态 S1：tailnet 内手机/第二台电脑远程审批（最常用远程形态）

- [ ] **优先用 Tailscale ACL 限制来源**：在 Tailscale 管理后台 ACL 中限制只有你自己的设备 tag/用户组可以访问这台 Mac 的工作台端口（不要对 `*` 全网段放行）。
- [ ] **推荐开启 Tailnet Lock**（防 coordination server 账号被盗后被塞入陌生节点）：
  - 开启前确认所有现有节点都在线且已完成签名；把 `disablement` 救急密钥离线抄写到密码管理器（**不要存在这台 Mac 或 tailnet 内任何机器的文件里**）；注意它与 tailnet 的“新设备网页审批”互斥。
- [ ] **配置 tailnet Serve（HTTPS 入口）并指向 loopback 的 `web-remote`**：
  ```bash
  # 假设 web-remote 在本机 127.0.0.1:53180 监听（由 workstationd 配置固定端口或使用固定反代目标）
  # 先确认 web-remote 本身只绑了 127.0.0.1：
  lsof -nP -iTCP:53180 -sTCP:LISTEN
  # 再配置 serve（仅 tailnet 内可达；HTTPS 证书由 Tailscale 自动签发）：
  tailscale serve --bg --https=443 http://127.0.0.1:53180
  tailscale serve status
  # 确认 funnel 处于关闭状态！
  tailscale funnel status
  ```
- [ ] **Workstation 侧配置核对**（字段以 `apps/workstationd` 配置 schema 为准，以下为逻辑配置项说明）：
  - `remote.enabled: true`（或环境变量 `WORKSTATION_REMOTE_WEB_ENABLED=1`）；
  - `bindHost: '127.0.0.1'`（**让 Serve 做 HTTPS 终止，后端 web-remote 仍只听 loopback**，配合 `trustedProxyCidrs: ['127.0.0.1/32', '::1/128']` 和正确 `publicOrigin`；或让 `web-remote` 自己直终结 TLS 并配 tailnet 证书——二者选一，不要同时混用导致 scheme 判断混乱）。**推荐做法：Serve 终止 HTTPS + `trustedProxyCidrs` 精确只放 `127.0.0.1/32`（同机 loopback 反代），且反代覆写而非追加 `X-Forwarded-For`**。
  - `publicOrigin: 'https://<你的Mac名>.<你的tailnet名>.ts.net'`（**必须 https、不带尾部斜杠、不带路径**）；
  - `tailscaleMode: 'serve'`、`authMode: 'webauthn'`（或 `'pair-invite'` 首次配对后立刻绑 Passkey）；
  - `webauthn.rpID: '<你的Mac名>.<你的tailnet名>.ts.net'`（纯域名，无 `https://`、无端口）；
  - `webauthn.expectedOrigins: ['https://<你的Mac名>.<你的tailnet名>.ts.net']`；
  - `trustedProxyCidrs: ['127.0.0.1/32', '::1/128']`（仅在同机 Serve 反代时填；若是直连 `web-remote` 自己终结 TLS 则填 `[]`！）。
- [ ] **本机 UDS 签发第一张邀请码**：
  - 在本机终端用 `workstation remote pair --scopes gate:read,task:read,evidence:read --ttl 10m` 生成只读链接（先用只读登录绑好 Passkey，之后用 Passkey 登录，再按需授 `gate:resolve`）。
  - 邀请链接含 `#t=` secret，**直接 AirDrop/本机显示二维码扫码**，不要发到微信群/Slack/邮件列表；10 分钟内不用就让它过期或主动 `remote.invite.revoke`。
- [ ] **手机端首登后立即绑定 Passkey**：打开链接完成兑换 → 在“安全/设备”里点“添加 Passkey / 安全密钥” → 用 Touch ID/Face ID 创建 → 之后在设备列表确认这台手机出现在你自己的 `account_id` 下。

### 2.3 形态 S2：跨机 Runner（Mac Control + 另一台机器 Runner）

- [ ] **Runner 机器是专用或受信机器**：Runner 上会执行模型生成的代码与构建脚本——不要拿存有重要生产私钥、未隔离云 root 凭证的共享跳板机当 Runner。
- [ ] **Runner 出站连接 Control，Runner 不开公网入站端口**：`WORKSTATION_CONTROL_URL=wss://<Control地址>:<port>/runner`（非 loopback 必须是 `wss://`）。
- [ ] **证书校验开启**：自签内部 CA 时把 CA 证书 PEM 放到 Runner 本地 0600 文件并通过配置 `tls.caFile` 指定（或 pin Control SPKI 指纹）；**绝不配置 `rejectUnauthorized: false` 或环境变量 `NODE_TLS_REJECT_UNAUTHORIZED=0`**（代码里有静态扫描拦截）。
- [ ] **一次性 enroll 文件引导**：
  - 在 Control 本机 UDS 创建 Runner 专用 enroll 邀请（scope 仅含 `runner:enroll`；这类邀请在 Web `/api/v1/session/exchange` 会被拒绝，只能在 Runner WSS 握手 enroll 使用）。
  - 通过 SSH 传给 Runner 文件而非命令行参数：
    ```bash
    # 确保 ssh 不转发 agent：
    ssh -o ForwardAgent=no -o StrictHostKeyChecking=yes user@runner-host 'umask 077; mkdir -p ~/.workstation-runner && cat > ~/.workstation-runner/enroll.token' < /path/to/local-enroll-token-file
    ssh -o ForwardAgent=no user@runner-host 'chmod 600 ~/.workstation-runner/enroll.token'
    # 启动 Runner 指向该文件，首次成功后 Runner 自动消费并删除它：
    # workstation-runner --enroll-token-file ~/.workstation-runner/enroll.token --state-dir ~/.workstation-runner ...
    ```
  - 检查远端 `ps aux | grep workstation-runner` **看不到**明文 token（只有文件路径）。
- [ ] **Runner 本地配置白名单根目录与本地 Policy 上限**：`allowedProjectRoots` 精确列允许的项目根（如 `["/Users/tbd/Git/FutuClient1", "/Users/tbd/Git/FutuClient2"]`），**不要图省事填 `"/"` 或整个 home 目录**（配置校验也会拒绝 `/` 与纯 home 根）。本地 Policy 的自动批准上限（如最高只允许 A1/A2 自动通过，A3/A4 必须出 Gate）写死在 Runner 本地配置文件，不随远端任务参数放宽。
- [ ] **模型凭证只放 auth-gateway 能读的位置**：上游模型 API Key 通过 Runner 本地环境变量/0600 凭证文件提供给 `auth-gateway` 的 `credentialProvider`，**不写进共享仓库的 `.workstation.yml`、不写进 omp 的 `models.yml` 明文（`models.yml` 只写引用网关环境变量名）**。网关 `upstreamBaseUrl` 只在本地配置写死官方/企业网关地址。
- [ ] **SSH 配置文件检查**：确认 `~/.ssh/config` 对 Runner 主机及内网管理 Host 没有全局 `ForwardAgent yes`；如需要专门加 Host 段：
  ```sshconfig
  Host workstation-runner-*
    ForwardAgent no
  ```
- [ ] **验证 Runner 负向自检通过**：跑 Runner 自带启动自检/测试（`M5-RUN-03` `runner-boot.test.ts`）：子进程 env 无 `SSH_AUTH_SOCK`、git argv 含 `-c core.hooksPath=/dev/null`、非白名单 method 被拒。

---

## 3. 密钥、证书与 Passkey 轮换 SOP

### 3.1 模型上游 API Key 轮换（最简单、无停机）

1. 在模型供应商后台生成新 Key（先别急着删旧 Key）。
2. 更新 Runner 本地 auth-gateway 读取的凭证来源（环境变量或 0600 凭证文件）。
3. 重启 Runner 的 auth-gateway / Runner 进程（auth-gateway 只在内存持有新 key；已在跑的流式响应若正在使用旧网关实例，先 drain 30s 或等当前 turn 结束再重启）。
4. 在供应商后台**吊销旧 Key**。
5. 查看 `remote_audit_log`（或 gateway 日志）确认无 `401` 风暴、无上游回显异常告警。

### 3.2 Control TLS 证书 / 内部 CA 轮换

- **公网 CA（如 Let's Encrypt）**：续期通常不换根 CA。`node:https` 证书文件更新后通过 reload 或重启 `workstationd` 生效；确认 `publicOrigin` 不变。客户端无需任何操作（WebCrypto/DPoP 密钥不受 TLS 证书更换影响）。
- **自签 CA 或 pin SPKI 场景（客户端 pin 了旧 CA/SPKI）**：
  1. 生成新 CA/新证书，但**不要立刻撤销旧 CA**。
  2. 在服务端 TLS 配置中采用**重叠信任窗口**：服务端呈现新证书链（或同时兼容双 CA 的客户端配置分发期）；先在客户端配置文件里加入**新 CA 证书**与旧 CA 并列（`ca` 支持证书数组），用新旧任一验证均通过。
  3. 逐台重启/更新 Runner 与远程客户端本地 CA bundle，确认每台 Runner 都已用新 CA 重连成功（`remote_runners.status === 'online'` 且无 TLS 告警）。
  4. 全部切换完成后，从客户端 CA 列表移除旧 CA，服务端下线旧证书/吊销旧 CA。
  - 注意：若发生的是**对端身份指纹非预期变化**（没人做过证书轮换却报 `PEER_IDENTITY_CHANGED`），**不要直接更新 pin 了事**——先按 §5 应急响应排查是否中间人攻击或 Control 主机被替换。

### 3.3 设备 Ed25519 密钥轮换（例如私钥文件疑似泄露）

设备公钥与 `principals.public_key_fingerprint` 绑定，换密钥对 = **该设备换了一个新公钥身份**，不能直接改库里的 `public_key_fingerprint` 让旧 principal 继承权限（那会让攻击者手里旧 principal 记录与新私钥对应关系混乱）。正确 SOP：

1. 在本机或 Control 的 UDS 管理端找到该设备的 `principal_id`（`workstation remote devices` 或查 `principals` 表 `display_name`）。
2. 用安全主设备/本机 `local-owner` 执行 `remote.device.revoke` 吊销旧 principal（`revoked_at` 置位 + `authz_version + 1` → 旧会话 ≤5s 全部失效）。
3. 在目标设备本地备份后删除旧私钥文件（`<stateDir>/keys/device-ed25519.pem`），重启设备进程自动生成全新 Ed25519 密钥对（新指纹）。
4. 在 Control 本机生成新的一次性配对邀请（10min），让该设备重新 enroll 绑定为新 `principal_id`；确认 `remote_runners`（若是 Runner）完成对账（状态 `reconciling → online`）后再恢复派活。
5. 删除旧 principal 相关的未消费邀请与残留 `ws_tickets`（`purgeExpiredAuthRows` 周期会清理）。

### 3.4 Passkey（安全密钥）换机、丢失与防锁死

- **防锁死黄金法则**：在任何清理/吊销 Passkey 之前，**先确保你还有第二种能用的认证方式**（另一台已登录的 `account_id` 下设备，或本机 UDS `local-owner` 通道——**本机 UDS `local-owner` 永远不依赖 Passkey，这是你永远不会把自己锁在门外的最后底牌**）。
- **丢失某把 Passkey（如某台手机丢了）**：
  1. 用另一台主人设备或**本机 Mac 终端 UDS** 执行：`workstation remote devices` 找到丢失手机的 `principal_id`。
  2. 执行撤销设备（`remote.device.revoke`）——这会设 `principals.revoked_at` 并触发 ≤5s 断连，该设备上的所有会话、已建立的 SSE/WSS 全部失效（即使手机在你手里亮着屏幕，5 秒内也被踢出）。
  3. 同时吊销该 principal 在 `webauthn_credentials` 里的公钥（`revoked_at` 置位；注意：同步 passkey 的公钥在 `account_id` 下若被其他设备共用凭证 ID 需先确认 `credential_id` 归属——Passkey credential ID 是每台 authenticator 生成唯一的，吊销按 `credential_id` 精确吊销即可）。
  4. 若怀疑手机丢失前 session token 已被复制走：补做 `UPDATE principals SET revocation_epoch = revocation_epoch + 1, authz_version = authz_version + 1 WHERE id = ?`（直接 SQL 见 §5.1）。
- **新增备用硬件安全密钥（防单点丢钥匙）**：建议给主人 principal 注册 **2 把 Passkey**（例如手机 Touch ID 一把 + 一枚实体 FIDO2 硬件安全密钥一把）。注册第二把属于高危操作：远程会话需已有近 5min UV step-up，或在本机 UDS 管理界面发起（本机 `local-owner` 可直接发起注册并在终端确认一次）。

---

## 4. 日常安全巡检（建议频率与 SQL）

以下查询全部走索引或主键（`ts`、`outcome`、`risk_class`），对大表也安全。用只读连接执行（`node:sqlite` 打开时 `{ readOnly: true }`，或使用 `sqlite3 -readonly` CLI，**绝不加 `-wal` 锁冲突的写操作**）：

### 4.1 查看最近 24 小时的拒绝、错误与高风险审计

```bash
sqlite3 -readonly "$WORKSTATION_STATE_DIR/workstation.db" <<'SQL'
.headers on
.mode column
SELECT id, datetime(ts/1000, 'unixepoch', 'localtime') AS local_ts,
       risk_class, outcome, action, actor_principal_id, target_kind, target_id
FROM remote_audit_log
WHERE ts >= (CAST(strftime('%s','now') AS INTEGER) - 86400) * 1000
  AND (outcome != 'allow' OR risk_class = 'high')
ORDER BY id DESC
LIMIT 100;
SQL
```
（若 `workstation.db` 文件名以实际配置为准——用 `ls "$WORKSTATION_STATE_DIR"` 确认主库文件名。）

### 4.2 查看当前活跃远程会话与已配对设备

```bash
sqlite3 -readonly "$WORKSTATION_STATE_DIR/workstation.db" <<'SQL'
SELECT s.id AS session_id, s.principal_id, p.kind, p.display_name, s.account_id,
       s.auth_method, s.scopes_json, datetime(s.expires_at/1000,'unixepoch') AS exp_utc
FROM remote_sessions s
JOIN principals p ON p.id = s.principal_id
WHERE s.revoked_at IS NULL AND s.expires_at > (strftime('%s','now')*1000)
  AND p.revoked_at IS NULL
ORDER BY s.last_seen_at DESC;
SQL
```

### 4.3 每 90 天的审计日志冷归档（防 `remote_audit_log` 热表无限膨胀）

按架构专篇 §C11.1：默认热表保留窗口 **90 天**，到期执行以下**归档→校验→记录锚点→小批删旧**流程（示例脚本用 `node:sqlite` 只读导出后写归档文件，再开单写事务按 `id` 范围小批删除——生产环境建议用 `M1-DLC-01` 生命周期模块提供的官方 sweep 接口执行；下面是原理明确的可审查脚本模板）：

```js
// 保存为 /tmp/archive-audit.cjs，先 dryRun=true 检查输出再改 dryRun=false 执行！
const { DatabaseSync } = require('node:sqlite');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');

const dbPath = process.argv[2];              // 真实 workstation.db 路径
const outDir = process.argv[3];              // 归档输出目录（建议放进加密备份盘/CAS 冷存储目录）
const dryRun = process.argv[4] !== 'apply';  // 默认只预演不删！显式传 'apply' 才执行
const retentionDays = 90;
const cutoffMs = Date.now() - retentionDays * 86400_000;

const ro = new DatabaseSync(dbPath, { readOnly: true });
const rows = ro.prepare('SELECT * FROM remote_audit_log WHERE ts < ? ORDER BY id ASC').all(cutoffMs);
ro.close();
if (rows.length === 0) { console.log(JSON.stringify({ archived: 0, dryRun })); process.exit(0); }

const lastRow = rows[rows.length - 1];
const firstRow = rows[0];
const jsonl = rows.map((r) => JSON.stringify(r)).join('\n') + '\n';
const gz = zlib.gzipSync(Buffer.from(jsonl, 'utf8'));
const fileName = `remote-audit-${firstRow.id}-${lastRow.id}-${cutoffMs}.jsonl.gz`;
fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
const outPath = path.join(outDir, fileName);
fs.writeFileSync(outPath, gz, { mode: 0o600 });
const fileSha256 = createHash('sha256').update(gz).digest('hex');

// 归档前先用第 6 节的校验脚本验证这批 rows 内部哈希链连续（略：由归档前离线全链 verify 保证）
const anchor = {
  archivedThroughId: lastRow.id,
  lastArchivedEntryHash: lastRow.entry_hash,
  archiveFile: outPath,
  archiveSha256: fileSha256,
  cutoffMs,
  archivedAt: Date.now(),
};
fs.writeFileSync(path.join(outDir, `anchor-${lastRow.id}.json`), JSON.stringify(anchor, null, 2), { mode: 0o600 });
console.log(JSON.stringify({ dryRun, exportedRows: rows.length, outPath, anchor }));

if (!dryRun) {
  // 同时必须更新运行态使用的链首锚点文件（<stateDir>/audit-chain-anchor.json，0600）
  const workstationDir = path.dirname(dbPath);
  const tmpAnchor = path.join(workstationDir, `.audit-chain-anchor.json.tmp.${process.pid}`);
  fs.writeFileSync(tmpAnchor, JSON.stringify({ nextExpectedId: lastRow.id + 1, prevHash: lastRow.entry_hash }, null, 2), { mode: 0o600 });
  fs.renameSync(tmpAnchor, path.join(workstationDir, 'audit-chain-anchor.json'));

  const w = new DatabaseSync(dbPath);
  w.exec('PRAGMA busy_timeout = 3000;');
  // 按主键 id 范围分批删除，每批 5000 行一个事务，避免长事务卡死在线业务
  while (true) {
    w.exec('BEGIN IMMEDIATE');
    const info = w.prepare('DELETE FROM remote_audit_log WHERE id IN (SELECT id FROM remote_audit_log WHERE id <= ? LIMIT 5000)').run(lastRow.id);
    w.exec('COMMIT');
    if (Number(info.changes) === 0) break;
  }
  w.close();
  console.log('archive & bounded purge completed');
}
```

**注意**：在线 `M5-RAT-01` `AuditLogger` 在插入下一行时，应优先读取当前表内最后一行；当表内刚被清空（例如首批全部归档后第一笔新审计）时，**必须读取 `audit-chain-anchor.json` 中的 `{ nextExpectedId, prevHash }` 作为 `id` 与 `prev_hash` 初值**（若文件不存在才回退创世 `id=1, prev_hash=64个'0'`）。这一衔接规则保证“清空已归档行后链依然连续不断”。离线校验时用 §6 脚本的 `--anchor-file` 参数指向该锚点文件（或 `--anchor-id`/`--anchor-hash` 显式传入）。

---

## 5. 安全事件应急 SOP（按场景照做）

### 5.1 场景 A：怀疑某台设备 / session token / 邀请码泄露

**目标：≤30 秒内切断该身份的一切远程访问，同时不影响本机 Mac 正常使用。**

1. **保持冷静，用本机可信终端（Mac 本机 UDS）操作**（本机 UDS 不受远程吊销波及）。
2. **优先走 CLI（内部走 `remote.device.revoke` 标准路径，自动递增版本与写哈希链审计）**：
   ```bash
   ws remote devices            # 列出设备 principalId、displayName、最后活跃时间
   ws remote revoke --principal <principalId>
   ```
3. **若 CLI/守护进程异常，直接用 SQL 紧急止血（写操作需短暂 `BEGIN IMMEDIATE`，先确保知道自己在做什么）**：
   ```bash
   sqlite3 "$WORKSTATION_STATE_DIR/workstation.db" <<'SQL'
   PRAGMA busy_timeout = 5000;
   BEGIN IMMEDIATE;
   -- 把 :pid 替换为目标 principal_id（在 sqlite3 里直接字面量替换）
   UPDATE principals
      SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000),
          revocation_epoch = revocation_epoch + 1,
          authz_version = authz_version + 1
    WHERE id = ':pid';
   UPDATE remote_sessions
      SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000)
    WHERE principal_id = ':pid' AND revoked_at IS NULL;
   UPDATE webauthn_credentials
      SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000)
    WHERE principal_id = ':pid' AND revoked_at IS NULL;
   COMMIT;
   SQL
   ```
   - 撤后 `≤5 秒`内该设备的所有已建 SSE 与 WSS 连接会被服务端主动关闭（正常 `M5-WAP-01`/`M5-DMN-01` 运行时每请求实时查库 + 内部撤销事件 + ≤2s 兜底复查），新请求立刻 401。
   - 如果只是**单个浏览器 tab 的 session token 疑似泄露**而不想注销整台手机：只把上面第二条 `remote_sessions` 的 `WHERE principal_id = ':pid'` 换成 `WHERE id = ':sessionId'`（保留 principal 与其他会话），同时写一条手工审计说明。
4. **如果是邀请链接（未兑换或已兑换）泄露**：
   - 未兑换：立即撤销邀请——`workstation` RPC `remote.invite.revoke` 或 SQL：`UPDATE pairing_invites SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000) WHERE token_hash = '<sha256hex>' AND used_at IS NULL;`（手上有明文链接时先算 hash：`node -e 'console.log(require("crypto").createHash("sha256").update(process.argv[1]).digest("hex"))' '<token>'`）。
   - 已兑换但不是你兑的（攻击者抢先兑换了）：按第 2/3 步找到 `used_by` 对应的陌生 `principal_id` 立即吊销设备。
5. **核查攻击者在泄露窗口内做了什么**（用 §4.1 SQL，把 `WHERE` 条件改为 `actor_principal_id = '<pid>' AND ts >= <泄露开始毫秒>`）：
   - 看有没有 `gate.resolve`（`target_kind='gate'`）、`task.submit`（`target_kind='task'`）、`remote.principal.grantScopes` 等记录。
   - 对可疑批准过的任务：在本机检查对应工作区 `git status` / `git diff` / 最近 commit，确认没有恶意代码被合并或 push（默认 Draft MR 不自动 merge 是一道重要防线）。
6. **视情况轮换更高层秘密**：如果怀疑泄露的会话曾执行过 `task:submit` 或查看过含敏感信息的证据，评估是否需要轮换模型 API Key 或 GitLab token（按 §3.1 流程）。

### 5.2 场景 B：发现端口误暴露到公网 / 误开了 Funnel / 误绑 `0.0.0.0`

1. **立即关闭公网暴露面**（按你使用的暴露方式选一条，先断公网再查原因）：
   ```bash
   # 若误开了 tailscale funnel：
   tailscale funnel reset
   tailscale funnel status

   # 若 tailscale serve 配错了目标端口：关闭 serve 或改回正确 loopback 端口
   tailscale serve reset

   # 若 workstationd 的 web-remote 直接绑了 0.0.0.0 或公网 IP：
   # 在本机停止 workstationd（或远程关闭其远程监听功能）——优先用优雅停机：
   ws daemon stop   # 若 CLI 子命令名称不同，以 ws --help 为准；不要用 pkill -f node 乱杀其它进程！
   ```
   也可以用防火墙临时拦截入站（macOS 应用程序防火墙/路由器端口映射检查）。**检查路由器是否做了 UPnP/NAT-PMP 端口映射**：若路由器自动映射了端口，登录路由器删除该映射。
2. **在暴露期间一律假定所有会话凭证可能被公网抓包/尝试窃取**——执行**全员远程会话强制下线与轮换**：
   ```bash
   sqlite3 "$WORKSTATION_STATE_DIR/workstation.db" <<'SQL'
   PRAGMA busy_timeout = 5000;
   BEGIN IMMEDIATE;
   UPDATE remote_sessions
      SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000)
    WHERE revoked_at IS NULL;
   UPDATE principals
      SET authz_version = authz_version + 1,
          revocation_epoch = revocation_epoch + 1
    WHERE kind IN ('device', 'human');
   UPDATE pairing_invites
      SET revoked_at = (CAST(strftime('%s','now') AS INTEGER)*1000)
    WHERE used_at IS NULL AND revoked_at IS NULL;
   COMMIT;
   SQL
   ```
   （注：这里**不设置** `principals.revoked_at`，所以设备和 Passkey 公钥仍有效，只是所有旧会话全部作废——之后所有设备需要用 Passkey 重新登录一次即可恢复，不需要重新配对。）
3. **检查暴露期间是否有未授权访问成功**：
   - 跑 §4.1 查询暴露时间窗内所有 `outcome='allow'` 且 `actor_principal_id` 不是你已知设备的审计记录。
   - 检查是否有新出现的陌生 `principals` 行（`created_at` 在暴露窗口内）→ 有则单独吊销。
   - 跑第 6 节离线哈希链脚本确认审计记录未被篡改或删行（若你归档过审计，记得带上 `--anchor-file`/`--anchor-id` 与 `--anchor-hash`）。
4. **若发现非授权 mutation 或敏感数据被读取迹象**：按泄露等级追加轮换模型 API Key（§3.1）、GitLab token（在 GitLab 后台 Revoke 后重发最小权限 token）与受影响设备密钥（§3.3）。
5. **修复配置后重新上线**：确保 `assertSecureRemoteExposure` 测试/配置项全部符合 §2 清单（`funnel` 硬拒、`publicOrigin` https、`authMode` 非 none、`bindHost` loopback 或受信 TLS 反代），在隔离端口先自测通过再恢复公网/tailnet 入口。

### 5.3 场景 C：怀疑某台远程 Runner 已被入侵（机器上跑的恶意代码失控）

1. **Control 侧立即隔离 + 撤销 Runner 身份**（防止它继续收新任务或伪造事件）：
   ```bash
   ws remote quarantine --runner <runnerId>   # 内部走 admin:runner（本机 UDS 可用），状态改为 quarantined，不远程 kill/wipe
   ```
   再用 §5.1 第 3 步 SQL 把该 Runner 对应的 `principals` 行（`kind='runner'`，`id = remote_runners.principal_id`）设 `revoked_at` 并递增 `authz_version`——**断开并拒收它的 WSS 重连**。
2. **防双写保护账本完整性**：
   - `M5-SCH-02` 的租约 fencing 会让它的旧 `fencing_token` 失效；它名下 `in-flight` 任务应已被标记为 `interrupted_unknown`（**不要直接在这些任务上点“立刻重跑”，除非你已确认旧 Runner 上的 Agent 进程确实停了**，否则旧机还在写代码、新机又跑一遍会双写冲突）。
3. **到 Runner 机器本机处置（假设它不可信，谨慎操作）**：
   - 从一台**干净的可信机器**通过 SSH（`ForwardAgent=no`）登录 Runner；先冻结证据再停进程：记录 `ps auxf`、网络连接 `lsof -i` 到本地文件。
   - 只终止本 Runner 相关的进程组（用精确的 PID，**绝不 `killall node` 或 `pkill -f python`** 误杀 Runner 机器上其他正常服务）。
   - 吊销该 Runner 上可能落地过的**短期凭证**：auth-gateway 的 per-binding token 随 Runner/网关进程停止已失效（内存表清空）；检查 Runner 本地 `~/.workstation-runner/` 下是否还有残留未消费的 `enroll.token`（删除）或 `models.yml` 临时文件（清理）。
   - 检查 Runner 本地 `allowedProjectRoots` 下的工作区是否被篡改、git remote URL 是否被改（`git remote -v` 检查有没有被改成攻击者地址，防下次 push 把代码推到攻击者仓库！）。
4. **Runner 重装/可信恢复**：不要在被入侵的 OS 上简单“删了再装”当无事发生——彻底重装 Runner 系统或从干净镜像恢复后，按 §3.3 生成**全新设备密钥对**重新 enroll（旧 principal 已吊销，新 principal 全新指纹）。
5. **检查被污染代码是否流向 GitLab**：检查该 Runner 参与过的任务分支与 Draft MR diff 是否包含恶意文件（如 `.git/hooks` 不可被 commit 但 `.github/workflows`、CI 脚本、包管理 `postinstall` 脚本可能被植入！重点检查 `package.json` scripts、CI yaml、构建脚本变动）。

### 5.4 场景 D：离线审计哈希链校验失败（`verifyAuditChain` 或脚本返回非零）

1. **不要原地尝试修复哈希或覆盖数据库**。立刻保护现场：
   - 若正在运行，先正常停止 `workstationd`（确保 WAL 合并落盘）；或用 SQLite 在线备份 API 做一致性只读副本。
   - 把 DB 文件、`-wal`/`-shm`（若存在）连同当前 `audit-chain-anchor.json` **复制**到独立取证目录：`cp -p workstation.db* /tmp/workstation-forensics-<ts>/`，记录每个副本的 `shasum -a 256`。
2. **在取证副本上运行离线校验脚本**（`{ readOnly: true }` 打开副本），拿到精确的 `reason` 与 `id`：
   - `id_gap_or_reorder`：说明有行被物理 DELETE（或手工插入跳过了 id）。`id` 是包含在 `entry_hash` 里的，删一行后下一行的 `entry_hash` 就对不上 `prev_hash` 链条顺序。
   - `hash_mismatch`：该行内容（`detail_json`/`ts`/`outcome`/`target_id` 等任意字段）或 `prev_hash` 被直接 SQL 修改过。
3. **交叉对照独立副本与 CAS 快照**：找到 `M1-DLC-01` 最近一次一致性快照（`data.backup`）或历史归档文件（§4.3 生成的 `.jsonl.gz` 与 `.json` manifest，核对 `archiveSha256`）。对比健康快照与当前库从哪个 `id` 开始分叉，确定篡改窗口。
4. **结合业务表交叉验证**：即使攻击者重算了整条哈希链（只有当他拿到能绕过 SQLite 触发器/离线重算的完整写权限并重写所有后续行才可能——哈希链防的是**静默篡改与部分删改**，不能防一个已经能离线重写整个数据库文件的攻击者！这一点要客观理解：哈希链大幅提高篡改成本并留下分叉证据，配合定期把 `lastArchivedEntryHash` 锚点外发到**另一台机器/不可变存储**，才能防“离线全链重算”），也要核对 `gates`/`tasks`/`events` 表里的关键状态与审计记录是否吻合。
   - **增强建议（架构已预留接口思想）**：把每次审计归档锚点 `entry_hash`（或每日链尾 hash）自动追加写一份到**另一台设备/私有 Git 仓库/对象存储**——异地只追加副本是防“完全控制本机后重算整条链”的终极兜底。

---

## 6. 审计哈希链离线校验脚本（已在 Node v24.19.0 + `node:sqlite` 实测）

将下面完整内容保存为 `verify-audit-chain.cjs`（例如放在 `~/bin/` 或运维工具目录）。只读打开数据库（`readOnly: true`），零第三方 npm 依赖，只用 Node 24 内置 `node:sqlite` 与 `node:crypto`。

```javascript
#!/usr/bin/env node
// 用法：
//   1) 从未被归档过的链首（创世）开始全链校验：
//      node verify-audit-chain.cjs /path/to/workstation.db
//   2) 若做过归档清理，从锚点继续校验在线表（二选一）：
//      node verify-audit-chain.cjs /path/to/workstation.db --anchor-file /path/to/audit-chain-anchor.json
//      node verify-audit-chain.cjs /path/to/workstation.db --anchor-id 1051 --anchor-hash <上一行的entry_hash>
//
// 退出码：0 = 校验通过；1 = 参数/读取错误；2 = id 缺口或乱序（疑似删行/插行）；3 = prev_hash 或 entry_hash 不匹配（疑似改行）

'use strict';
const { DatabaseSync } = require('node:sqlite');
const { createHash } = require('node:crypto');
const fs = require('node:fs');

function canon(v) {
  if (v === null || typeof v !== 'object') return JSON.stringify(v);
  if (Array.isArray(v)) return '[' + v.map(canon).join(',') + ']';
  return '{' + Object.keys(v).sort().map((k) => JSON.stringify(k) + ':' + canon(v[k])).join(',') + '}';
}
const sha = (s) => createHash('sha256').update(s, 'utf8').digest('hex');

function fail(obj, code) {
  process.stderr.write(JSON.stringify(obj) + '\n');
  process.exit(code);
}

const dbPath = process.argv[2];
if (!dbPath) fail({ ok: false, reason: 'usage: node verify-audit-chain.cjs <workstation.db> [--anchor-file path | --anchor-id N --anchor-hash HEX]' }, 1);

const args = process.argv.slice(3);
const opt = (flag) => {
  const i = args.indexOf(flag);
  return i !== -1 ? args[i + 1] : undefined;
};

let prevHash = '0'.repeat(64);
let expectedId = 1;
const anchorFile = opt('--anchor-file');
if (anchorFile) {
  const a = JSON.parse(fs.readFileSync(anchorFile, 'utf8'));
  // 兼容两种锚点 JSON 格式：{ nextExpectedId, prevHash }（运行态链首锚点）或 { archivedThroughId, lastArchivedEntryHash }（归档 manifest）
  if (typeof a.nextExpectedId === 'number' && typeof a.prevHash === 'string') {
    expectedId = a.nextExpectedId;
    prevHash = a.prevHash;
  } else if (typeof a.archivedThroughId === 'number' && typeof a.lastArchivedEntryHash === 'string') {
    expectedId = a.archivedThroughId + 1;
    prevHash = a.lastArchivedEntryHash;
  } else {
    fail({ ok: false, reason: 'invalid_anchor_file_format', anchorFile }, 1);
  }
} else if (opt('--anchor-id') !== undefined && opt('--anchor-hash') !== undefined) {
  expectedId = Number(opt('--anchor-id'));
  prevHash = opt('--anchor-hash');
}

let db;
try {
  db = new DatabaseSync(dbPath, { readOnly: true });
} catch (e) {
  fail({ ok: false, reason: 'open_failed', message: String(e && e.message || e) }, 1);
}

let checked = 0;
let firstId = null;
let lastHash = null;
try {
  for (const r of db.prepare('SELECT * FROM remote_audit_log ORDER BY id ASC').iterate()) {
    if (firstId === null) firstId = r.id;
    if (r.id !== expectedId) {
      fail({ ok: false, reason: 'id_gap_or_reorder', id: r.id, expectedId, checked }, 2);
    }
    // 校验 detail_json 文本本身是否为规范 canonical JSON（防只改空白/键序再拼 hash 的边角）
    try {
      if (canon(JSON.parse(r.detail_json)) !== r.detail_json) {
        fail({ ok: false, reason: 'detail_json_not_canonical', id: r.id }, 3);
      }
    } catch {
      fail({ ok: false, reason: 'detail_json_invalid_json', id: r.id }, 3);
    }
    const payload = {
      id: r.id,
      ts: r.ts,
      actor_principal_id: r.actor_principal_id,
      actor_account_id: r.actor_account_id,
      auth_method: r.auth_method,
      remote_ip: r.remote_ip,
      risk_class: r.risk_class,
      action: r.action,
      target_kind: r.target_kind,
      target_id: r.target_id,
      outcome: r.outcome,
      detail_json: r.detail_json,
    };
    const calc = sha(prevHash + '\n' + canon(payload));
    if (r.prev_hash !== prevHash || r.entry_hash !== calc) {
      fail({ ok: false, reason: 'hash_mismatch', id: r.id, expectedPrevHash: prevHash, actualPrevHash: r.prev_hash }, 3);
    }
    prevHash = r.entry_hash;
    lastHash = r.entry_hash;
    expectedId++;
    checked++;
  }
} catch (e) {
  fail({ ok: false, reason: 'read_error', message: String(e && e.message || e), checked }, 1);
} finally {
  db.close();
}

console.log(JSON.stringify({ ok: true, checked, fromId: firstId, nextExpectedId: expectedId, lastEntryHash: lastHash, tailPrevHash: prevHash }));
```

### 6.1 先自测脚本本身有效（在 `/tmp` 沙盒里跑，绝不碰真实库！）

下面是一段**自包含的沙盒演练**：在 `/tmp` 建临时 SQLite 文件库、执行 `005_remote.sql` 建 `remote_audit_log`、按精确规则插入 3 行哈希链审计、跑脚本确认 `ok:true`，再分别模拟“改 `detail_json`”和“删第 1 行”，确认脚本能以退出码 `3` 和 `2` 抓出来（本次交付前已在 `node:sqlite` 实测三种结果全部符合预期）：

```bash
node - <<'EOF'
const { DatabaseSync } = require('node:sqlite');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'workstation-audit-selftest-'));
const dbPath = path.join(dir, 'test.db');
const scriptPath = path.join(process.cwd(), 'verify-audit-chain.cjs'); // 若脚本在别处，改成绝对路径
if (!fs.existsSync(scriptPath)) { console.error('请先把上面的脚本保存为当前目录下的 verify-audit-chain.cjs，或修改 scriptPath'); process.exit(1); }

const canon = (v) => v === null || typeof v !== 'object' ? JSON.stringify(v) : Array.isArray(v) ? '[' + v.map(canon).join(',') + ']' : '{' + Object.keys(v).sort().map((k) => JSON.stringify(k) + ':' + canon(v[k])).join(',') + '}';
const sha = (s) => createHash('sha256').update(s, 'utf8').digest('hex');

const db = new DatabaseSync(dbPath);
db.exec(fs.readFileSync('packages/storage/migrations/005_remote.sql', 'utf8'));
for (const e of [
  { ts: 1700000000001, action: 'session.exchange', outcome: 'allow', detail: { token: '[REDACTED]' } },
  { ts: 1700000000002, action: 'gate.resolve', outcome: 'allow', detail: { gateId: 'g1' } },
  { ts: 1700000000003, action: 'remote.principal.grantScopes', outcome: 'deny', riskClass: 'high', detail: {} },
]) {
  const last = db.prepare('SELECT id, entry_hash FROM remote_audit_log ORDER BY id DESC LIMIT 1').get();
  const id = last ? last.id + 1 : 1;
  const prev = last ? last.entry_hash : '0'.repeat(64);
  const dj = canon(e.detail);
  const p = { id, ts: e.ts, actor_principal_id: null, actor_account_id: null, auth_method: null, remote_ip: null, risk_class: e.riskClass || 'low', action: e.action, target_kind: null, target_id: null, outcome: e.outcome, detail_json: dj };
  db.prepare('INSERT INTO remote_audit_log (id, ts, actor_principal_id, actor_account_id, auth_method, remote_ip, risk_class, action, target_kind, target_id, outcome, detail_json, prev_hash, entry_hash) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)')
    .run(id, e.ts, null, null, null, null, p.risk_class, e.action, null, null, e.outcome, dj, prev, sha(prev + '\n' + canon(p)));
}
db.close();

console.log('1. 干净库:', execFileSync('node', [scriptPath, dbPath], { encoding: 'utf8' }).trim());

const t1 = new DatabaseSync(dbPath);
t1.prepare('UPDATE remote_audit_log SET detail_json = ? WHERE id = 2').run('{"gateId":"evil"}');
t1.close();
const r1 = spawnSync('node', [scriptPath, dbPath], { encoding: 'utf8' });
console.log('2. 篡改 detail_json（期望退出码 3）:', 'exit=' + r1.status, r1.stderr.trim());

const t2 = new DatabaseSync(dbPath);
t2.prepare('DELETE FROM remote_audit_log WHERE id = 1').run();
t2.close();
const r2 = spawnSync('node', [scriptPath, dbPath], { encoding: 'utf8' });
console.log('3. 删除第 1 行（期望退出码 2）:', 'exit=' + r2.status, r2.stderr.trim());

fs.rmSync(dir, { recursive: true, force: true });
EOF
```

预期输出（数字逐字一致）：
```text
1. 干净库: {"ok":true,"checked":3,...}
2. 篡改 detail_json（期望退出码 3）: exit=3 {"ok":false,"reason":"hash_mismatch","id":2,...}
3. 删除第 1 行（期望退出码 2）: exit=2 {"ok":false,"reason":"id_gap_or_reorder","id":2,"expectedId":1,...}
```
（若首次校验前 `AuditLogger` 使用了内存 `Map` 键序但已统一走 `canonicalJson` 排序，则 `detail_json_not_canonical` 检查也能稳定通过；第 6 节脚本比任务内 `verifyAuditChain` 多做了这一条 canonical 自检，更严格。）

---

## 7. 远程安全自测 curl 清单（只对自建隔离测试实例执行）

前置：在临时目录启动一个隔离测试 `workstationd`（绑定 `127.0.0.1` 随机端口 `PORT`，`WORKSTATION_STATE_DIR=/tmp/workstation-sec-test-state`），并准备：
- `BASE="http://127.0.0.1:$PORT"`
- 一个有效邀请码明文 `$INVITE`（本机 UDS `workstation remote pair --scopes gate:read,task:read,evidence:read --ttl 10m` 生成，取 `#t=` 后的值）。

### 7.1 认证与默认只读基线

```bash
# 1. 兑换正确邀请 → 期望 200/201；响应头 Set-Cookie 应为 __Host-workstation_session=...; Secure; HttpOnly; Path=/; SameSite=Strict（无 Domain）
#    注意：若实例是纯 HTTP loopback 且开了 allowInsecureLoopbackCookie，cookie 名应为 workstation_local_session（不带 __Host-）；
#    对浏览器来说 __Host- 必须带 Secure，下面 curl 只是人工核对接头字符串。
curl -sS -D /tmp/workstation-h.txt -c /tmp/workstation-cookies.txt -o /tmp/workstation-body.json \
  -H "Host: 127.0.0.1:$PORT" \
  -H "Origin: $BASE" \
  -H "Content-Type: application/json" \
  --data "{\"token\":\"$INVITE\"}" \
  "$BASE/api/v1/session/exchange"
cat /tmp/workstation-h.txt; cat /tmp/workstation-body.json; echo

# 从响应 JSON 提取 csrfToken（下面用 node 解析，不依赖 jq）：
CSRF=$(node -e 'console.log(JSON.parse(require("fs").readFileSync("/tmp/workstation-body.json","utf8")).csrfToken)')

# 2. 同一邀请再兑换一次 → 期望 401，错误码为 INVITE_INVALID_OR_EXPIRED（与乱写 token 的错误完全一致）
curl -sS -o /tmp/workstation-r1.json -w 'HTTP %{http_code}\n' \
  -H "Host: 127.0.0.1:$PORT" -H "Origin: $BASE" -H "Content-Type: application/json" \
  --data "{\"token\":\"$INVITE\"}" "$BASE/api/v1/session/exchange"
curl -sS -o /tmp/workstation-r2.json -w 'HTTP %{http_code}\n' \
  -H "Host: 127.0.0.1:$PORT" -H "Origin: $BASE" -H "Content-Type: application/json" \
  --data '{"token":"definitely-wrong-token-0000000000000000"}' "$BASE/api/v1/session/exchange"
# 比较两次错误响应体是否完全一致（防枚举预言机）：
diff -u /tmp/workstation-r1.json /tmp/workstation-r2.json && echo "PASS: 错误响应完全一致"

# 3. 默认 scopes 只有只读三件套 → 带全 Cookie+CSRF+Origin 去批 gate 也应 403（除非显式授予了 gate:resolve）
curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w 'resolve with default scopes -> HTTP %{http_code} (期望 403)\n' \
  -H "X-CSRF-Token: $CSRF" -H "Origin: $BASE" -H "Content-Type: application/json" \
  -H "Idempotency-Key: test-key-0001" \
  --data '{"choice":"approve"}' "$BASE/api/v1/gates/g-nonexistent/resolve"
# 注意：若 handler 先查 BOLA 归属再查 scope，对不存在 gate 返回 404 也正确（绝不返回他人数据）；用一个真实存在的本账号 gate 测时返回 403 即 scope 拦截生效。
```

### 7.2 Host 伪造（DNS rebinding 防线）与 CSRF / Origin / Content-Type / 安全头

```bash
# 1. 伪造 Host 为攻击者域名（即使请求发往 127.0.0.1，HTTP 层 Host 头错了也必须拒）→ 期望 400 或 403
curl -sS -o /dev/null -w 'evil Host -> HTTP %{http_code} (期望 400/403)\n' \
  -H "Host: evil.example" "$BASE/api/v1/gates"
curl -sS -o /dev/null -w 'suffix-trick Host -> HTTP %{http_code} (期望 400/403)\n' \
  -H "Host: 127.0.0.1.evil.example:$PORT" "$BASE/api/v1/gates"
# 同时伪造 Mozilla User-Agent 试图绕过 → 仍应 400/403（证明不看 UA）：
curl -sS -A "Mozilla/5.0" -o /dev/null -w 'evil Host + Mozilla UA -> HTTP %{http_code} (期望 400/403)\n' \
  -H "Host: evil.example" "$BASE/api/v1/gates"

# 2. 非 GET 缺 Origin 或 Origin: null / 跨源 Origin → 期望 403
for ORIGIN_VAL in "null" "https://evil.example"; do
  curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w "Origin=$ORIGIN_VAL -> HTTP %{http_code} (期望 403)\n" \
    -H "X-CSRF-Token: $CSRF" -H "Origin: $ORIGIN_VAL" -H "Content-Type: application/json" \
    -H "Idempotency-Key: test-key-0002" --data '{"choice":"approve"}' "$BASE/api/v1/gates/g1/resolve"
done
curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w 'missing Origin POST -> HTTP %{http_code} (期望 403)\n' \
  -H "X-CSRF-Token: $CSRF" -H "Content-Type: application/json" -H "Idempotency-Key: test-key-0003" \
  --data '{"choice":"approve"}' "$BASE/api/v1/gates/g1/resolve"

# 3. Content-Type 为 text/plain（跨站简单请求可伪造）→ 期望 415
curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w 'text/plain POST -> HTTP %{http_code} (期望 415)\n' \
  -H "X-CSRF-Token: $CSRF" -H "Origin: $BASE" -H "Content-Type: text/plain" \
  -H "Idempotency-Key: test-key-0004" --data '{"choice":"approve"}' "$BASE/api/v1/gates/g1/resolve"

# 4. 缺 CSRF header → 期望 403
curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w 'missing CSRF -> HTTP %{http_code} (期望 403)\n' \
  -H "Origin: $BASE" -H "Content-Type: application/json" -H "Idempotency-Key: test-key-0005" \
  --data '{"choice":"approve"}' "$BASE/api/v1/gates/g1/resolve"

# 5. 安全响应头检查（HTML 与 API 都查）
curl -sS -D - -o /dev/null "$BASE/" | grep -iE 'content-security-policy|x-frame-options|x-content-type-options|referrer-policy|cache-control'
# 期望 CSP 含 frame-ancestors 'none' 和 script-src 'self'（无 unsafe-inline script），X-Frame-Options: DENY

# 6. BOPLA 额外字段拒绝 → body 塞 actorPrincipalId / scopes 应 400
curl -sS -b /tmp/workstation-cookies.txt -o /dev/null -w 'BOPLA extra field -> HTTP %{http_code} (期望 400)\n' \
  -H "X-CSRF-Token: $CSRF" -H "Origin: $BASE" -H "Content-Type: application/json" \
  -H "Idempotency-Key: test-key-0006" \
  --data '{"title":"t","objective":"o","projectRef":"demo","actorPrincipalId":"admin","scopes":["admin:pair"]}' \
  "$BASE/api/v1/tasks"
```

### 7.3 并发兑换唯一性（20 路并发只有 1 个成功）

```bash
INV2="<换一个新的有效邀请 token>"
seq 1 20 | xargs -P 20 -I{} curl -s -o /tmp/workstation-conc-{}.txt -w '%{http_code}\n' \
  -H "Host: 127.0.0.1:$PORT" -H "Origin: $BASE" -H "Content-Type: application/json" \
  --data "{\"token\":\"$INV2\"}" "$BASE/api/v1/session/exchange" | sort | uniq -c
# 期望输出类似：
#    1 200（或 201，只有一个 2xx）
#   19 401
```

### 7.4 清理测试临时文件

```bash
rm -f /tmp/workstation-h.txt /tmp/workstation-cookies.txt /tmp/workstation-body.json /tmp/workstation-r1.json /tmp/workstation-r2.json /tmp/workstation-conc-*.txt
# 停止隔离测试实例后清理临时状态目录：
rm -rf /tmp/workstation-sec-test-state
```

---

## 8. 故障排查速查表

| 现象 | 最可能原因 | 排查与解决 |
|---|---|---|
| 手机打开 Serve 链接报 400/403，本机 `curl 127.0.0.1` 正常 | `publicOrigin` 或 `Host` 白名单没包含 `https://<mac>.<tailnet>.ts.net`（例如少写了端口或 Host 带了 `:443` 而归一化不一致） | 核对 `publicOrigin` 与浏览器地址栏完全一致；`tailscale serve status` 确认转发目标端口就是当前 `web-remote` 端口（重启后若端口是 `:0` 随机分配会漂移——Serve 模式下务必给 `web-remote` 配**固定 loopback 端口**） |
| 一切换网络/Wi-Fi 手机 SSE 就断，刷新又要重新登录 | session idle 过期（默认 15 分钟 idle）或浏览器开了“阻止所有 cookie”/隐私模式清空 cookie | 检查 `remote_sessions.idle_expires_at`；确认浏览器允许该站点第一方 cookie；只读监控可配 idle ≤1h |
| 点了高危批准提示 401/403 要求重新验证（step-up） | `last_step_up_at` 已超过 5 分钟，或当前 principal 还没绑定任何 Passkey | 属正常安全拦截：到“安全验证”页用 Touch ID/Passkey 做一次 UV 再重试（幂等键相同也不会重复批准） |
| 换浏览器/清浏览器数据后 DPoP 请求 401 | 该浏览器 session 绑定了旧 `cnf_jkt`，而清数据把 IndexedDB 里的非导出 WebCrypto 私钥删了 | 用 Passkey/新邀请重新登录建立新 session（旧 session 可在安全页撤销） |
| Runner 突然不再接新任务，状态为 `quarantined` 或 `reconciling` | 心跳超时触发 quarantine，或重连后对账未完成 | 在 Control 查 `remote_runners.last_heartbeat_at` 与 `status`；确认网络恢复后在管理端触发 `reconcile`/`resume`（`admin:runner` + step-up）；**不要强改数据库把状态直接 UPDATE 成 online 跳过对账** |
| 外部 GitLab/内网域名访问正常，但 `safeOutboundFetch` 报被 BlockList 拦截 | 该域名解析到了内网私网 IP（企业内网 GitLab 常见于 `10.x`/`172.16.x`/`192.168.x`） | 这是 C9 的正常保护！对**你自己明确信任的固定内部域名**把精确主机名（如 `git.example.internal`，全小写全等）加入对应调用的 `allowlistHosts` 配置，绝不要为了图省事关闭整个 BlockList |
| `audit-architecture.mjs` 报 `SCAN ` 失败 | 有人改了 SQL 查询条件（如把 `WHERE revoked_at IS NULL AND expires_at < ?` 改成不匹配部分索引谓词的写法） | 对照 `interface-freeze.md` §12/§13 固定 SQL 模板修改；部分索引要求查询 `WHERE` 显式包含 `revoked_at IS NULL` 或 `used_at IS NULL` 等索引谓词才能命中 |

---

## 9. 版本升级与依赖安全监控

- **升级 `jose` / `@simplewebauthn/server` / `workstation` 前**：查看其 GitHub Releases 与 GitHub Security Advisories（`https://github.com/panva/jose/security/advisories`、`https://github.com/simplewebauthn/simplewebauthn/security/advisories`），升级后同步精确版本号到 `package.json`、重新生成 lockfile 并跑 `packages/web-remote` 与 `packages/protocol` 全部测试。
- **跟踪 MCP / Agent 生态新漏洞**：关注 GitHub Advisory Database 中 `mcp`、`modelcontextprotocol`、`ray`、`ollama` 以及你所用 ACP harness（omp、claude-agent-acp、codex-acp 等）的新 GHSA；重点关注“localhost 默认无认证”、“Origin 校验绕过”、“stdio 命令注入”、“OAuth token 转发”四类关键词——它们直接对应我们的 C1/C2/C6/C7。
- **Workstation 自身配置升级**：每当升级 Workstation 主版本，若 `package-exports-contract.json` 或 `005_remote.sql` 有变更，先备份数据库快照再启动（`runMigrations` 校验 checksum），启动后立即确认 `workstation doctor` 与 `audit-architecture.mjs` 全绿。
