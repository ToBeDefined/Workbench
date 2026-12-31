# M5 远程工作台验收手册（离线自动化 + 人工跨机/真模型清单）

## 0. 验收状态与边界声明

- **已由离线自动化验证（默认 `verify` 覆盖）**：`node test-e2e/m5/run-local-chaos.mjs`。
  - 使用真实子进程启动 `workstationd`（Control 组合根，含 `web-remote` HTTP/SSE 与远程 WSS）与 **2 个独立 `workstation-runner` 子进程**（分别上报 `darwin/ios` 与 `linux/android` 异构标签，加载显式注入的测试专用脚本化 driver，**成本 $0、零公网访问**）。
  - 自研 TCP 混沌代理（`test-e2e/m5/chaos-tcp-proxy.mjs`）只做字节流安全混沌原语：`dropConnections()`（RST 闪断）、`blackhole(ms)`（无 RST 假死/网络分区）、`addLatency(ms, jitterMs)`、`throttleBps(bps)`；绝不在 TLS 密文流中复制/重排字节。
- **本次由后台 agent 未代跑的项目（如实标记 `not_run`）**：
  1. **跨两台物理机部署**（Mac Control + 第二台 Mac/Linux Runner 真机部署）：`not_run`（保留人工执行清单见第 3 节）。
  2. **付费真实模型（`WORKSTATION_RUN_LIVE_MODEL_TESTS=1`）**：`not_run`（保留人工执行与硬预算熔断见第 5 节；`test-e2e/m5/run-live-model.mjs` 已实现授权与预算守卫，未设环境变量时输出 `not_run` 并以 0 退出）。
  3. **手机真机 Tern `tern remote` / 手机浏览器与桌面 GUI Review**：`not_run`（保留人工核对清单见第 4、6 节）。模拟器真机点击（`WORKSTATION_RUN_SIM_TESTS=1`）与 GitLab 外部沙箱真实写入（`WORKSTATION_GITLAB_SANDBOX=1`）同样不在后台自动开启。

---

## 1. 离线自动化验收运行方式

### 1.1 默认快速等价模式（卡面 `verify`）

```bash
node test-e2e/m5/run-local-chaos.mjs
```

- 预期：退出码 `0`，最后一行输出 `M5_E2E_SUMMARY {"ok":true,...,"passed":10,"total":10}`。
- 覆盖内容：
  - **S1 多进程基础闭环**：Runner A/B 设备密钥 Ed25519 challenge 握手认证、异构 labels 注册入 `RunnerRegistry`、iOS 需求只放置到 Runner A（`allowLocalFallback:false`）、Runner 反向权限请求转成真实 `gates` 表 open gate、经一次性邀请 `#t=` 在 `web-remote` 做 HTTP `exchange` 换 `__Host-workstation_session` Cookie + CSRF、HTTP 审批 `resolve` 后回传 `session.respond` 使 Runner 执行写文件、证据 sha256 经 `sendArtifact` 落入 Control CAS 可读且未自动 merge。
  - **S2 断连与脑裂防双写**：TCP 混沌 `blackhole` 制造无 RST 网络分区 → 租约 TTL 真实到期后 Runner B 以更高 `fencingToken` 接管并执行任务 → Runner A 旧 token 写被 Control `assertWriteAllowed` 与本地 `RunnerFenceGuard` 双向拒绝（`STALE_GENERATION`）→ 同 `commandId` 重发 10 次 prompt，副作用计数与模型 turn 调用日志均严格为 1。审计中存在 `STALE_GENERATION` 拒绝且无旧 token 写成功记录。
  - **S3 失联隔离与恢复对账**：只对本脚本 spawn 记录的 Runner B 精确 PID 发 `SIGKILL`（绝不 `pkill`/`killall`）→ B 进入 `quarantined`、不再被 `placeRunner` 分配、in-flight attempt 标为 `interrupted_unknown` 且不自动重跑 → 以新 `runner_generation` 重启 B 并对账恢复 `online` 可重新调度。
  - **S4 大附件续传与跨机迁移**：≥4MB 低可压缩随机字节在第 5/16 块（约 31%）强制断连并中止 → 重连查询 `artifact_status` → 后续发送块 `offset` 均 `>=` 已确认区间末端（不重传已完成块）→ 整体 sha256 与 CAS 落盘一致；`WorkspaceBundle` 导出/导入 `treeHash` 完全一致（含未提交修改、中文文件名）；omp JSONL session 串行 handoff（源停写关句柄先于目标恢复，源旧 binding 写返回 `SESSION_MOVED`，目标恢复 JSONL 历史上下文）。
  - **SEC1–SEC6 安全负向**：
    1. DNS rebinding（`Host: attacker-rebind.example`、`Host: 127.0.0.1.evil.example`）100% 拒绝且无 session 建立；
    2. DPoP 盗 token（纯 cookie 401、跨 `htu` 重放 401、同一合法 proof 并发重放恰好 `[200, 401]`）；
    3. `authz_version` 收紧后 SSE ≤5s（实测毫秒级）断开且新 HTTP 401；
    4. 跨账号 BOLA 404 且响应体与不存在 id 逐字节一致、列表与事件流不泄露；
    5. `tailscaleMode=funnel` 或非 loopback `authMode=none` 子进程非零退出且端口未监听；
    6. `verifyAuditChain` 返回 `ok:true` 且审计 `detail_json` 中不含任何 session token / DPoP proof / invite secret 明文。

### 1.2 真实 60 秒黑障窗口模式（可选人工加跑）

```bash
node test-e2e/m5/run-local-chaos.mjs --slow-realtime
```

默认模式把租约 TTL 配短（2s）并用真实墙钟等待过期加速验证 60 秒网络分区等价逻辑；`--slow-realtime` 使用真实 60 秒 `blackhole` 窗口验证长时无 RST 分区恢复。验收要求默认离线脚本连续运行 3 次全部退出码 0（无 flake）。

---

## 2. 环境隔离检查清单（每次验收前后必查）

- [ ] 所有测试状态目录、工作区、artifact CAS 均位于 `os.tmpdir()` 下 `workstation-m5-e2e-*` 临时目录；结束后目录已清理。
- [ ] 脚本只 kill 本进程 `spawn` 记录的精确 PID（先 `SIGTERM`、宽限期后 `SIGKILL`），绝不使用 `pkill`、`killall`、`sudo`。
- [ ] 运行结束后执行只读检查确认无本测试遗留进程：

```bash
ps -eo pid=,args= | grep -E 'workstationd|workstation-runner|launch-control\.mjs|artifact-peer\.mjs' | grep -v grep
# 预期：无指向 workstation-m5-e2e-* 临时路径的进程残留
```

- [ ] 用户真实配置目录未被测试写入：`~/Library/Application Support/Tern` 配置文件 sha256 不变、`~/.workstation` 与 `~/.omp` 配置文件内容哈希与文件列表未新增（脚本已内置前后快照比对，配置文件哈希有任何变化立即非零退出；系统后台其它 App 自身的 socket/pid mtime 不计入配置变更）。
- [ ] 全程不访问公网、不发任何付费模型请求、不触碰 `WS_*` 以外模拟器、不自动 merge 任何 MR。

---

## 3. 人工跨两台物理机部署验收（保留人工执行：`not_run`）

### 前置确认

- [ ] 机器 M1（Control，例如你的 Mac）与机器 M2（Runner，另一台 Mac 或 Linux）已同步本仓库代码并执行：

```bash
pnpm install --frozen-lockfile
pnpm --filter @workstation/workstationd... --filter @workstation/workstation-runner... --filter @workstation/wb... run build
```

- [ ] 网络可达性：Runner 只需**出站**连接 Control（NAT 友好），Runner **不监听公网入站端口**。推荐走 Tailscale `serve` 或 `wss://` TLS 直连。
- [ ] **TLS 与暴露面纪律（fail-closed）**：
  - `publicOrigin` 非 loopback 时必须 `https://` 并配置原生 TLS（`tls` cert/key）或显式 `trustedProxyCidrs` 受信反代（默认 `[]` 谁也不信；服务端入口无条件剥离 `X-Forwarded-For`/`X-Forwarded-Host`/`X-Forwarded-Proto`/`Tailscale-User-*` 等头，绝不信任伪造转发头或 `User-Agent`）。
  - `tailscaleMode: "serve"` 仍要求 Workstation 自身 session/Passkey 认证（绝不信“反代在 loopback 即本机可信”），`publicOrigin` 必须 `https://`；`tailscaleMode: "funnel"` **硬拒绝**启动（`FUNNEL_FORBIDDEN`）。

### 3.1 启动 Control（M1）

- [ ] 通过显式配置或环境变量开启远程子系统（默认 `workstationd` 只监听本机 UDS，不监听任何非 UDS TCP 端口）：

```bash
export WORKSTATION_HOME="$HOME/.workstation-m5-qa"   # 使用隔离 home 做 QA，避免混用日常数据
WORKSTATION_REMOTE_WEB_ENABLED=1 node apps/workstationd/dist/main.js
```

- [ ] 预期 stderr 输出 `[workstationd] listening on .../d.sock`，`web-remote` 监听配置的 loopback 地址与端口。
- [ ] 负向自检：尝试配置 `tailscaleMode: "funnel"` 或非 loopback `authMode: "none"` 启动 → 预期进程立即非零退出且端口未监听（默认离线脚本 SEC5 已自动验证）。

### 3.2 一次性配对邀请与 Runner 接入（M1 → M2）

- [ ] 在 M1 本地 UDS 执行生成一次性邀请链接（默认 TTL ≤10 分钟）：

```bash
ws remote pair --scopes gate:read,gate:resolve,task:read --ttl 10m --socket "$WORKSTATION_HOME/d.sock" --json
```

- [ ] 预期 JSON 含 `inviteUrl`（形如 `https://<publicOrigin>/#t=<token>`）。明文 token 只出现在 URL fragment（不进 query / Referer / server access log / 审计 `detail_json`），数据库只存 `sha256`。
- [ ] 同一邀请在第二个设备重复兑换返回 401（一次性消费）；第 6 次密集无效兑换触发 429 burst 限流。

Runner 部署与 service 渲染（在 M2 上）：

- [ ] 先用 dry-run 审阅 service 文件（绝不默认加载真实系统服务）：

```bash
node scripts/install-runner.mjs --dry-run --platform linux --out /tmp/workstation-runner-service-review
# macOS 上额外验证：plutil -lint /tmp/workstation-runner-service-review/so.workstation.runner.plist
ws runner render-service --out /tmp/workstation-service-cli --platform linux --json
```

- [ ] 启动 Runner（`--enroll-token-file` 读取一次性 token 后立即删除文件，token 不留在 argv；私钥存于 `state-dir/keys` 权限 `0600`，目录权限 `0700`）：

```bash
node apps/workstation-runner/dist/main.js \
  --state-dir ~/.workstation-runner-qa \
  --control-url wss://<M1-control-host>/runner \
  --tls-ca-path /path/to/ca.pem \
  --enroll-token-file /path/to/one-time-enroll.token \
  --allowed-root /srv/workstation/projects \
  --label platforms=ios --label simctl=true \
  --drain-timeout-ms 30000
```

- [ ] 预期：`state-dir` 权限 `0700`、私钥 `.key.pem` 权限 `0600`；`RunnerRegistry` 与 `remote.runner.list` 出现该 Runner 为 `online`。
- [ ] 路径围栏负向：下发 `session.open` 指向 `--allowed-root` 之外或 symlink 逃逸目录 → 被拒并写本地 `audit.jsonl`（`reject_cwd`）。

---

## 4. 手机端远程审批验证（保留人工执行：`not_run`）

### 方式 A：手机浏览器（或 Tern 内嵌 Web 视图）

- [ ] 使用 `workstation remote pair --scopes gate:read,gate:resolve,task:read` 生成链接，通过 Tailscale 内网地址在手机上打开 `https://<host>/#t=<token>`。
- [ ] 打开后地址栏 `#t=...` **立即被 `history.replaceState` 抹除**（页面加载后查看地址栏与后续请求 Referer 均不含 token）；响应头含 `Referrer-Policy: no-referrer`。
- [ ] 页面显示“会话有效”，Cookie 为 `__Host-workstation_session`（含 `Secure; HttpOnly; Path=/; SameSite=Strict`、无 `Domain`）。
- [ ] 若链接过期或已被消费：页面显示明确中文提示“配对链接无效或已过期，请重新生成配对链接”，**不出现白屏**。
- [ ] 手机窄屏可用性：viewport 正确、按钮触控目标 ≥44px、单列卡片布局、暗色/浅色 `prefers-color-scheme` 自适应、顶部 SSE 角标显示“实时：已连接”（断网测试时变“实时：重连中”）。

### 方式 B：Tern 远程（`tern remote`）

- [ ] 在手机上通过 Tern 远程会话入口连接同一 Control，核对远程 session 事件流与本地一致（`remote.sync.subscribe` 按 `account_id` + `remote_object_grants` 过滤，绝不把全库事件无差别广播给远程订阅者）。

### 审批与任务操作核对

- [ ] 默认 scopes（只读三件套 `gate:read, task:read, evidence:read`）会话点击审批返回 `403`（符合最小权限默认）。
- [ ] 显式授予 `gate:resolve` 的链接打开后：低风险 gate 可一键批准/拒绝；提交中按钮禁用防双击。
- [ ] 高风险 gate（`riskClass: "high"`）出现二次确认区，备注为空时确认按钮禁用；未具备 `gate:resolve:high` scope 或未完成近 5min Passkey UV step-up 时服务端返回 `403`。
- [ ] 在另一台设备先把同一 gate 处理后，本端再点审批：收到 `409 GATE_ALREADY_RESOLVED`，提示“已被其他端处理”并自动刷新为最新状态。
- [ ] 任务详情页能查看验证证据截图（同源 URL / `data:image` 才渲染 `<img>`，外部追踪 URL 不渲染为图片）与文本日志；新建任务表单可提交且只接受服务端 `allowedProjectRefs` 内的项目引用（越界引用或预算超 `serverBudgetCeiling` 被拒绝或夹紧并记录 `clamped` 字段）。

---

## 5. 可选付费真实模型验收（保留人工执行：`not_run`，后台绝不代开）

> 本次实现全程未执行付费模型调用。以下步骤只供用户在交互式终端亲自执行。

- [ ] 确认当前不在任何 CI/后台自动代理上下文中，准备好专用测试仓库副本（非生产仓库），无自动 merge 权限。
- [ ] 运行脚本化 dry-run 预算守卫自检（零模型调用）：

```bash
node test-e2e/m5/run-live-model.mjs
# 预期输出 status: "not_run"（未设 WORKSTATION_RUN_LIVE_MODEL_TESTS=1 时直接跳过）
```

- [ ] 人工显式授权并指定硬成本上限（`--max-cost-usd` 必须在 `(0, 5]` 区间，否则脚本直接拒绝退出码 `2`）：

```bash
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m5/run-live-model.mjs --max-cost-usd 3
```

- [ ] **硬预算熔断规则（`costGuard`）**：
  - 单任务预算上限 = `min(请求预算, 2 USD)`；总测试硬上限 = `min(--max-cost-usd, 5 USD)`；总墙钟超时 **20 分钟**。
  - 一旦任一项超限（经 `auth-gateway` 或 `omp` usage 统计核对），立即触发 `interrupt` 并终止测试进程，不允许继续空跑。
  - 模型凭证只通过 `auth-gateway` 的 `credentialProvider` 在上游侧注入；Runner `models.yml` 使用 `{env:VAR_NAME}` 引用环境变量且文件权限 `0600`，绝不明文落盘长期 API Key，也不修改用户真实 `~/.omp/agent/models.yml`。

---

## 6. 网页 Review / 审批体验与审计核对表

### Review / 审批核对

- [ ] native Review（`native-diff` 窗格 / 变更审阅）中文件 diff、行内批注与真实改动文件一致；审批 gate 的 `title`、`summary`、`riskClass` 与 `gates` 表一致。
- [ ] 审批通过后 `gates.status = 'resolved'`，`resolution_json` 内 `actorPrincipalId` 等于配对创建的 `principalId`（非本机伪造 principal）。

### 审计字段与哈希链核对 SQL

```sql
SELECT id, ts, actor_principal_id, actor_account_id, auth_method, risk_class, action, outcome, prev_hash, entry_hash
FROM remote_audit_log ORDER BY id DESC LIMIT 20;
```

- [ ] 关键动作均存在：`remote.invite.create`（low）、`gate.resolve`（按风险 low/medium/high）、`remote.device.revoke`（high）、`remote.runner.quarantine`（high）、`fence.write_denied`（high，`STALE_GENERATION`）、`dpop_rejected`（high，401）。
- [ ] `risk_class='high'` 的变更审计与业务写同事务提交（审计写失败则业务不执行，`runAuditedMutation` fail-closed）。
- [ ] 调用 `verifyAuditChain(db)` 返回 `{ ok: true }`；篡改任意一行 `detail_json` 或 `id` 后 `verifyAuditChain` 报 `ok:false` 并给出 `brokenAtId`。
- [ ] 全表 `detail_json` 检索确认不含任何 `workstation-gw-` token、session cookie 明文、`DPoP` JWT 字符串或邀请 `#t=` 明文。

---

## 7. 常见故障排查

| 症状 | 可能原因 | 处理方法 |
| --- | --- | --- |
| Runner 握手报 `AUDIENCE_MISMATCH` / `iat` 越窗 401 | 两台机器时钟漂移超过 30s，或把用户 Web token 当 Runner token 用 | 对齐 NTP 时钟（误差 <5s）；Runner 只用自己的 Ed25519 设备私钥签名 `audience='runner:<runnerId>'`，禁止复用用户 token |
| 浏览器打不开链接提示无效/已过期 | `#t=` 邀请已被消费、超过 10min TTL 或超过 5 次错误尝试 | 重新执行 `workstation remote pair` 生成新一次性链接 |
| 页面 403 `ORIGIN_FORBIDDEN` 或 400 `HOST_NOT_ALLOWED` | 通过未在白名单的域名/IP 访问，或反代改了 `Host` | 用 `publicOrigin` 对应精确 host:port 访问；不要把任意内网 IP 加到访问 URL 里 |
| WSS 连接立即断开 401/4001 | 一次性 `ws-ticket` 已被消费（30s 单次有效）、DPoP 缺失或 session 被撤销 | 重新经 `POST /api/v1/security/ws-ticket` 带有效 DPoP proof 铸票；检查 `remote_sessions.revoked_at` |
| 证书校验失败 / `CONTROL_PIN_MISMATCH` | 自签 CA 未配置或 Control 证书指纹变更 | 用 `--tls-ca-path` 指定受信 CA；确认非中间人替换证书后再清理 `state-dir/control-pin.json` 重新 pin |
| Runner drain 卡住不退出 | 在跑 turn 超过 `drainTimeoutMs` 仍未 settle | Runner 会在超时后主动 `interrupt` 在跑 turn 再以退出码 0 退出；检查本地 driver 是否响应 interrupt |
| macOS 模拟器/截图失败 | TCC 辅助功能 / 屏幕录制权限未授予 Runner 终端进程 | 在“系统设置 → 隐私与安全性”中给运行 Runner 的宿主应用授予权限（仅限手动测试开启 `WORKSTATION_RUN_SIM_TESTS=1` 时） |
| Tailscale Serve 下返回 401 | 预期行为：Serve 到 loopback 不免除 Workstation 自身会话认证 | 正常走邀请码 / Passkey 配对；切勿关闭认证或使用 funnel |
