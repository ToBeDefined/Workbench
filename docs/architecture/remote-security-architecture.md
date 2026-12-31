# 远程控制安全架构定稿（安全第一 · C1–C12 防线体系）

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **版本**：v1.0 定稿（2026-12-28）
> **地位**：Workstation 所有远程/跨机/非 UDS 网络暴露能力的**最高优先级安全规范**。当任何功能需求、性能优化或“方便调试”与本规范冲突时，**安全规范优先**；修改本规范中的冻结数值/常量必须走契约评审并同步 `docs/plan/contracts/interface-freeze.md` §13 与对应任务卡。
> **证据与背景**：[`../research/remote-security-and-control-research.md`](../research/remote-security-and-control-research.md)（RFC/NIST 原文、6 个真实 CVE/GHSA 案例、Paseo/T3 Code/Tern 源码核查、既有方案 14 项差距 G1–G14）。
> **落地契约**：[`../plan/contracts/interface-freeze.md`](../plan/contracts/interface-freeze.md) §13（冻结常量/SQL/签名）、[`../plan/runbooks/remote-security-operations.md`](../plan/runbooks/remote-security-operations.md)（部署、轮换、泄露应急与离线审计校验 Runbook）。
> **实施任务与数据底座**：M5 远程安全任务群（`M5-SEC-01`/`02`/`03`、`M5-RAT-01`、`M5-WAP-01`、`M5-PRO-01`、`M5-XFR-01/03`、`M5-RUN-03`、`M5-DMN-01`、`M5-E2E-01`）与 `M2-WEB-01`（本机 TCP Web 同源防线）；预置并通过实测的 `packages/storage/migrations/005_remote.sql`（11 张表）。当前全量 Backlog 为 **154 个任务、355 WU**（`S/M/L = 9/117/28`），全局关键路径 **53 WU（18 任务）**。

---

## 1. 设计目标、保护资产与信任边界

### 1.1 核心目标（按优先级排序）

1. **未认证者零能力**：没有通过有效认证（一次性邀请码 / WebAuthn Passkey UV / Ed25519 challenge）建立有效 session 的请求，除了静态登录页与 `session/exchange` 邀请兑换外，**不能读取任何任务元数据、不能触发任何副作用、不能升级 WSS、不能订阅事件**。
2. **已认证不等于全权**：默认远程 session 只有只读三件套（看 gate、看 task、看 evidence）；审批、发任务、steer/interrupt、授权、管 Runner 逐项显式 scope 控制，高危动作叠加 **≤5 分钟 Passkey step-up**。
3. **凭证偷走也用不了**：DPoP 把 session/token 绑在客户端私钥上；WSS 用 ≤30s 一次性 ticket；私钥不出本机（0600 文件或 Keychain）；不上 URL query、不进日志审计明文、不做跨服务 token passthrough。
4. **一台设备/账号失陷不横向扩散**：`account_id` 隔离不同人/租户的对象可见性；设备独立 `principal_id` 与独立密钥对；撤销任一设备或吊销 principal 在 **≤5 秒**内断开所有活跃 SSE/WSS 并拒绝新请求；Runner 只认 `aud='runner:<id>'` 凭证，即使 Control 用户 token 泄露也不能冒充 Runner 或直接命令 Runner 执行白名单外动作。
5. **Agent 执行环境不被远程“配置投毒”**：远程连接永远不能改可执行文件路径（`cliPath`）、不能注册任意 stdio 命令、不能跑任意 shell API、不能关掉本机 PolicyEngine；git 操作默认关闭 hooks 与 `ext::` 协议，子进程默认剥离 `SSH_AUTH_SOCK`。
6. **安全防线自身不成为性能/稳定性短板**：所有 TTL/清理/鉴权查询走预置索引（`EXPLAIN` 零 `SCAN`）；审计哈希链单写事务毫秒级完成；过期凭证清理分批小事务（每批 ≤1000 行、单轮 ≤50 批），绝不卡主线程。

### 1.2 保护资产（Assets）

| 编号 | 资产 | 泄露/被篡改后果 |
|---|---|---|
| A1 | 源代码、未提交 diff、多仓工作区（`FutuClient1..N` 目录池等） | 商业机密外泄、代码被植入后门 |
| A2 | 本机与 Runner 的命令执行权（Agent 子进程、JobRunner、模拟器控制） | 等价于宿主机 RCE，横向控制开发环境 |
| A3 | 上游模型 API Key、GitLab token、证书与签名密钥、设备 Ed25519 私钥 | 盗刷模型额度、冒名提交 MR/读私有仓、冒充设备 |
| A4 | SSH Agent 签名能力与 git 凭证 | 冒用开发者身份 push/登录生产服务器 |
| A5 | 会话凭证（session token、CSRF secret、邀请码 secret、`ws_tickets`、DPoP 私钥） | 会话劫持、越权审批、持久化后门 |
| A6 | 审批决策与 Gate 状态、任务状态机、fencing token 与租约 | 恶意批准危险操作、绕过质量门、脑裂双写 |
| A7 | 任务证据（截图、录屏、日志、xcresult、性能数据） | 截图常含内部业务数据/账号信息/测试环境地址，泄露敏感 |
| A8 | 安全审计记录与归属账本（`remote_audit_log`、`remote_resource_owners`） | 攻击后无痕、责任无法追溯、归属被篡改 |

### 1.3 信任边界（TB）

```
┌──────────────────────────────────────────────────────────────────────────┐
│ 不可信来源区（一律零隐式信任，NIST SP 800-207）                              │
│  TB-1 公网/恶意网页（攻击者域名、Origin: null、sandbox iframe、DNS rebinding）│
│  TB-2 tailnet 内其他节点 / LAN 同网段设备（含 relayed DERP 对端、tagged 节点）│
│  TB-3 本机其他普通进程 / 同机其他登录用户（能连 127.0.0.1 随机端口）          │
└───────────────┬──────────────────────────────────────────────────────────┘
                │ 必须经过 PEP（C1 暴露检查 → C2 Host/Origin/CSRF/限流 → C3/C4 认证）
                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ Control PEP 边界（packages/web-remote、WSS server、ControlRouter）          │
│  · UDS `uds-owner` 通道：0700 目录 + 0600 socket + 对端进程归属本机 owner，    │
│    显式标记 channelKind='uds-owner'（绝不靠“IP==127.0.0.1”推断）             │
│  · 远程已认证连接：绑定 session_id + principal_id + account_id + scopes     │
│    + cnf_jkt + authz_version + last_step_up_at（每请求复查，不信内存旧快照） │
└───────────────┬──────────────────────────────────────────────────────────┘
                │ 通过 C5（Scope/ABAC/BOLA/step-up）+ C6（方法白名单）后调用 Domain Ports
                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ 领域与本地资源边界（workstationd 内部可信计算基 TCB）                          │
│  GateService / TaskQuery / PolicyEngine / WorkflowExecutor / LeaseCoordinator│
│  CAS Artifacts / SQLite（单写者 BEGIN IMMEDIATE） / AuditLogger（C10 哈希链）│
└───────────────┬──────────────────────────────────────────────────────────┘
                │ 跨机边界 TB-4（Control ↔ Runner 双向零信任，见 §6 C7）
                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ Runner 本地独立安全边界（workstation-runner 不完全信任 Control！）             │
│  校验 aud='runner:<id>' → RUNNER_ALLOWED_METHODS → 本地 PolicyEngine       │
│  → allowedProjectRoots realpath 围栏 → 剥离 SSH_AUTH_SOCK env 与 git hooks │
│  → auth-gateway（C8）把模型上游真 key 锁在 Runner 本地网关                  │
└──────────────────────────────────────────────────────────────────────────┘
```

**TB 关键公理**：
- **TB-1/TB-2/TB-3 对 TCP 来说是同等的**：来自 `127.0.0.1` 的 TCP 连接可能是主人浏览器，也可能是恶意网页 DNS rebinding 或本机被攻陷的低权限进程。因此 `127.0.0.1` TCP **一律要 token/session 认证、一律做 Host/Origin/CSRF 检查、一律不豁免失败限流**。
- **UDS 与 TCP 严格区分**：本机“免重复登录”的 owner 体验只给 **0700 目录内 0600 Unix domain socket**（操作系统内核文件权限背书 + 可选 `SO_PEERCRED`/`getpeereid` 对端 UID 校验），由 server 连接上下文显式打 `channelKind: 'uds-owner'` 标记；该标记**永不序列化进 RPC body、永不跨网络转发**。
- **反代/Tailscale Serve 不降低边界等级**：经过反代转发到 loopback 的流量依然是 TB-1/TB-2 远程流量（OpenClaw #50630 教训）。

---

## 2. 漏洞边界声明（什么算安全漏洞，什么属于已知设计边界 — C12 治理基线）

参考 T3 Code `SECURITY.md` 的清晰写法。评审安全报告、写安全测试断言、做渗透自测时统一按本表 triage：

| 场景描述 | 是否算 Workstation 安全漏洞 | 理由 / 处置 SLA |
|---|---|---|
| 无有效 session 或邀请码，通过 HTTP/WSS 调通任意 mutation（resolve gate / create task / grant scopes） | **是 · P0 严重漏洞** | 未认证 RCE/越权入口，立即热修并吊销相关凭证 |
| 伪造 `Host`（如 `evil.com` 或后缀欺骗）通过 Host 校验，或利用 DNS rebinding 以恶意 origin 调用本机 `web-server`/`web-remote` API | **是 · P0/P1** | 突破 TB-1 浏览器边界（C2） |
| 攻击者拿到受害者的 DPoP proof 或 session token（不含私钥），改请求 method/URL 或直接纯 cookie 重放成功 | **是 · P0/P1** | DPoP 绑定失效（C4）或 session 配置错误 |
| 同一 `ws_ticket` 使用两次成功，或同一邀请码并发兑换产生 2 个有效 session | **是 · P0/P1** | 原子单次消费失效（C3/C4） |
| 账号 B（不同 `account_id`）用合法 `task:read`/`gate:read` 读到或审批了账号 A 的任务/gate/evidence（包括通过 SSE 收到他账号事件） | **是 · P1 高危漏洞** | BOLA 跨租户泄露（C5） |
| 普通 session 通过多传 JSON 字段（`scopes`/`role`/`actorPrincipalId`/`cliPath`）成功提权或改变他人身份 | **是 · P1** | BOPLA `.strict()` 失效（C5） |
| 远程连接（非 `uds-owner`）调用 `REMOTE_ALLOWED_METHODS` 之外的方法成功（如执行 shell、改配置路径、`pool.import`） | **是 · P1** | 方法面 default-deny 失效（C6） |
| Runner 执行了 `aud='workstation-control'` 用户 token 签发的指令、执行 `RUNNER_ALLOWED_METHODS` 之外的方法、或把文件/cwd 落到 `allowedProjectRoots` realpath 之外 | **是 · P1** | Runner 双向零信任边界被破（C7） |
| Runner 代执行的 git 命令触发了仓库 `.git/hooks` 或 `ext::` 命令执行，或 Agent 子进程拿到 `SSH_AUTH_SOCK` | **是 · P1** | 恶意仓库/提示注入升级为宿主 RCE（C7） |
| 客户端在模型请求或 RPC body 传 `baseUrl`/`x-base-url` 导致 auth-gateway 把真上游 API Key 发往非配置 origin | **是 · P0/P1** | 凭证劫持（C8） |
| 非白名单用户提供的 URL 经 `safeOutboundFetch` 访问到 `169.254.169.254` 或内网 IP（含进制混淆、IPv4-mapped IPv6、DNS TOCTOU、302 跳转） | **是 · P1** | SSRF 防线失效（C9） |
| 修改或删除 `remote_audit_log` 中间任意一行/改变行序后，`verifyAuditChain`（从链首或有效锚点校验）仍返回 `ok: true` | **是 · P2/P1** | 审计防篡改机制失效（C10） |
| 审计 `detail_json` 或错误响应中明文出现 session token 原文、邀请码原文、DPoP proof 原文、私钥 PEM 或上游 API Key | **是 · P1/P2** | 凭证二次泄露（C10/C8） |
| **已知边界 1**：持有本机 0700 目录内 0600 `uds-owner` socket 读写权限的**同机同 UID 本机进程**，可以直接以本机 owner 身份控制工作台 | 非漏洞（部署前提） | 同 UID 本机进程在本机威胁模型中已能读用户文件/内存；依赖 OS 账号隔离保护 `~/.workstation` 目录权限。若跨 UID 能读写该 socket 才算漏洞（C1） |
| **已知边界 2**：被授予 `task:submit` scope 的 principal 提交一个正常任务后，Agent 在**隔离工作区与既定 Policy 范围**内写代码、跑构建测试 | 非漏洞（设计能力） | 这是工作台的核心功能。但如果该任务无需任何审批就能执行 PolicyEngine 判定为 A4/高危禁做的动作，则属于 Policy 绕过漏洞 |
| **已知边界 3**：攻击者向 Agent 处理的 GitLab issue、代码注释或网页里写入 Prompt Injection 文本，该文本**进入了模型上下文** | 非漏洞（LLM 已知物理属性） | 间接注入文本进入上下文不可避免（OWASP LLM01）；**真正的漏洞是**后续注入成功驱动了**未经策略/审批放行的高危副作用**（越权工具调用、跨工作区写文件、绕过 A0–A4 Gate、外泄密钥到非白名单 host）——这些后果属于漏洞（C5/C7/C8/C9） |
| **已知边界 4**：同步 passkey（iCloud/Google 同步）私钥理论上随平台云账号同步；我们不宣称硬件级不可导出（AAL3） | 非漏洞（明示安全等级） | 定位为 NIST AAL2 级抗钓鱼认证；要求 AAL3 的用户可在安全密钥硬件上注册不可导出凭证（C3/C12） |
| **已知边界 5**：Tailnet 内另一台已加入 tailnet 的设备在 TCP 层能“连上”`serve` 暴露的端口（拿到 401/403 或登录页 HTML） | 非漏洞（网络可达性） | Tailscale 提供网络层可达与加密，不提供应用层授权；只要其无法越过应用层认证读取任何非公开数据即符合设计（C1/C3） |

---

## 3. STRIDE 与 12 条攻击树场景 → 控制映射

### 3.1 STRIDE 总览

| STRIDE 类别 | 在 Workstation 远程场景的典型表现 | 主防线 |
|---|---|---|
| **S** Spoofing 身份冒充 | 伪造设备指纹、偷 cookie、伪造 Tailscale 身份头、跨 role 重放 challenge | C2、C3、C4、C7 |
| **T** Tampering 篡改 | 改 gate 审批参数/幂等键、改审计行、恶意 bundle 覆盖文件、git hook 投毒 | C5、C7、C8、C10 |
| **R** Repudiation 抵赖 | 远程审批后否认操作、删掉审计痕迹、多人共用一个设备 principal 无法区分 | C3（独立 principal）、C5（actor 取自 session）、C10（哈希链+锚点） |
| **I** Information Disclosure 信息泄露 | BOLA 看他人任务/截图、静态 token 进 URL 日志、auth-gateway key 回显、SSRF 读元数据、错误响应泄露内部路径 | C2、C4、C5、C8、C9、C11 |
| **D** Denial of Service 拒绝服务 | 爆破邀请码、未认证连接占满句柄、慢 SSE 消费拖垮广播、tar bomb 撑爆磁盘、大包/高频帧卡主线程 | C2（限流/超时/预算）、C8（上传/解压配额）、C11（分批清理防长事务） |
| **E** Elevation of Privilege 权限提升 | `grantScopes` 自我提权、配置写 `cliPath` RCE、普通 gate scope 批高危 gate、用户 token 在 Runner 上用 | C3、C5、C6、C7 |

### 3.2 12 条攻击树与阻断点（验收测试直接对照）

| 攻击编号与名称 | 攻击链步骤 | 被哪一层拦下（必须断点） | 验证任务 |
|---|---|---|---|
| **AT-01 恶意网页 DNS Rebinding 打本机审批端口** | 用户浏览 `evil.example` → DNS TTL 到期重绑定到 `127.0.0.1` → 浏览器带 `Host: evil.example`（或重绑定域名）发 `fetch('http://evil.example:PORT/api/v1/...')` | **C2 Host 精确含端口白名单**：`Host` 不匹配直接 400/403 关闭，不进路由；即使 Host 碰巧匹配也无 cookie/CSRF，且 `Origin` 不匹配 403；**User-Agent 不参与判定** | `M2-WEB-01`、`M5-WAP-01`、`M5-E2E-01` |
| **AT-02 跨站表单 / 点击劫持诱导主人点批准** | 恶意站用 `text/plain` form 或隐藏 iframe 加载审批页骗点击 | **C2**：`Origin` 精确匹配（拒 `null`）+ `X-CSRF-Token` + 强制 `Content-Type: application/json`（跨站简单请求无法伪造）+ CSP `frame-ancestors 'none'` + `X-Frame-Options: DENY` + `SameSite=Strict` `__Host-` cookie | `M5-WAP-01` |
| **AT-03 聊天群泄露邀请链接后的抢兑与爆破** | 攻击者从截图/转发拿到 `#t=...` 链接：① 趁主人未用时先兑；② 没拿到完整 token 时在线猜 token | **C3**：token 32B（256bit）不可猜；每 token `max_attempts=5` + IP `exchange` 10/min burst 5 且连续失败 5 次封 15min（loopback TCP 同样封）；**统一 `INVITE_INVALID_OR_EXPIRED` 与 dummy sha256 防枚举**；TTL ≤10min 过期即废。补救：本机 owner 在兑换前可 `revoke`；已兑后主人手机会看到自己设备列表新增会话，可一键撤销（≤5s 生效） | `M5-SEC-01`、`M5-RAT-01`、`M5-WAP-01` |
| **AT-04 偷到 session cookie / access token 后异地重放** | 攻击者从恶意浏览器扩展/代理日志拿到 session token，拿到自己机器上发请求 | **C4**：若 session 绑定 `cnf_jkt`（生产默认要求绑定），请求必须同时携带有效 DPoP proof：`ath` 匹配 token、`jkt` 匹配 `cnf_jkt`、私钥签名有效、且 `jti` 未在 `dpop_replay_proofs` 出现过；无 proof 或错 key → **401，绝不回退纯 cookie 放行** | `M5-SEC-03`、`M5-WAP-01`、`M5-E2E-01` |
| **AT-05 伪造无效签名抢先把合法用户的 `jti` 写进重放表（Pre-burn DoS）** | 攻击者观察到/猜到合法用户将用的 `jti`，用垃圾私钥签一个同 `jti` proof 提前发给服务器 | **C4**：严格**先跑完 12 条全部密码学与 claim 检查，通过后才 INSERT `dpop_replay_proofs`**；无效签名在写表前就抛错，合法 proof 随后正常落库通过 | `M5-SEC-03` |
| **AT-06 低权限 session 调 `grantScopes` 给自己授管理员 / 给自己偷偷绑永久 Passkey 后门** | 拿到一个只读或被部分提权的 session 后：① 调 `remote.principal.grantScopes` 把 `admin:pair` 给自己；② 调 WebAuthn register 绑自己的硬件 key | **C5**：`grantScopes` 需 `admin:pair` + step-up + `targetScopes ⊆ callerScopes` + **禁止 `targetPrincipalId === actorPrincipalId`**；`webauthn/register/*` 对远程请求强制要求近 5min Passkey UV 或本机 owner 批准；`.strict()` 拒 schema 外字段 | `M5-SEC-02`、`M5-WAP-01`、`M5-DMN-01` |
| **AT-07 队友账号（或失陷低权账号）遍历 taskId 看别人家代码截图 / 批别人的 gate** | 知道或猜到 `taskId`/`gateId`（UUID 或序号），用自己有 `task:read`/`gate:resolve` 的 session 直接请求 `/api/v1/tasks/<别人的id>/evidence` | **C5 BOLA**：先查 `remote_resource_owners.owner_account_id === session.accountId` 或有效 `remote_object_grants`；不通过统一返回与“不存在”完全一致的 **404**（防枚举）；列表 SQL 层 `WHERE` 过滤；SSE/订阅流按账号过滤 | `M5-WAP-01`、`M5-DMN-01`、`M5-E2E-01` |
| **AT-08 远程调内部管理方法改配置 / 跑 shell / 改 `cliPath` 注入命令** | 远程客户端通过 WSS `cmd` 帧发 `{ method: "config.apply", body: { cliPath: "touch /tmp/pwn; ..." } }` 或 `terminal.exec` | **C6**：远程 `cmd` 分发前强制 `isRemoteMethodAllowed(method)` → 不在 9 个 `remote.*` 白名单内直接 `METHOD_NOT_ALLOWED_FOR_REMOTE`，**根本不进入 `ControlRouter` 分发**；`REMOTE_FORBIDDEN_METHOD_PATTERNS` 再兜一层并告警 | `M5-SEC-02`、`M5-DMN-01` |
| **AT-09 偷来的用户 Web token 被拿去驱动远端 Runner / 失陷 Control 命令 Runner 删工作区外文件** | ① 攻击者拿用户 `aud='workstation-control'` token 连 Runner 端口；② 攻击者拿下 Control 后向 Runner 下发 `session.open` cwd=`~/.ssh` 或 git hook 命令 | **C7**：① Runner 只接受 `aud === 'runner:'+ownRunnerId` 且角色为 runner 的凭证 → 拒；② Runner 本地 `RUNNER_ALLOWED_METHODS`（6 个 `session.*`）+ 本地 PolicyEngine（不可被远端关闭）+ `realpath` 必须在本地预登记 `allowedProjectRoots` 内（解 symlink 后判定）→ 越界即拒并审计；git 强制 `-c core.hooksPath=/dev/null` | `M5-RUN-03` |
| **AT-10 恶意仓库投毒 `.git/hooks` 或 ssh-agent 借用在 Runner 上偷签名** | Runner 拉取攻击者提交到 MR 分支的恶意 `.git/hooks/post-checkout`（或经由可写 git 目录植入 hook）并在 checkout/push 时执行；恶意构建脚本尝试通过 `SSH_AUTH_SOCK` 用主人私钥签名登录生产机 | **C7**：git 宿主 argv 固定含 `-c core.hooksPath=/dev/null -c protocol.ext.allow=never -c protocol.file.allow=user` + `GIT_TERMINAL_PROMPT=0`；spawn 子进程 env 白名单剔除 `SSH_AUTH_SOCK`/`SSH_AGENT_PID` | `M5-RUN-03` |
| **AT-11 让 auth-gateway 把真 API Key 发到攻击者服务器 / 响应回显偷 key** | ① Agent 发模型请求时在 header 带 `x-base-url: https://evil.example` 或 path 写 `//evil.example/v1/messages`；② 上游错误把请求头里的 key 原样回显在 4xx body 里 | **C8**：`upstreamBaseUrl` 只来自 Runner 本地受信配置，body/header `baseUrl` 参数忽略或 400；origin 精确白名单 + 固定路径前缀（拒 `//` 与绝对 URL）+ `redirect: 'manual'` 拒跨 origin 跳转；入站 `Authorization`/`x-api-key`/`cookie` 先剥后换；响应流中真 key 子串替换 `[REDACTED]` | `M5-XFR-03` |
| **AT-12 SSRF 打云元数据 / 内网 Redis 与审计日志删改灭迹** | ① 某接受 URL 的远程接口传 `http://0x7f000001/` 或 `http://[::ffff:127.0.0.1]/` 或公网 URL 302 跳到 `http://169.254.169.254/`；② 攻击者得手后直接 SQL `DELETE FROM remote_audit_log` | **C9**：`new URL` 规范化 + `net.BlockList` + DNS 全记录校验 + `createPinnedLookup` 固定建连 IP + 每跳 redirect 复检（≤3 跳）→ 全拒；**C10**：审计链含显式 `id` 与 `prev_hash` 的 SHA-256 链，删行造成 `id` 缺口、改行造成 `entry_hash` 不符，`verifyAuditChain` 与 Runbook 离线脚本立即检出；`riskClass:'high'` 审计写失败直接拒绝业务执行 | `M5-SEC-03`、`M5-RAT-01` |

---

## 4. 四层身份与信任模型（Account ≠ Principal ≠ Credential ≠ Session）

### 4.1 概念与关系

```
Account (account_id，人/租户边界)
  ├── 主人的 Mac      → Principal P1 (kind='device', account_id=A_owner, 独立 Ed25519 公钥, cnf_jkt 或设备签名)
  │     ├── Session S1 (auth_method='device-challenge' 或 'webauthn', scopes=['gate:read','task:read',...], authz_version=3)
  │     └── 凭证：WebAuthn credential C1 (Passkey) / 设备 Ed25519 私钥（存本机 0600/Keychain）
  ├── 主人的 iPhone   → Principal P2 (kind='device', account_id=A_owner, 另一把独立密钥对，与 P1 不同)
  │     └── Session S2 (绑定 S2 自己的 cnf_jkt / cookie + CSRF secret)
  └── 队友（若显式邀请协作）→ Account A_teammate (不同 account_id！默认看不到 A_owner 的任何 task/gate)
        └── Principal P3 (kind='human', account_id=A_teammate) —— 只能看 remote_object_grants 显式授给他的单对象

Runner (独立机器/进程身份)
  └── Principal R1 (kind='runner', account_id=A_runner_service，public_key_fingerprint 唯一)
        └── Runner 凭证 audience 固定为 'runner:' + R1.id（与用户 Web session 完全分离）
```

### 4.2 四条铁律

1. **`account_id` 决定“看哪些数据”（BOLA 边界），`principal_id` 决定“哪台设备/哪个身份在操作”（审计与授权边界）**：
   - 主人的 Mac 和主人的 iPhone 是不同 `principal_id`，但**相同 `account_id`**——所以主人在手机上能看到 Mac 上跑的任务，不需要每台设备之间再做对象授权。
   - 新配对设备默认如何获得与主人相同的 `account_id`？两种受控途径：① **本机 owner 显式签发的主人设备邀请**：由已认证的 `local-owner` 会话或已有主设备（持有 `admin:pair` 且完成 step-up）创建 `pairing_invites`，写入 `account_id = 创建者所属主人 account_id`；② 远程独立注册的新人类会话若不属于已有主人账号（例如未来多租户自助注册），分配新的独立 `account_id`，**默认看不到主人的任何资源**。
   - 首版 M5 单用户多设备场景下，`pairing_invites.account_id` 在 `remote.invite.create`（本机 `local-owner` 或带 `admin:pair` 会话）创建邀请时就确定写入，**兑换时 `pairing_invites.account_id` 原样写入新 principal/session 的 `account_id`**，绝不从客户端 body 读取。
2. **权限只存语义 `scopes_json`，不存 role 名**（Paseo `permissions.md` 铁律）：任何授权判断都是集合包含判断（`hasScope(session.scopes, spec.requiredScope)` 或细粒度展开后的集合包含），代码里**禁止 `if (role === 'admin')`**。preset 只在签发邀请/session 时展开一次；以后版本新增 scope **绝不回填到存量 session**。
3. **Credential 可多个、可独立吊销，Principal 是吊销单元**：`webauthn_credentials.revoked_at`、`principals.revoked_at` 分层生效。吊销某把 Passkey 只吊销该凭证；撤销某台设备（`remote.device.revoke`）设 `principals.revoked_at` 并把 `revocation_epoch + 1`、`authz_version + 1`，其下所有 session 立即失效。
4. **Runner principal 与用户 principal 永不合用**：`remote_sessions` 供用户/设备交互会话使用；Runner 用长期设备密钥 challenge（`audience='runner:'+runnerId`）在 WSS 握手中认证，Runner 不持有用户的 `remote_sessions` cookie，也不能调用 `REMOTE_ALLOWED_METHODS` 中的用户管理 RPC。

---

## 5. C1–C12 安全控制详细规范

以下 C1–C12 编号是全局唯一控制编号，在调研篇、本专篇、冻结契约 §13、Runbook 与 HTML 第 11 张流程图 `remote-security-defense` 中保持一致。

### C1 · Fail-closed 暴露面与监听门禁

**唯一入口函数**（`M5-WAP-01` 在 `packages/web-remote/src/server.ts` 导出，`M5-DMN-01` 在组合根启动与 reload 时同样调用）：

```ts
export function assertSecureRemoteExposure(config: {
  bindHost: string;
  unixSocketPath?: string;
  tls?: unknown;
  publicOrigin?: string;
  authMode: string;                 // 'pair-invite' | 'webauthn' | 'device-challenge' | ... | 'none'
  tailscaleMode?: 'off' | 'serve' | 'funnel';
}): void; // 不合规直接 throw，进程拒绝启动或拒绝 reload（保持旧监听配置不变并告警）
```

**判定真值表（自上而下短路判定，无分散特判）**：

| 条件 | 结果 | 错误码 |
|---|---|---|
| `tailscaleMode === 'funnel'` | **一律拒绝**（即使 UDS / loopback / TLS 都配了也拒——公网 Funnel 不是 Workstation 支持形态） | `FUNNEL_FORBIDDEN` |
| `unixSocketPath` 非空（走 UDS） | 允许无 token（`authMode: 'local-owner'`），由外层强制保证父目录 0700、socket 文件 0600；若父目录权限宽于 0700 启动时 chmod 收紧并告警 | — |
| `unixSocketPath` 为空（走 TCP）且 `authMode === 'none'` | **一律拒绝**（loopback TCP 也不允许 `none`！） | `INSECURE_EXPOSURE_REFUSED` |
| `tailscaleMode === 'serve'` | 要求 `publicOrigin` 以 `https://` 开头且仍走自身认证（`authMode` 非 `'none'` 已在上条保证）；Serve 模式永不豁免 session 校验 | `INSECURE_EXPOSURE_REFUSED` |
| `bindHost` 非 loopback（非 `127.0.0.1`/`::1`/`localhost`）或 `publicOrigin` host 非 loopback | 必须满足：配置了 `tls`（`node:https` 直终结，`minVersion: 'TLSv1.3'`）**或**（`trustedProxyCidrs` 非空且 `publicOrigin` 为 `https://`）；且 `publicOrigin` 必须 `https://`（`allowInsecureLoopbackCookie === true` 仅对纯 loopback 例外） | `TLS_REQUIRED_FOR_REMOTE` |
| 以上全部通过 | 返回 void，允许监听 | — |

- **默认值**：`web-remote` 默认**不启动**（`remote.enabled: false` 或 `WORKSTATION_REMOTE_WEB_ENABLED=1` 才启用）；默认 `bindHost = '127.0.0.1'`、`port = 0`（随机端口）、`tailscaleMode = 'off'`、`trustedProxyCidrs = []`（空集，谁也不信）、`authMode` 默认 `'pair-invite'`（开启 Passkey 后推荐 `'webauthn'` 或二者并存但均强认证）。
- **本机 `packages/web-server`（`M2-WEB-01`）同样遵守 C1 TCP 底线**：`bind` 非 loopback 必须显式 TLS + 认证配置；loopback TCP 也强制 token 认证。

### C2 · 浏览器入口与 HTTP 防滥用防线（Host/Origin/CSRF/CSP/Cookie/限流）

#### C2.1 固定中间件顺序（顺序即安全，不可调换）

对每个进入 `web-remote`（以及 `web-server` 对应子集）的请求按以下严格顺序处理：

1. **剥伪造头**：无条件 `delete` 入站 headers 中的 `x-forwarded-for`、`x-forwarded-host`、`x-forwarded-proto`、`x-forwarded-port`、`forwarded`、`x-real-ip`、`tailscale-user-login`、`tailscale-user-name`、`tailscale-user-profile-pic`、`tailscale-headers-info`。只有 `socket.remoteAddress` 规范化后命中 `trustedProxyCidrs`（`net.BlockList` 做 CIDR 匹配，默认空）时，才从受信代理头重建 `clientIp`/`scheme`；`Tailscale-*` 身份头**即使来自受信代理也只记录到审计上下文供参考，不作为认证凭证**。
2. **Host 精确含端口白名单**（防 DNS rebinding 核心）：
   - 取原始 `Host` header（必须存在且单值，含多个 `Host` 或逗号拼接即 400）。
   - 合法集合 `allowedHosts` = `Set([ new URL(publicOrigin).host.toLowerCase(), ...配置的显式 listenHostPort.toLowerCase() ])`（例如 `['ws.example.ts.net', '127.0.0.1:51234', 'localhost:51234']`，端口按实际监听端口写入，`Host` 省略默认端口时按 scheme 归一比对 `https`→443、`http`→80）。
   - 比较方式：`normalizeHostHeader(rawHost)`（小写化、剥离合法 trailing dot 一次、若不含冒号则补 scheme 默认端口）后 **`allowedHosts.has(normalized)` 精确全等**。禁止 `.endsWith()`、禁止 `*.example.com` 泛匹配、禁止 `Host.includes('localhost')`。
   - 不匹配 → 返回 `403`（或 `400`），`Connection: close`，写 `outcome='deny', action='http.host_rejected'` 审计（限采样频率防审计刷爆）。
3. **连接与请求限流/封禁检查**（见 C2.3 `REMOTE_RATE_LIMITS`）：命中封禁返回 `429` + `Retry-After` 秒数 + `Cache-Control: no-store`。
4. **Session 解析与实时有效性校验**（非公开路径）：
   - 公开路径白名单**只有 4 个**：`GET /`（及 `index.html`/`styles.css`/`/src/*.js` 白名单静态文件，本身无敏感数据且 CSP 严格）、`POST /api/v1/session/exchange`（邀请兑换本身）。其余所有 `/api/v1/*`（含 `GET /api/v1/gates`、`GET /api/v1/security/sessions`、SSE `/api/v1/events`）与 WSS 全部要求有效 session。
   - 从 cookie 取 session token（生产名 `__Host-workstation_session`）→ 计算 `sha256(token)` 查 `remote_sessions.token_hash` → 检查：
     `revoked_at IS NULL` AND `expires_at > now` AND `idle_expires_at > now` AND 所属 `principals.revoked_at IS NULL` AND `principals.authz_version = remote_sessions.authz_version`。
   - 任一不满足 → `401`（body 统一 `{ error: { code: 'UNAUTHORIZED', message: 'session invalid or expired' } }`，不区分是过期还是被撤销）。通过后滑动更新 `last_seen_at` 与 `idle_expires_at`（注意节流写库：距上次更新 >30s 才 UPDATE，避免每个只读请求都写主库！）。
5. **Origin 校验（非 GET/HEAD 全部强制）**：
   - `Origin` header **必须存在**（不接受“没有 Origin 就放行”）；`Origin === 'null'`（sandbox iframe、`data:`、`file:`、重定向后某些浏览器行为）**一律 403**。
   - 用 `new URL(origin).origin` 精确字符串等于 `publicOrigin`（或已验证 loopback 调试 origin `http://127.0.0.1:<port>` / `http://localhost:<port>`）。非法 URL 直接 403。
   - 同时校验 `Sec-Fetch-Site`（若存在）：值为 `cross-site` 一律 403（浏览器现代纵深信号，作为加分防线而非唯一防线）。
6. **CSRF Token 与 Content-Type**：
   - 除 `POST /api/v1/session/exchange` 外，所有非 GET/HEAD 请求必须带 `X-CSRF-Token` header：计算 `sha256(rawCsrfToken)` 与 session 行 `csrf_secret_hash` 用 `crypto.timingSafeEqual` 比对（长度不等先拒避免抛错）。
   - `Content-Type` 解析 media type 部分（小写、去参数）必须精确等于 `application/json`，否则 **415 Unsupported Media Type**（明确拒绝 `text/plain`、`application/x-www-form-urlencoded`、`multipart/form-data` 这三种跨站 `<form>` 可直接发出的 simple request）。
7. **Body 有界读取与 JSON 解析**：累计字节 > `262144`（256 KiB）立即 `413 Payload Too Large` 并 `socket.destroy()`；`JSON.parse` 失败 400；随后走 handler 的 `.strict()` Zod schema。
8. **DPoP 与 Step-up（C4/C5）**：session 绑定了 `cnf_jkt`（或配置要求 mutation 携带 DPoP）时调用 `authVerifierPort.verifyDpop`；高危动作调 `authVerifierPort.assertStepUp`。
9. **Scope + 动态 payload scope + BOLA（C5）+ 方法白名单（C6）**：全部通过才调 `handlers` 内注入的 Domain Port。
10. **响应输出**：显式 DTO 白名单序列化 + 统一安全响应头 + `AuditLogger`（高风险 mutation 审计与业务同事务或先写审计意图）。

#### C2.2 安全响应头与 Cookie 精确冻结值

生产环境（`cookieName = '__Host-workstation_session'`）：

```text
Set-Cookie: __Host-workstation_session=<32B base64url token>; Secure; HttpOnly; Path=/; SameSite=Strict
Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'
X-Frame-Options: DENY
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
Cross-Origin-Opener-Policy: same-origin
Cache-Control: no-store
Strict-Transport-Security: max-age=31536000; includeSubDomains
```

- **绝不设置** `Access-Control-Allow-Origin: *` 或反射任意 Origin；API 不开放跨域 CORS（前端与服务同源，由 `clients/web` 统一承载）。
- **Cookie 命名分支**：仅当 `allowInsecureLoopbackCookie === true` 且监听地址与请求 Host 均为 loopback 时，允许本地 HTTP 测试用 `workstation_local_session=<token>; HttpOnly; Path=/; SameSite=Strict`（不带 `Secure` 但也**不用 `__Host-` 前缀**）。任何环境下发出以 `__Host-` 开头的 cookie 都**必须**带 `Secure; Path=/` 且不含 `Domain=`。
- - **CSRF secret 生成与存放**：`crypto.randomBytes(32).toString('base64url')`；DB `csrf_secret_hash` 存其 SHA-256 hex。原始 `csrfToken` 只在 `session/exchange` JSON 响应中返回一次，前端保存在内存并同步到 **`sessionStorage`**（同源 JS 可读、关闭标签页即销毁；**严禁写 `localStorage` 持久残留，严禁放 URL**）。刷新页面后优先读 `sessionStorage` 恢复；若 `sessionStorage` 不存在（新标签页打开），用户通过新邀请码兑换或已绑定的 Passkey 登录建立新 session。CSRF token 之所以允许 JS 读取，是因为 CSRF 防护的前提本就是“跨站脚本拿不到本 origin 的 token 值”，它与 `HttpOnly` session cookie（JS 读不到、由浏览器自动附带）构成双因子：攻击者单拿 cookie 没 CSRF token 发不了非 GET 请求，单拿 CSRF token 没 cookie 同样发不了。

**点击劫持与未沙箱 HTML 预览**：所有 HTML 响应带 `frame-ancestors 'none'` 与 `X-Frame-Options: DENY`；**不在主应用同源下渲染任何任务/Agent 产生的 HTML 字符串**——diff、日志、代码、Markdown 一律文本转义（`textContent`）渲染；未来若加 HTML 预览，必须独立无 cookie 沙箱 origin 或 `<iframe sandbox="">`（不含 `allow-same-origin` 与 `allow-scripts`）+ 内容 CSP `default-src 'none'; img-src data:`（吸取 Paseo `meta refresh` 自导航外带教训）。

#### C2.3 限流、失败封禁与订阅预算冻结表（`M5-RAT-01` `REMOTE_RATE_LIMITS`）

| 资源/动作键 | 限流键维度 | 速率 / 突发 / 阈值 | 触发后行为 |
|---|---|---|---|
| 握手与 challenge 签发（`/workstation` 握手、`challenge` 请求） | `ip:<ip>` | 20 次/min，burst 5 | 429 / WSS close 4429 + `Retry-After` |
| 未认证并发连接数 | `ip:<ip>`（TCP；loopback TCP 同样限制） | ≤ 16 个并发；未认证握手 **5s** 超时 | 超出即关闭新连接；5s 未认证 `terminate()` |
| 邀请码兑换 `session/exchange`（速率） | `ip:<ip>` | 10 次/min，burst 5 | 429 + `Retry-After` |
| 邀请码兑换连续失败（封禁） | `ip:<ip>`（`AuthFailureTracker`） | **连续失败 ≥5 次封 15 分钟**（`blockedUntil = now + 900_000`），成功清零；**127.0.0.1 不豁免** | 封禁期内直接 429（不进入密码学比较，但可做常数时间 dummy hash） |
| 单个邀请码本身尝试次数 | `token_hash`（DB 持久列） | `attempt_count < max_attempts`（默认 `5`） | 达到 5 次永久失效（即便之后输入正确 token 也拒） |
| 密码备选模式（仅显式启用时） | 全局 + IP | bcrypt cost=12、密码 ≤72 字节；连续 3 次失败 500ms→5s 指数退避；全局并发验证 ≤2、等待队列 ≤16（满即 429） | 429 / 延迟拒绝；改密 `authz_version+1` 立即断旧连 |
| `gate:resolve`（含 low/medium/high） | `principal:<id>` + `session:<id>` | 60 次/min，burst 20 | 429（幂等重放命中账本的不重复扣业务配额或单独标记） |
| `task:submit` | `principal:<id>` | 10 次/min，burst 3 | 429 |
| `task:steer` / `task:interrupt` | `principal:<id>` | 30 次/min，burst 10 | 429 |
| WSS 入站帧速率与大小 | `connectionId` | 100 msg/s sustained、burst 500；单帧 ≤ **1 MiB**（`1_048_576` B） | 帧大小超限 close `1009`；速率持续超限 close `1008` 或断开重连退避 |
| SSE / WSS 出站订阅预算（`SubscriptionBudget`） | `connId` 与 `principal:<id>` | 每连接 60s 滑窗 ≤ **20 MB** 出站或 **2000 帧**；每 principal 并发 SSE/WSS 订阅连接 ≤ **8** | 返回 `{ action: 'throttle' }` 短暂降速，持续超限 `{ action: 'disconnect' }` 主动关闭并写审计 |
| Runner 入站事件/遥测 | `runner:<runnerId>` | 200 msg/s，burst 1000（独立桶，不占用户桶） | 丢弃非关键遥测或限速；命令通道保留独立高优先级 lane |
| 单任务远程上传/Artifact 配额 | `task:<taskId>` | 累计上传 ≤ **5 GiB**（可配置，服务端硬顶） | 拒绝续传并标记配额超限，需人工提额 |

- **豁免规则唯一例外**：只有 `channelKind === 'uds-owner'`（0700/0600 Unix socket 本机 owner 连接）豁免上述防爆破封禁与 TCP 未认证限制（它本身已有 OS 权限边界与全权限 scope）；它仍受 `SubscriptionBudget` 与 body 大小限制防止本机失控脚本把内存撑爆。

### C3 · 强身份与抗钓鱼认证（邀请码 / Ed25519 设备密钥 / WebAuthn Passkey）

#### C3.1 一次性配对邀请码（`M5-SEC-01` + `M5-SEC-02` + `M5-WAP-01`）

| 参数 | 冻结值 | 说明 |
|---|---|---|
| Secret 生成 | `crypto.randomBytes(32).toString('base64url')`（32 字节 = 256 bit） | 对齐 Tern `pair.rs` `SECRET_LEN=32` |
| 传递位置 | URL fragment：`https://<host>/#t=<token>` | fragment 不发送给 HTTP 服务器、不进 Referer；前端 `history.replaceState` 立即抹除 |
| DB 存储 | 只存 `sha256Hex(token)` 到 `pairing_invites.token_hash` PK | DB 泄露拿不到可用邀请码明文 |
| TTL | 默认 `600_000` ms（10 分钟），硬上限 `MAX_INVITE_TTL_MS = 600_000` | 请求更长 TTL 直接拒绝或夹紧到 10min |
| 活跃数量上限 | 同一 `created_by` 未使用、未撤销、未过期邀请 ≤ **4** 个 | 对齐 Tern `MAX_OFFERS=4`；超过返回 409 提示先撤销 |
| 尝试次数 | `max_attempts = 5`（默认且硬上限 ≤5），失败原子 `attempt_count + 1` | 防在线穷举 |
| 签发 scope 约束 | `requestedScopes ⊆ creator.scopes`（且 `remote.invite.create` 本身要求 `admin:pair`） | 本机 `local-owner` 拥有全集 scopes，但创建的邀请默认也只给 `DEFAULT_REMOTE_SCOPES` 除非显式勾选 |
| 防枚举 | 所有失败统一错误码 `INVITE_INVALID_OR_EXPIRED`、HTTP `401`（或 `410` 统一一种，**冻结统一用 `401`**）与相同响应体；未知 token 也执行一次 dummy sha256 | 防“有效但已用/过期/不存在”的状态预言机 |

**原子消费 SQL（在单写事务内执行，检查 `changes === 1`）**：

```sql
UPDATE pairing_invites
   SET used_at = ?, used_by = ?
 WHERE token_hash = ?
   AND used_at IS NULL
   AND revoked_at IS NULL
   AND expires_at > ?
   AND attempt_count < max_attempts;
```

失败尝试递增 SQL（对已知 hash 但未达可用状态的候选行执行）：

```sql
UPDATE pairing_invites
   SET attempt_count = attempt_count + 1
 WHERE token_hash = ?
   AND used_at IS NULL
   AND revoked_at IS NULL
   AND attempt_count < max_attempts;
```

消费与创建 `principals`（首次该邀请兑换时）+ `remote_sessions` 在**同一个 `BEGIN IMMEDIATE ... COMMIT`** 内完成，任一步失败整体 `ROLLBACK`，绝不出现“邀请码被吃了但 session 没建成”或“并发两人同时吃同一张邀请码都成功”。消费成功即写 `used_by = principal.id`；invite 消费后**不可复用**——用户之后刷新/重开浏览器用已有 session cookie（有效期内），或走已绑定的 Passkey/设备 challenge 登录。

#### C3.2 设备 Ed25519 challenge-response（`M5-SEC-01`）

- **密钥**：`node:crypto.generateKeyPairSync('ed25519')`；私钥 PKCS8 PEM 存 `<stateDir>/keys/device-ed25519.pem`（**0600**，父目录 **0700**，tmp 写 + fsync + rename，发现权限比 0600 宽立即 `chmod 0600` 并告警）；公钥 SPKI 指纹 `fingerprint = sha256(spkiDer).hex.slice(0, 32)`。预留 `KeyStoreBackend` 接口支持 macOS Keychain 存放。**每台主机独立 keypair**（禁止 `FutuClient` 式复制目录时把私钥一起复制到别的 Runner——Runner `state-dir` 不在项目工作区目录内！）。
- **签名域分隔串**（精确字节，UTF-8，换行 `\n`）：

```text
workstation-auth-v1
<role>
<audience>
<nonce>
<exp>
```

  - `role` 精确枚举：`'control-device'`、`'runner'`、`'human-browser'`。
  - `audience`：Control 设备/用户会话固定 `'workstation-control'`；Runner 握手固定 `'runner:' + runnerId`。**互不接受**：给 `workstation-control` 签的名拿到 `runner:<id>` audience 验签必失败。
- **Challenge 生命周期**：服务端发 32B 随机 `nonce`（base64url）+ `exp`（`now + ttlMs`，`ttlMs` 默认且硬上限 `120_000` ms = 2 分钟）；服务端 nonce 缓存记录 `nonce -> { audience, role, principalId?, exp, used: false }`；`verifyChallenge` 在**单次原子操作**中检查 `now < exp`、键存在且未消费 → **立即标记已消费（先消费再验签或验签后原子删？这里注意：nonce 由服务端刚发给指定握手连接，攻击者无法预先知道未发出的 nonce；但同一连接并发发两个同 nonce 响应时应只放一个——实现用 `Map.delete(nonce)` 原子删除返回值是否存在来判唯一性，再验签；删后验签失败也不恢复 nonce，客户端重新取 challenge 即可——因为 challenge 是服务端刚免费发的，不存在“受害者合法 jti 被攻击者猜中预烧”问题（nonce 32B 随机不可猜，与 DPoP `jti` 场景不同）。明确注释此区别**。）→ 用公钥 `verify` 验签 + audience/role/exp 精确匹配。过期 nonce 每 30s 惰性清扫防内存增长。

#### C3.3 WebAuthn / Passkey（`M5-SEC-03` `webauthn.ts`）

- 库：`@simplewebauthn/server@14.2.1`。
- RP 配置：`rpID` 为纯域名（如 `ws.example.ts.net`，不含端口/scheme），`rpName` 默认 `'Workstation Control'`，`expectedOrigins` 精确数组（如 `['https://ws.example.ts.net']`），用 `new URL(o).origin === o` 规范化后比较。
- Challenge 管理：服务端生成高熵 challenge，按 `challengeKey`（客户端请求 challenge 时由服务端返回并绑定到当前 `sessionId + purpose`）存内存或短表，TTL **≤ `120_000` ms（2 分钟）**，`finish*` 中**原子取出即删**（一次性）。客户端只传 WebAuthn `response` 与 session 上下文，服务端从自己的存储按 `challengeKey` 取 `expectedChallenge` 传给 `verifyAuthenticationResponse` / `verifyRegistrationResponse`。
- 验证要求：
  - 注册：默认 `attestationType: 'none'`，验证 origin ∈ `expectedOrigins`、rpID 匹配、`UP` 标志为真；`excludeCredentials` 默认包含该 principal 已有未撤销凭证防重复注册同一 key。
  - 登录 / Step-up：**`userVerification: 'required'`**（强制 UV 标志为 1，即用户做了 Touch ID/指纹/Face ID/PIN 验证，而不只是碰了一下钥匙 `UP`）。
  - **防克隆 `signCount`**：取出 DB 行 `sign_count` 与 `authenticationInfo.newCounter`：若 `signCount > 0 || newCounter > 0`，必须 `newCounter > signCount`，否则**拒绝认证 + `UPDATE webauthn_credentials SET revoked_at = ? WHERE credential_id = ?` 自动吊销 + 写 `riskClass: 'high', outcome: 'deny'` 审计**；两者都为 0 时允许（同步 passkey 常见实现）并记录。通过则更新 `sign_count` 与 `last_used_at`。
  - 持久化：`credential_id` 存 base64url 字符串（表 PK 同值）；`public_key_jwk_json` 列统一存 JSON 字符串 `{"format":"cose","alg":<COSE alg 整数，如 ES256 为 -7>,"coseBase64url":"<COSE 公钥字节 base64url>"}`（列名沿用 SQL 契约不改名，读取时 `JSON.parse` 后 `Buffer.from(coseBase64url, 'base64url')` 得到 `Uint8Array` 传给 `@simplewebauthn/server` 的 `credential.publicKey`，`alg` 一并核对匹配）。
  - `aaguid` 只存库用于 UI 展示型号名，绝不进授权判断。
  - 吊销：只能软撤销（`revoked_at`），`beginAuthentication` 的 `allowCredentials` 只查 `WHERE principal_id = ? AND revoked_at IS NULL`（走部分索引 `webauthn_credentials_principal`）。

### C4 · 发送者约束（DPoP）、一次性 WSS Ticket 与强制 TLS

#### C4.1 DPoP 实现契约（`M5-SEC-03` `dpop.ts`）

- 库：`jose@6.3.1`。
- 签名算法白名单：`['ES256', 'EdDSA']`（对应 JWK `kty: 'EC', crv: 'P-256'` 与 `kty: 'OKP', crv: 'Ed25519'`）。Web 浏览器端用 WebCrypto 生成非导出私钥？注意：WebCrypto 非导出私钥可签名但页面刷新后若存 IndexedDB 可复用 CryptoKey 句柄（IndexedDB 可以结构化克隆 CryptoKey！）——浏览器端 DPoP 密钥对存 IndexedDB（`extractable: false`），私钥不可被 JS 导出成 JWK 偷走，即使 XSS 也拿不走原始私钥（虽然 XSS 在页面存活期内可调用 `subtle.sign`——所以 C2 防 XSS 与 C4 防 token 跨机重放是互补的两层！文档如实说明这一互补关系，不夸大 DPoP 对活跃 XSS 的防护）。
- **十二条校验顺序**：严格按调研篇 §3.2 表 (1)→(12) 顺序执行；任何一条失败抛 `DpopError(code)`，**在全部通过之前绝不触碰 `dpop_replay_proofs` 表**。
- **`htu` 精确构造**：`verifyProof({ htu, ... })` 接收的是服务端根据 `expectedOrigins`（或已通过 C2.1 第 2 步 Host 白名单验证的请求 origin）拼出的期望 URL（`origin + reqPath`）与客户端 proof 内 `htu` 分别规范化后比较：
  - 规范化函数：`u = new URL(raw)` → `protocol = u.protocol.toLowerCase()`、`host` 小写、去默认端口、`pathname`（WHATWG URL 已规范化 `..`/`.` 与重复斜杠边界）、忽略 `search` 与 `hash`。比较规范化后的 `origin + pathname` 字符串相等；且 `origin` 必须在 `expectedOrigins` 列表内。
- **`ath` 计算**：`base64url(crypto.createHash('sha256').update(accessToken, 'utf8').digest())`（**base64url 无 padding**，`jose` 的 `base64url.encode` 可直接用，编码方式必须与 RFC 9449 §3 一致）。
- **`jkt` 计算**：`await jose.calculateJwkThumbprint(jwk, 'sha256')`（RFC 7638，只含公钥必需成员 `crv`/`kty`/`x`/`y` 等按字典序）。
- **重放原子写入 SQL**（所有校验通过后执行，独立小事务或包含在请求事务内）：

```sql
INSERT INTO dpop_replay_proofs (replay_key, expires_at) VALUES (?, ?);
-- replay_key = base64url(sha256(jkt + ':' + jti))
-- expires_at = now + iatMaxAgeMs + maxClockSkewMs  （默认 now + 90_000ms）
```

  捕获 SQLite 约束错误（`errcode` 含 `SQLITE_CONSTRAINT_PRIMARYKEY`（1555）或 `SQLITE_CONSTRAINT_UNIQUE`（2067），或 message 含 `UNIQUE constraint failed: dpop_replay_proofs.replay_key`）→ 抛 `DpopError('replay')`；其他 DB 错误抛出视为验证失败（fail-closed 不放行）。
- **对外错误响应**：所有 `DpopError` 对外统一 HTTP `401`，带响应头 `WWW-Authenticate: DPoP error="invalid_token"`（若期望带 DPoP 且请求缺 token/proof，可按 RFC 9449 §7.1 返回 `WWW-Authenticate: DPoP` 提示），**不在响应 body 中返回具体哪一条 claim 失败**（具体 `code` 只写服务端审计 `detail` 的非敏感字段）。

#### C4.2 一次性 WebSocket Ticket（`ws_tickets`）

- **禁止**：长期 session token、invite token 放 WS URL query（如 `wss://host/ws?token=...`）。`M5-PRO-01` 测试断言 query 中 `token=` 不被识别为凭证。
- **签发**：已认证客户端（Web 需 cookie + CSRF + Origin + DPoP 若绑定）调 `POST /api/v1/security/ws-ticket` → 服务端生成 32B 随机 `ticket`，DB 存 `ticket_hash = sha256(ticket)`、`principal_id`、`session_id`、`cnf_jkt`、`scopes_json`（**快照当时 session scopes 与 session.id**，仅用于标识，真正鉴权仍以 session 实时状态为准）、`expires_at = now + ttlMs`（`ttlMs` 默认且硬上限 **`30_000` ms = 30 秒**），返回 `{ ticket, expiresAt }`。
- **消费**：WSS 升级请求通过 `Sec-WebSocket-Protocol` 子协议头携带（推荐，避免进访问日志 URL！例如 `ws.auth.<ticket>` 子协议值，或握手自定义 header 对非浏览器客户端；浏览器 `new WebSocket(url, ['ws.v1', 'ws.ticket.' + ticket])`）提交 ticket。服务端在握手回调里执行原子消费：

```sql
UPDATE ws_tickets
   SET used_at = ?
 WHERE ticket_hash = ?
   AND used_at IS NULL
   AND expires_at > ?;
```

  `changes !== 1` → 拒绝升级（HTTP 401 关闭）。`changes === 1` 后**再查关联 `remote_sessions`**：`revoked_at IS NULL AND expires_at > now` 且 `principals.revoked_at IS NULL` 且 `authz_version` 一致 → 才把连接绑定为该 principal/session。**升级成功不赋予任何超出该 session 的权限**；每条后续 RPC 仍检查 scope、`authz_version`、BOLA 与 `REMOTE_ALLOWED_METHODS`。
- **Runner WSS 连接**：走独立 path（如 `/ws/runner`）+ `M5-SEC-01` challenge-response（设备私钥对 `audience='runner:'+runnerId` 的 challenge 签名）或初次 enroll 一次性邀请码，**不使用 `ws_tickets`**（Runner 是服务器进程，有自己的长期私钥，没必要用 Web 一次性票据）。

#### C4.3 TLS 强制

- 非 UDS 的 `wss`/`https` 监听：`minVersion: 'TLSv1.3'`（Node `tls` 配置 `minVersion: 'TLSv1.3'`）。
- 客户端（`WssClient`、`Runner dial`、auth-gateway 上游）：**严禁 `rejectUnauthorized: false`、严禁设置 `NODE_TLS_REJECT_UNAUTHORIZED=0`**（源码静态检查扫描这两个字符串直接 fail CI）。自签证书必须显式配置 `tls.ca`（PEM CA 证书）或 pin 对端证书 SPKI sha256 指纹。首次 pin 后指纹变化 → 抛 `PEER_IDENTITY_CHANGED` 拒绝发送任何签名/token，提示用户显式重新信任（防 MITM 换证钓凭证，学 Paseo `Host identity changed` 与 T3 endpoint 验证）。

### C5 · 最小权限、ABAC、Step-up、BOLA 与 BOPLA

#### C5.1 Scope 全集与默认基线

`REMOTE_SCOPES`（14 个，`M5-SEC-02` 冻结）：

| Scope | 允许做什么 | 是否进 `DEFAULT_REMOTE_SCOPES` |
|---|---|---|
| `gate:read` | 查看（本账号可见的）Gate 列表/详情与风险摘要 | **是** |
| `task:read` | 查看（本账号可见的）任务列表、状态、会话摘要、订阅过滤后事件流 | **是** |
| `evidence:read` | 查看/下载（本账号可见任务关联的）验证截图、日志、证据元数据与受控 artifact | **是** |
| `gate:resolve` | 审批 `riskClass ∈ {low, medium}` 的 Gate | 否（需显式授） |
| `gate:resolve:high` | 审批 `riskClass = 'high'` 的 Gate（**还需 step-up ≤5min**） | 否（需显式授 + step-up） |
| `task:submit` | 提交新任务（受预算 ceiling 与 `allowedProjectRefs` 白名单约束） | 否（需显式授） |
| `task:steer` | 向运行中的任务发送插话/纠偏指令（BOLA 过滤） | 否（需显式授） |
| `task:interrupt` | 中断/暂停运行中的任务（BOLA 过滤） | 否（需显式授） |
| `task:control` | **仅存量兼容别名**：鉴权展开时等价于 `task:steer` + `task:interrupt`；新签发 session 不写此项而写细粒度项 | 否 |
| `runner:read` | 查看 Runner 列表、在线状态、labels 与隔离状态 | 否（显式授；本机 UDS 全有） |
| `runner:enroll` | Runner 初次自举 enroll 专用短期 scope（只用于 enroll 交换，不用于用户接口） | 否（一次性 Runner enroll invite 专用） |
| `runner:dispatch` | 向指定 Runner 派发任务/调整调度（内部调度或显式管理员） | 否 |
| `admin:pair` | 创建/撤销邀请码、查看/撤销设备（他人撤销需 step-up） | 否（仅本机 owner 默认拥有或显式授予可信管理设备） |
| `admin:runner` | 隔离/恢复 Runner（**必须 step-up**） | 否 |

- `DEFAULT_REMOTE_SCOPES` 冻结为常量：

```ts
export const DEFAULT_REMOTE_SCOPES = ['gate:read', 'task:read', 'evidence:read'] as const;
```

  **取代** 旧版“默认 Web 审批会话给 `gate:read, gate:resolve, task:read`”。主人本机配对后若要远程审批，在手机上发起“申请审批权限”或由本机 UDS `workstation remote pair --scopes ...` 显式签发带 `gate:resolve` 的邀请（Web UI 配对页默认勾选只读三件套，`gate:resolve` 为单独可勾选项且界面标注风险；授予 `gate:resolve:high` 或 `admin:*` 的邀请只能由本机 `local-owner` 或已完成 step-up 的管理 session 创建，且 scopes 必须 ⊆ 创建者当前 scopes）。
- **禁 omnibus scope**：`REMOTE_SCOPES` 不含 `*`、`all`、`full-access`、`admin:*` 通配；scope 匹配是**字符串精确成员判断**（不做 `*` 通配展开）。对 `WWW-Authenticate` 提示能力范围时只返回该接口需要的具体 scope（如 `WWW-Authenticate: Bearer scope="task:submit"` 或在 403 JSON `error.requiredScope` 给出，前端引导用户去本机显式提权而非自动静默升级）。

#### C5.2 Gate 审批 ABAC 决策矩阵（`M5-WAP-01`）

| Gate `riskClass` | 所需 Scope（全部满足） | Step-up 要求 | BOLA 前置 | 审计 `risk_class` |
|---|---|---|---|---|
| `'low'` / `'medium'` | `gate:resolve` | 不要求强制 Passkey UV（但若 session 绑定 `cnf_jkt` 仍需 DPoP proof） | `canAccessAccountResource(session.accountId, 'gate', gateId)` | `'medium'` |
| `'high'` | `gate:resolve:high`（仅有 `gate:resolve` 不够，直接 403） | **必须** `assertStepUp(session, actionKey = 'gate.resolve:' + gateId, maxAge = 5min)` | 同上，跨账号返回 404 | `'high'` |

- Gate `riskClass` 来源：服务端 `gateService` 存储/计算的 gate 风险级别（由策略引擎根据操作类型判定，**绝不读取请求 body 里客户端传的 `riskClass`**——body schema `.strict()` 根本不含该字段！）。`RiskClass` 在 `gates` 元数据中缺省保守归为 `'medium'` 或按 Policy 默认，高危类型（`shell` 高危、`merge`、外部部署、越界目录写、提权申请）由 Policy 标 `'high'`。

#### C5.3 Step-up 机制（`M5-SEC-03` `step-up.ts`）

- **窗口常量**：`STEP_UP_WINDOW_MS = 300_000`（5 分钟，硬上限不可调大；`assertRecentStepUp` 内部取 `Math.min(maxAgeMs, 300_000)`）。
- **`last_step_up_at` 来源**：只有 `POST /api/v1/security/step-up/verify` 用 `@simplewebauthn/server` 成功验证了 **`userVerification: 'required'`** 的 assertion 后才更新该 session 行的 `last_step_up_at = now`（普通密码登录或邀请码兑换**不**自动设置 `last_step_up_at`——邀请码兑换只建只读 session，要执行高危操作必须主人先给该 principal 绑定 Passkey 或走本机 owner 批准）。
- **Step-up Token（双模式支持）**：
  1. 服务端状态模式（推荐，简单直接）：高危 handler 直接检查 `session.last_step_up_at` 非空且 `now - last_step_up_at ∈ [-30_000, min(maxAgeMs, 300_000)]`。因为 `session` 行每次请求都从 SQLite 读，撤销/降权即时反映。
  2. 无状态便携 token（供跨调用或 CLI 携带）：`base64url(canonicalPayload) + '.' + base64url(HMAC_SHA256(secret, payloadBytes))`，其中 `secret` 为进程启动时 `randomBytes(32)`（**不落盘**——进程重启所有旧 step-up token 失效，符合“重启即重新确认高危”的安全默认），`payload` 含 `{ sessionId, principalId, actionKey, iat, exp }` 且 `exp - iat ≤ 300_000`。验证用 `timingSafeEqual` 比对 HMAC，且校验 `sessionId`/`principalId`/`actionKey` 与当前请求完全一致（`actionKey` 精确到资源与动作，如 `gate.resolve:g-123` 或 `remote.principal.grantScopes`，**防止拿给 A gate 做的 step-up 去批 B gate**）。

#### C5.4 撤权与权限收紧传播（≤5 秒断连）

- 触发源（任一发生即触发）：
  - `remote.device.revoke` / `sessionRevoke`（`DELETE /api/v1/security/sessions/:id`）→ 写 `revoked_at`。
  - `remote.principal.grantScopes` 成功改权（无论增加还是减少 scopes）：在单个事务内更新目标 `principals.scopes_json` 并执行 `authz_version = authz_version + 1`；**存量 `remote_sessions` 行的 `authz_version` 保持旧值不变**，因此该 principal 所有旧 session 立即不满足 `session.authz_version = principal.authz_version`——下一次 HTTP 请求即刻 `401`，活跃 SSE/WSS 在 **≤5 秒**内被断开。调用方用 Passkey 或设备 challenge 重新认证后，新建 session 从 `principals.scopes_json` 取得最新 scopes（新 scope 绝不静默灌进存量 session）。`remote.principal.grantScopes` 与 `remote.invite.create` 同理：`invite` 兑换时把当时的 scopes 写死在 `remote_sessions.scopes_json`，后续改 principal scopes 不影响已签发 invite 的快照值？**定稿澄清**：邀请码本身也是凭证，若创建者权限随后被削减（`principal.scopes` 减少或 `revoked_at`），**未兑换的邀请码应立即失效**——因此 `consumeInvite` 在同一事务内额外校验 `created_by` 对应 principal `revoked_at IS NULL` 且邀请的 `default_scopes_json` 中每个 scope 仍 ⊆ `created_by` 当前 `scopes_json`（若已被缩减则拒绝消费，返回统一 `INVITE_INVALID_OR_EXPIRED`）。
  - 撤销凭证（Passkey `revoked_at`）→ 关联 principal 的 session 下次请求照常（因为凭证撤销主要阻止以后登录），但吊销整台设备走 `principals.revoked_at` → 立即全断。
- **断连实现**：`sessionStore` 维护进程内 `Map<sessionId, Set<ConnectionHandle>>`（SSE response 与 WSS socket 句柄）；撤销/减权事务提交后同步调用 `revokeBroadcaster.notifyPrincipalChanged(principalId, reason)` 立即遍历关闭对应句柄（发送 SSE `event: session.revoked\ndata: {}\n\n` 后 `res.end()` / WSS close code `4401`）；另设 **每 2s 一次的兜底复查定时器**（`setInterval(..., 2000).unref()`）抽查活跃连接 DB `authz_version`/`revoked_at`（批量 `IN` 查询），保证即使进程内通知回调有遗漏也在 **≤2s + 轮询余量 < 5s** 内断开。E2E 用真实时钟断言 ≤5s（CI 可注入更短 TTL 辅助但保留一段真实计时验证）。

#### C5.5 BOLA 对象级归属与授权模型（`ResourceAclPort`）

- **表结构**（已在预置 `005_remote.sql`）：
  - `remote_resource_owners(resource_kind, resource_id, owner_account_id, created_at, PRIMARY KEY(resource_kind, resource_id))`，索引 `(owner_account_id, resource_kind)`。`resource_kind` ∈ `task | gate | evidence | thread | session_binding`（与 SQL CHECK 一致）。**归属写入规则**：任务创建/托管登记时写 `('task', taskId, ownerAccountId)`；该任务的 gate 写 `('gate', gateId, ownerAccountId)`；thread/session_binding 按需写各自 id。归属行冗余存 `owner_account_id` 使鉴权**一次主键查询完成、无需多表 JOIN**。**证据（evidence）防表膨胀特例**：证据/截图/artifact 数量远大于任务数，为避免每个 artifact 一行撑大 owner 表，访问 `GET /api/v1/tasks/:id/evidence` 或受控 artifact 代理时，先经 `EvidenceQueryPort` 主键查询确认目标 evidence 所属的 `taskId`（且该 evidence 确实属于 URL 上的 `:id` 任务，防跨任务拼接 URL 越权），再用 `kind='task', resourceId=taskId` 调 `canAccess` 查归属——**证据鉴权统一归并到所属 `task` 行**，`remote_resource_owners` 无需为每个 artifact 建行。
  - `remote_object_grants(resource_kind, resource_id, grantee_account_id, scopes_json, expires_at, created_by, created_at, PRIMARY KEY(resource_kind, resource_id, grantee_account_id))`。跨账号临时分享单个对象时使用（首版 UI 可不开放分享按钮，但底层模型与查询已就位并测试）。
- **`ResourceAclPort` 接口**（`M5-WAP-01` 定义，由 `M5-DMN-01` 在组合根实现并注入）：

```ts
export interface ResourceAclPort {
  canAccess(input: {
    accountId: string;          // 来自 session.accountId，不信参数
    kind: 'task' | 'gate' | 'evidence' | 'thread' | 'session_binding';
    resourceId: string;
    requiredScopes: string[];   // 动作所需 scope（grant 的 scopes_json 必须覆盖全部 requiredScopes）
    now: number;
  }): boolean; // 或 Promise<boolean>

  filterListSqlWhere(input: { accountId: string; kind: string; requiredScopes: string[] }): { whereSql: string; params: unknown[] };
  // 上面生成形如：
  // EXISTS (SELECT 1 FROM remote_resource_owners ro WHERE ro.resource_kind = ? AND ro.resource_id = t.id AND ro.owner_account_id = ?)
  // OR EXISTS (SELECT 1 FROM remote_object_grants g WHERE g.resource_kind = ? AND g.resource_id = t.id AND g.grantee_account_id = ? AND (g.expires_at IS NULL OR g.expires_at > ?))
  // 由 storage/domain 列表查询拼入 WHERE，确保 SQL 层过滤（不用内存后过滤导致分页漏数据/越页泄露）

  canAccessEvent(input: { accountId: string; eventType: string; payload: Record<string, unknown> }): boolean;
  // 解析 payload 中的 taskId/gateId/threadId 查 canAccess；无归属关联的全局系统事件对远程账号返回 false（仅 local-owner 可见）

  claimOrphanIfLocalOwner(input: { channelKind: 'uds-owner' | 'remote', ownerAccountId: string, kind: string, resourceId: string, now: number }): boolean;
  // channelKind !== 'uds-owner' 时直接返回 false，绝不写库！
}
```

- **可见性判定逻辑**：
  1. 查 `remote_resource_owners`（主键 `(resource_kind, resource_id)`）：有行 → 若 `owner_account_id === session.accountId` 返回 true；否则查 `remote_object_grants`（PK `(resource_kind, resource_id, grantee_account_id)`）要求 `expires_at IS NULL OR expires_at > now` 且 `grant.scopes_json` 包含本次动作所需 scope（grant scopes 与 session scopes **取交集**——例如某用户被授予某 gate 的 `gate:resolve` grant 但自己 session 只有 `gate:read`，结果仍不能批！**有效权限 = session.scopes ∩ 对象授权所需 scopes 检查**，精确规则：`session.scopes` 先过全局接口 scope 检查，`canAccess` 中 grant 的 `scopes_json` 也必须包含动作 scope，两者缺一不可）。
  2. 无 owner 行（存量无主资源）：`remote` 请求一律返回 **false**（`claimOrphanIfLocalOwner` 只有 `channelKind === 'uds-owner'` 时才执行 `INSERT OR IGNORE INTO remote_resource_owners ... owner_account_id = localOwnerAccountId`）。**本机 owner 第一次在本机 UDS/本地 UI 操作存量任务时自动把存量任务归属到 `A_owner`**（由 `M5-DMN-01` 启动或任务登记钩子对本机创建的任务默认写入 `A_owner`）。
- **跨账号统一响应**：`canAccess === false` 时 handler **统一抛 `NotFoundError`** 返回 HTTP `404` 与响应体 `{"error":{"code":"NOT_FOUND","message":"resource not found"}}`——与资源真不存在时的响应**逐字节一致**（包括 `Content-Length` 一致、时序上做常数时间 dummy 查询）。绝不在跨账号时返回 403（403 会告诉攻击者“这个 ID 存在，只是不归你”，帮助枚举有效 ID）。同时写一条 `outcome: 'deny', risk_class: 'medium', action: 'acl.bola_denied'` 审计。

#### C5.6 BOPLA 与输入/输出收敛

- **入参**：所有 `/api/v1/*` body/query 与 `remote.*` RPC request schema 一律 Zod **`.strict()`**（Zod v3/v4 `.strict()` 对未知 key 报 `unrecognized_keys`）。尤其显式拒绝 body 中出现 `actorPrincipalId`、`principalId`、`accountId`、`ownerAccountId`、`scopes`、`role`、`riskClass`、`authzVersion`、`cliPath`、`binaryPath`、`baseUrl`、`cwd`（裸绝对路径）等键。
- **任务提交参数边界**：`POST /api/v1/tasks` body 白名单字段 `{ title, objective, projectRef, constraints?, budget? }`：
  - `projectRef` 必须是字符串 key 且 ∈ 服务端配置的 `allowedProjectRefs`（例如 `['project:futu-main', 'project:demo-ios']`），服务端在内部映射表查出真实目录/`WorkspaceSet`，**客户端永不传真实文件系统路径**。
  - `budget`（`maxCostUsd`、`maxTurns`、`maxDurationMs`）逐项夹紧到 `serverBudgetCeiling`（默认 `maxCostUsd ≤ $10/任务`、`maxTurns ≤ 80`、`maxDurationMs ≤ 45min`——与工作台配置对齐，数值以服务端配置为准但绝不超过硬顶），响应中显式返回 `appliedBudget`（实际生效值）供调用方知情。
- **出参 DTO 投影**：每个 handler 手工构造返回对象字面量（如 `{ id, title, status, riskClass, createdAt, summary }`），**严禁 `return { ...row }` 或 `c.json(row)` 把 SQLite 行对象直接返回**——DB 行里可能含本机绝对路径、`worktreeRoot`、内部 token hash、其他账号元信息。契约测试断言响应 JSON 递归字符串不含测试注入的内部路径标记。

### C6 · 远程方法面收敛（白名单 default-deny 与禁止模式）

- **适用通道**：
  1. 远程 WSS `cmd` 帧（`WireEnvelope.type === 'cmd'`）中的 `method` 分发：只有远程连接（非 `uds-owner`）必须过 `isRemoteMethodAllowed(method)`。本机 UDS `local-owner` 连接不受 `REMOTE_ALLOWED_METHODS` 限制（它可用 `pool.*` 等本机管理 RPC），但仍受 `router.register(spec, handler)` 的 `requiredScope` 与 Zod 校验。
  2. HTTP `/api/v1/*` **根本没有通用 `method` 透传参数**——每个 URL 路径硬编码绑定固定 handler 与固定 Domain Port 方法，所以 HTTP 天然就是白名单（路径集合 = `REMOTE_WEB_ROUTES` 7 个 + `REMOTE_SECURITY_ROUTES` 7 个，共 14 个端点）。
- **`REMOTE_ALLOWED_METHODS` 冻结值**（9 个字符串，`M5-SEC-02` 导出；测试断言与 `Object.values(remoteControlSpecs).map(s => s.name)` 集合相等）：

| Method | `requiredScope` | 额外强制条件 |
|---|---|---|
| `remote.invite.create` | `admin:pair` | `scopes ⊆ caller.scopes`；`tailscale`/`local-owner` 创建管理级 scope 需 step-up；TTL ≤10min；活跃 ≤4 |
| `remote.invite.revoke` | `admin:pair` | 只能撤销同 `account_id` 下邀请（或 `local-owner` 任意撤销） |
| `remote.device.list` | `admin:pair` | 结果强制过滤为 `account_id === caller.accountId` 的 principal（本机 `local-owner` 可看全部） |
| `remote.device.revoke` | `admin:pair` | 目标 principal 必须在同一 `account_id`（除非 `local-owner`）；撤销他人/非本 principal 设备需 step-up；设 `revoked_at` 并触发 ≤5s 断连 |
| `remote.principal.grantScopes` | `admin:pair` | **必须 step-up（≤5min）**；`scopes ⊆ caller.scopes`；**禁止 `targetPrincipalId === actorPrincipalId`**；只能操作同 `account_id` 或本机 owner 授权范围内目标；写后 `authz_version + 1`；`riskClass: 'high'` 审计 |
| `remote.runner.list` | `runner:read` | 只返回 Runner 白名单 DTO（不含内部 socket 路径/密钥引用） |
| `remote.runner.quarantine` | `admin:runner` | **必须 step-up**；写 `riskClass: 'high'` 审计；调用 `M5-SCH-02` 隔离状态机（不远程 kill/wipe） |
| `remote.runner.resume` | `admin:runner` | **必须 step-up**；仅当状态为可恢复隔离且对账完成后才 `reconciling → online` |
| `remote.sync.subscribe` | `task:read` | 强制按 `session.accountId` + `resourceAcl.canAccessEvent` 过滤事件，限速受 `SubscriptionBudget` |

- **`REMOTE_FORBIDDEN_METHOD_PATTERNS`（双保险正则数组，即使有人误把某方法加进白名单也会被它否决并触发告警）**：

```ts
export const REMOTE_FORBIDDEN_METHOD_PATTERNS: readonly RegExp[] = [
  /^terminal\./i, /^shell\./i, /(^|\.)(exec|spawn|spawnSync|execFile)(\.|$)/i,
  /^fs\.(write|writeFile|delete|rm|unlink|mkdir|rename|chmod|chown)/i,
  /config\.(apply|set|patch|write)/i,        // 远程禁改服务端配置（OpenClaw cliPath 教训）
  /(cliPath|binaryPath)/i,                   // 兜底方法名含可执行路径修改语义
  /^process\./i, /^mcp\.(register|add|startStdio)/i,
  /(bind|listen|funnel|serve|tailscale)\.(set|enable|start|apply)/i,
  /auth\.(setMode|disable|setNone)/i,
  /(merge|forcePush|force_push)/i,           // 远程不自动 merge MR、不强推
  /^pool\.(import|admit|drain|disable|reconcile)/i, // 本机目录池管理仅 UDS owner
  /^data\.(purge|backup|verifyRestore|sweep|archive)/i, // 数据治理/恢复仅本机 CLI/UDS
];
export function isRemoteMethodAllowed(method: string): boolean {
  if (!REMOTE_ALLOWED_METHODS.includes(method)) return false;
  return !REMOTE_FORBIDDEN_METHOD_PATTERNS.some((re) => re.test(method));
}
```

  （注：上例中 `REMOTE_ALLOWED_METHODS` 的 9 个方法均不命中上述正则——如 `remote.runner.resume` 含 `serve`？正则是 `/(bind|listen|funnel|serve|tailscale)\.(set|enable|start|apply)/i`，`runner.resume` 不匹配 `serve\.(set|...)`；`remote.sync.subscribe` 不匹配 `process\.`；单测断言全部 9 个白名单方法 `isRemoteMethodAllowed` 均返回 true、全部禁用模式样例返回 false。）
- **统一 Router 纪律不变**：所有 RPC handler 仍通过 `router.register(spec, handler)` 注册（统一 `requiredScope` 鉴权 + Zod request/response 校验 + 重名抛错），`M5-DMN-01` 保持启动自检 `router.methods()` 与 `registry` 方法全集一致。**远程白名单是在 router 之前的网络入口闸（Edge Gate），不替代 router 内部鉴权**（纵深防御两层）。

### C7 · 跨机 Runner 双向零信任与执行隔离

设计前提：**不仅 Runner 可能不可信（可能是被攻陷的开发机），Control 发来的指令与网络链路在跨过公网/企业网时也可能携带恶意载荷；甚至 Control 本身的管理 token 失陷时，Runner 也不能无条件沦为任意 shell 执行器。**

#### C7.1 凭证 Audience 与通道隔离矩阵

| 凭证 / Token 类型 | 固定 audience / 通道 | 可用于 Control 用户 HTTP/SSE/WSS？ | 可用于 Runner WSS `/ws/runner`？ | 可用于 Runner 内部命令通道？ |
|---|---|---|---|---|
| 用户/设备 Web session token（`remote_sessions`） | `aud = 'workstation-control'` | 是（需 cookie+CSRF+Origin，若 `cnf_jkt` 非空需 DPoP） | **否**（拒绝） | **否** |
| 设备 challenge 签名（`role='control-device'`） | `audience = 'workstation-control'` | 是（握手换 session） | **否** | 否 |
| Runner enroll 一次性邀请 | `audience = 'runner-enroll'`，`kind_for`/`default_scopes` 含 `runner:enroll` | **否**（不能去换普通 Web session！`session/exchange` 拒绝 `default_scopes_json` 只含 `runner:enroll` 的 Runner 专用 invite——Runner enroll 走 WSS `/ws/runner` 握手专用消息） | 仅 enroll 握手一次 | 否 |
| Runner 长期设备 Ed25519 密钥签名（`role='runner'`） | `audience = 'runner:' + runnerId` | **否**（Control Web 接口拒绝 `kind='runner'` principal 的 session/token） | 是（绑定该 `principal_id` 对应的 `remote_runners` 行） | Runner 本地不接收外部 token，只接受已认证 Control WSS 通道内的命令帧 |
| auth-gateway per-binding bearer token（`workstation-gw-...`） | 仅本 Runner `127.0.0.1:<gatewayPort>` 的模型 API | 否 | 否 | 否（仅网关 `models.yml` 引用） |

- 由 `M5-SEC-01`/`M5-SEC-02`/`M5-WAP-01`/`M5-PRO-01`/`M5-RUN-03` 联合保证：① `session/exchange` 检查 invite 的 `kind_for === 'human' || kind_for === 'device'`（`pairing_invites.kind_for` 列 CHECK 为 `device/human`；Runner enroll 邀请单独标记或单独表路径处理——注意 `pairing_invites.kind_for` CHECK 约束只有 `'device'`/`'human'`！所以 Runner enroll 邀请如何表示？**定稿澄清**：Runner enroll 邀请也是 `pairing_invites` 一行，`kind_for = 'device'`（Runner 在主体分类里属于设备）且 `default_scopes_json = '["runner:enroll"]'`；`session/exchange`（Web HTTP）**硬编码拒绝**兑换结果 scopes 含 `runner:enroll` 或 principal `kind = 'runner'` 的邀请——Web `session/exchange` 发现 invite `default_scopes_json` 含 `runner:enroll` 直接拒绝并提示该邀请为 Runner 专用。Runner enroll 走 `M5-RUN-03` WSS 握手的 enroll 消息路径消费。）

#### C7.2 Runner 本地独立执行围栏（Control 不能绕过的本地检查）

Runner 收到任何来自 Control 的执行请求（`session.open`、写文件请求、bundle 导入、job 命令），在 Runner 进程内**依次**执行（全部通过才执行）：

1. **通道鉴权确认**：该帧来自已完成 `audience === 'runner:' + ownRunnerId` challenge 验证、且 `principal_id` 在 `remote_runners` 表中状态非 `quarantined`/`offline` 的活跃 Control 连接；检查 `fencingToken >= localMaxFencingToken`（复用 `M5-RUN-01` `FenceGuard`）。
2. **方法白名单 `RUNNER_ALLOWED_METHODS`**（`M5-RUN-03` 导出常量）：

```ts
export const RUNNER_ALLOWED_METHODS = [
  'session.open',
  'session.send',
  'session.interrupt',
  'session.request',   // 有界 Runner 本地请求（如请求 artifact 分块）
  'session.respond',
  'session.close',
] as const;
```

   任何其他 method 字符串（包括 `terminal.exec`、`config.apply`、`fs.write`、`pool.import`）→ 返回错误 `METHOD_NOT_ALLOWED_ON_RUNNER` 并写本地安全审计。**Runner 不实现通用的“执行任意 shell 字符串”RPC**——构建/测试 Job 走本地预登记的 Job 模板与参数 schema（cwd 仍在 `allowedProjectRoots` 内）。
3. **本地 PolicyEngine 二次裁决**：Runner 进程加载自己的本地 Policy 配置（默认 A0–A4 引擎，`M2` Policy 规则在 Runner 同样生效）。Control 发来的“本次任务跳过审批/全局设 A4/关闭 policy-guard”参数 **Runner 一律忽略或拒绝**（`session.open` 的 `mode` 只允许本地配置允许的范围，默认上限不超过本地配置的 `maxAutoApproveLevel`，高危工具调用仍由本地策略抛 gate 或拒绝）。Policy 配置只能从 Runner **本地文件**（0600/0644，属主为本 Runner OS 用户）读取，远程 RPC 无写 Policy 配置的接口。
4. **`realpath` 工作区根围栏**：
   - Runner 本地预登记 `allowedProjectRoots: string[]`（例如 `['/Users/tbd/Git/FutuClient1', '/Users/tbd/Git/Workstation-pool']`），启动时全部 `fs.realpathSync.native` 解析为真实路径并缓存 canonical 根集合，校验不含根目录 `/` 本身（**禁止把 `/` 或整个 home 目录登记为 allowed root**——配置校验拒绝 `root === '/'` 或 `root === os.homedir()`）。
   - 对任何目标路径 `p`（cwd、文件读写、bundle `targetDir`）：先 `path.resolve(p)`，若目标已存在取 `fs.realpathSync.native(target)`；若目标尚不存在（新建文件/目录），向上找**最近的已存在祖先目录** `fs.realpathSync.native(ancestor)` 再拼回剩余相对段得到“解析后预期真实路径 `realTarget`”。
   - 包含性检查必须**按路径段边界**：`rel = path.relative(rootReal, realTarget)` 合法 ⟺ `rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel))`（**禁止用 `realTarget.startsWith(rootReal)` 字符串前缀**——`/foo/bar2` 会误判属于 `/foo/bar`！）。
   - 对 symlink 逃逸（项目内 symlink 指向 `/etc`）：因为 `realTarget` 经过 `realpath` 解析，指向根外的 symlink 算出的 `realTarget` 不在根内 → 拒绝。
5. **子进程环境变量与凭证隔离**：
   - spawn Agent/Job 子进程时 `env` **不从 `process.env` 全量 spread**，而是按**显式白名单构造基础 env**（`PATH`、`HOME`、`LANG`、`LC_ALL`、`TMPDIR`、必要的 SDK/工具链路径如 `ANDROID_HOME`/`JAVA_HOME` 经本地配置显式允许），再叠加网关分配的 `WORKSTATION_MODEL_GATEWAY_URL` 与 per-binding 短期 token。
   - **显式删除列表（即使白名单漏配也强制剔除）**：`SSH_AUTH_SOCK`、`SSH_AGENT_PID`、`GIT_ASKPASS`（外部继承的，Runner 自己的受控 askpass 除外）、`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_*`/`GIT_CONFIG_VALUE_*`（防环境变量注入 git 配置执行命令！）、`NODE_OPTIONS`（防 `--require` 注入恶意模块到 Node 子进程！）、`DYLD_INSERT_LIBRARIES`/`DYLD_LIBRARY_PATH`（macOS 动态库注入）、`LD_PRELOAD`/`LD_LIBRARY_PATH`、`BASH_ENV`、`ENV`、`PYTHONSTARTUP`、`PYTHONPATH`（按需评估，默认剔除防模块劫持）、`http_proxy`/`https_proxy`/`ALL_PROXY`（防继承代理把凭证导到第三方代理，Runner 若需代理只能由本地显式配置注入）。**`NODE_OPTIONS` 与 `GIT_CONFIG_*` 注入链是被广泛利用的 RCE 向量，必须默认剔除！**
6. **Git 宿主命令硬防护**：所有 Runner/Workspace 层执行的 `git` 命令 argv 前缀固定为：

```text
git -c core.hooksPath=/dev/null -c protocol.ext.allow=never -c protocol.file.allow=user -c core.fsmonitor=false ...
```

   并设 env：`GIT_TERMINAL_PROMPT=0`、`GIT_CONFIG_NOSYSTEM=1`（忽略 `/etc/gitconfig` 中可能的恶意 alias/fsmonitor/hook 配置）、`GIT_CONFIG_GLOBAL=<Runner 受控最小 gitconfig 路径或 /dev/null>`（隔离用户全局 `~/.gitconfig` 里的 `includeIf`/`core.sshCommand`/`credential.helper` 执行外部脚本！**定稿**：Runner 为任务生成的 `GIT_CONFIG_GLOBAL` 指向任务隔离的 0600 最小配置文件（只写 `user.name`/`user.email` 与受控 credential helper），原用户全局配置中允许的别名等如需保留则显式白名单读取而非直接 source 执行外部命令）。push 认证通过临时 `http.extraHeader` 或受控 0700 `GIT_ASKPASS` 脚本文件注入，**绝不把 token 写进 `.git/config` 的 remote URL**，操作后清理临时 askpass 文件。
   - 若用户显式批准某个项目脚本需要在受控条件下运行（如项目自身测试脚本），必须按 T3 `t3.json` 模式：**展示完整未截断命令文本，批准后按 `sha256` digest 记录批准，执行前最后一步重算命令/文件 digest 一致才执行**，且仍在工作区与 env 围栏内运行。

#### C7.3 跨机首次引导（SSH Bootstrap，可选便利功能）

- 若通过 SSH 引导安装/启动远端 Runner：连接参数强制 `-o ForwardAgent=no -o BatchMode=yes`（或仅首次交互密码走终端，禁 GUI 密码弹窗卡死）+ `StrictHostKeyChecking=yes`（首次需用户显式确认指纹 `SHA256:...` 后写入专用 `UserKnownHostsFile`，**绝不 `StrictHostKeyChecking=no`**）。
- 一次性 enroll token 通过 SSH stdin 写入远端 `<runnerStateDir>/enroll.token`（0600）文件，启动命令用 `--enroll-token-file <path>` 读取（**不把 token 放在 ssh 命令行参数或远端进程 `ps` 可见的 argv 里**，防同机其他用户 `ps aux` 看到）；Runner 成功 enroll 消费后立即删除该文件。

#### C7.4 防双写与网络分区（已有 M5 契约保持不动，安全语境衔接）

- `M5-SCH-02` `distributed_leases`（单调 `fencing_token`）+ `M5-RUN-01` 本地 `receipts`（`commandId` + `payloadHash` + `fencingToken` 去重）+ `quarantine`（失联标 `interrupted_unknown`，绝不盲目重跑同 prompt，绝不远程 `rm -rf` 或 `kill` 擦除）继续作为防双写权威。安全上加一条：**quarantine 不执行任何远程 kill/wipe 动作**（避免被入侵 Control 用“隔离”之名批量删除远端开发机目录——隔离只是本地拒收新活、撤销租约、把结果标记为不可信丢弃）。

### C8 · 凭证代理（auth-gateway）与跨机 Bundle 传输安全

#### C8.1 auth-gateway 凭证防劫持规则（`M5-XFR-03`）

- 网络位置：auth-gateway 默认绑定 **`127.0.0.1` 随机端口**（仅本 Runner 上的 omp 子进程访问；若跨机使用则同样强制 TLS 与绑定 token）。它**不暴露给公网或 tailnet**。
- 请求接收：
  1. 校验客户端 `Authorization: Bearer workstation-gw-<random>`（内存 Map 存 `sha256(token)` → `{ bindingId, modelAllowlist, budgetUsdCents, spentUsdCents, expiresAt }`）。token 只在内存映射，per-binding 独立签发，binding 结束/close 时吊销并删除临时 `models.yml` 文件。`maxConcurrency` 默认 4、队列上限 16、单请求超时 `requestTimeoutMs = 120_000`。
  2. **上游 URL 绝对不可由请求控制**：网关出站 base URL = 启动时本地配置 `upstreamBaseUrl` 解析出的 `origin`（必须 ∈ `allowedUpstreamOrigins` 白名单，默认就是 `{ new URL(upstreamBaseUrl).origin }`；非 loopback 必须 `https:`）。从请求中解析 `model` 与 body，但**忽略/拒绝一切 URL 覆盖输入**：包括请求 header `x-base-url`、`x-api-base`、`anthropic-base-url`、`openai-base-url`，body 中的 `baseUrl`、`apiBase`、`endpoint`、`upstream` 字段（`.strict()` 白名单挑选允许字段转发给上游 API 参数，如 `model`、`messages`/`input`、`max_tokens`、`stream`、`temperature`、`tools` 等标准模型字段，**不认识的自定义网关控制字段一律不转发**）。
  3. **出站 path 白名单**：只允许精确路径（或精确前缀模板）：`/v1/messages`、`/v1/chat/completions`、`/v1/responses`（按 provider 类型固定其一或配置白名单）。拼接方式：解析请求 URL 的 `pathname`，检查 `pathname` 等于白名单路径之一（**拒绝以 `//` 开头、拒绝包含 `..`、拒绝请求里出现的完整 `http://...` 绝对形式 request-target**——Node `http` server 对 absolute-form request-target 要显式检查拒绝，防 HTTP proxy 式开放转发！）。
  4. **转发凭证与头清洗**：构造新的出站 headers 对象：先复制必要的 `content-type`、`accept`（SSE 则 `text/event-stream`），**删除所有** `authorization`、`x-api-key`、`proxy-authorization`、`cookie`、`host`、`origin`、`x-forwarded-*`；然后写入 `credentialProvider()` 返回的真实上游凭证（`headerName` 只允许 `'Authorization'` 或 `'x-api-key'`）。出站 `fetch` 使用 `redirect: 'manual'`，收到 3xx 一律不自动跟随（非预期重定向返回 502 或原状态码且不带凭证跳走）。
  5. **响应脱敏**：对非流式 JSON body 与流式 SSE chunk 做**流式子串滑窗检查**（跨 chunk 边界也要能匹配：保留最近 `maxKeyLen - 1` 字节重叠窗口），若包含真实上游 key 字符串 → 替换为 `[REDACTED]`，记录安全审计（不记录原文）。同时把上游 `set-cookie` 响应头**丢弃不转发**给客户端。
  6. **预算熔断**：pre-check 估算超预算直接 429/402；post-check 从 usage 字段累计成本，达硬顶后拒绝该 binding 新请求；客户端断开立即 `AbortController.abort()` 上游连接，不空跑烧钱。

#### C8.2 跨机 WorkspaceBundle 安全导入（`M5-XFR-01`）

- **导入目标目录限制**：`importWorkspaceBundle` 的 `targetDir` 由 Runner 本地调度器根据任务 ID 在本地登记的 workspace 根下生成（`path.join(allowedRoot, '.workstation-bundles', taskId)`），**不接受远程请求直接传入任意 `targetDir`**；导入前校验 `targetDir` 的最近已存在祖先 `realpath` 落在 `allowedProjectRoots` 内，且 `targetDir` 不存在或是空目录（防覆盖已有文件），权限 0700。
- **流式确定性 tar 解析（禁止全量读内存）**：`files.tar` 按 512 字节 header block 流式解析（自研解析器只做**读取**，写入器用固定 ustar 格式）：
  - 每个 entry 先校验 header  checksum（ustar 校验和）防传输损坏/畸形 header。
  - `typeflag` 白名单：**只允许 `'0'` 或 `'\0'`（普通文件）与 `'5'`（目录）**；其他一律拒绝（包括 `'1'` 硬链接、`'2'` 符号链接、`'3'`/`'4'` 字符/块设备、`'6'` FIFO、`'x'`/`'g'` PAX 扩展头中携带的 path/linkpath 覆盖——**PAX 扩展头也默认拒绝或严格不采信其 `path`/`linkpath` 键**，防止绕过 header 名字段检查！自研导出器只写纯 ustar 普通文件/目录 entry，因此导入器完全可以硬拒 PAX 头——极简、零解析歧义）。
  - `path` 校验：非空、长度 ≤1024；`path.isAbsolute(name)` 为 false；不含 `\`（反斜杠）、不含 `\0`、不匹配 `/^[A-Za-z]:/`（盘符）、按 `/` split 后**每个 segment 非空、不等于 `.` 或 `..`**（也拒绝前导 `/` 与尾部多余 `/` 歧义，统一 POSIX 相对路径规范）。
  - `size` 为非负安全整数，单文件 `size ≤ maxFileBytes`（默认 `256 MiB` = `268_435_456`）；累计已读/写入文件数 ≤ `maxFiles`（默认 `50_000`）；累计声明与实际解压字节数实时累加，任一时刻超过 `maxTotalBytes`（默认 `2 GiB` = `2_147_483_648`）**立即中止读取并 destroy 流**，清理本次新建的临时文件与空目录（失败清理用精确本次创建的临时目录整体回收，不在共享目录里删未知文件）。
  - 写文件 flags `'wx'`（存在即失败），写入模式 `0o600`（目录 `0o700`，不采信 tar 里可执行位以外的 setuid/setgid 特殊权限位——`mode & 0o777`，屏蔽 setuid `0o4000`/setgid `0o2000`）；每个文件写完算 SHA-256 与 manifest 对应行比对。
- **导入后核验**：全部写完后对目标目录运行 `computeTreeHash` 与 manifest `treeHash` 比对，不一致整体失败清理；`commits.bundle` 用 `git clone`/`git fetch` 从本地 bundle 文件读取时同样带 git 安全参数（`-c core.hooksPath=/dev/null` 等），校验 bundle 内 commit 可达性与 `baseCommitSha` 存在。

### C9 · 出站 SSRF 守卫（`ssrf-guard.ts`）

凡服务端根据**任务配置、远端参数、证据/包元数据、Webhook/通知 URL 或外部引用**发起出站 HTTP(S) 请求的地方，统一使用 `safeOutboundFetch` / `assertSafeOutboundUrl`（模型上游 API 调用除外——模型上游走 C8 锁死的 origin 白名单）。M5 首版把守卫库与测试交付并导出，供证据外链/包下载/后续 webhook 与 MCP 远程 OAuth 元数据抓取统一调用。

- **BlockList 拦截网段（IPv4 + IPv6，显式传入 `net.BlockList`）**——以下规则经本机 Node v24.19.0 **逐条实测验证**，特别区分了 IPv4-mapped 与 IPv4-compatible 两种容易混淆的 IPv6 形式：

  - **IPv4 规则**（`addSubnet(cidr, prefixLen, 'ipv4')`）：`0.0.0.0/8`、`10.0.0.0/8`、`100.64.0.0/10`（CGNAT，含 Tailscale IP 段与部分云厂商内部地址段；防止 SSRF 顺手扫同 tailnet 其他主机管理端口）、`127.0.0.0/8`、`169.254.0.0/16`（链路本地 + `169.254.169.254` 云元数据）、`172.16.0.0/12`、`192.0.0.0/24`、`192.168.0.0/16`、`198.18.0.0/15`、`224.0.0.0/4`、`240.0.0.0/4`。
  - **IPv6 规则**（`addSubnet(cidr, prefixLen, 'ipv6')`）：`::/96`（覆盖 `::` 未指定地址与 **IPv4-compatible IPv6** `::x.x.x.x` 形式——例如 `::7f00:1` 即 `::127.0.0.1`！实测 `BlockList` **不会**把 `::7f00:1` 解映射去匹配 IPv4 `127/8`，返回 `false` 会漏，加上 `::/96` 后立即 `true` 拦住；同时 `::/96` 首 96 位不含 `ffff` 故**不会**碰 `::ffff:...` 段）、`fc00::/7`（ULA 私网，含 `fd00:ec2::254` AWS IPv6 元数据）、`fe80::/10`（链路本地）、`ff00::/8`（组播）。
  - **IPv4-mapped IPv6（`::ffff:a.b.c.d`）处理铁律（实测证据）**：
    - 只配 IPv4 规则时：`bl.check('::ffff:127.0.0.1', 'ipv6')` → **`true`**（BlockList 内建解映射到 IPv4 `127.0.0.1` 后命中 `127.0.0.0/8`）；`bl.check('::ffff:8.8.8.8', 'ipv6')` → **`false`**（公网映射地址不被误伤）。
    - **禁止显式添加 `::ffff:0:0/96`（或写作 `::ffff:0.0.0.0/96`）**：实测一旦加它，`bl.check('::ffff:8.8.8.8', 'ipv6')` 变成 **`true`**——会把所有公网 IPv4 的 IPv6 映射形式一网打尽，造成误杀！
  - 以上行为由 `M5-SEC-03` 单测固定断言（包含 `::ffff:127.0.0.1` 拒、`::7f00:1` 拒、`::ffff:8.8.8.8` 公网映射不误杀三条同时断言）。

- **执行流程（`assertSafeOutboundUrl` 与 `safeOutboundFetch`）**：

```text
输入 rawUrl 与 opts
  │
  ├─1. u = new URL(rawUrl)   （WHATWG 解析自动把 0x7f000001 / 2130706433 / 0177.0.0.1 归一为 127.0.0.1）
  │      解析抛错 → SSRF_URL_INVALID；协议非 https: 时，仅当 opts.allowHttpLoopback===true 且最终解析 IP 全为 loopback 才放行 http:，否则拒（拒 file:/gopher:/data:/javascript:/ftp:）
  │
  ├─2. 检查是否命中 opts.allowlistHosts（精确小写 host 全等，或显式以 "." 开头的后缀如 ".example.com" 要求 host.endsWith(".example.com") 且 host !== "example.com"）
  │      注意：禁止裸 host.endsWith("example.com")（那样 badexample.com 也会命中！）
  │      若命中白名单 → 协议检查仍生效；私网/loopback 豁免（用于用户显式声明信任的内部 GitLab/API 域名）→ 跳到步骤 5 对该 host 做 DNS 解析拿 pinned IP
  │
  ├─3. 非白名单主机：host = u.hostname 去掉首尾 '[' 与 ']'；若 net.isIP(host) !== 0：
  │      family = net.isIP(host) === 6 ? 'ipv6' : 'ipv4'；blockList.check(host, family) 为 true → 立即抛 SSRF_BLOCKED_ADDRESS
  │      pinnedAddresses = [{ address: host, family }]
  │      若 host 是域名：dnsLookup(host, { all: true, verbatim: true }) 取全部 A/AAAA → 结果为空拒；逐个过 blockList，任一命中立即整域拒绝
  │      pinnedAddresses = 全部已验证 IP 去重列表（若 >16 个记录只取前 16 个，避免无限 pinned 列表）
  │
  ├─4. 若 allowHttpLoopback 分支：额外确认 pinnedAddresses 每个地址均为 loopback（127.0.0.0/8 或 ::1）
  │
  └─5. 返回 { url: u, pinnedAddresses }（供调用方校验或供 safeOutboundFetch 继续）

safeOutboundFetch 循环（redirectCount 从 0 开始）：
  current = 上述 assertSafeOutboundUrl(当前 URL)
  用 node:https.request / node:http.request 发起请求：
    - hostname: current.url.hostname（去掉 []）、port: current.url.port 或默认、path: current.url.pathname + current.url.search
    - lookup: createPinnedLookup(current.pinnedAddresses)  ← 只返回 pinnedAddresses，绝不回调 DNS 再查（防 DNS TOCTOU）
    - servername: current.url.hostname（TLS SNI 仍用域名保证证书校验！IP 只是 connect 目标，证书仍按原域名验证，禁 rejectUnauthorized:false）
    - headers: 显式传入的业务 headers（不含敏感 cookie/token 除非用户显式配置且重定向不跨 origin），设 Host 为 current.url.host
    - timeout: 设置单次请求总计时器 timeoutMs（默认 15_000ms），到期 req.destroy(new Error('SSRF_TIMEOUT'))
  收到响应：
    - 若 status ∈ {301,302,303,307,308} 且 headers.location 存在：
        若 redirectCount >= maxRedirects（默认 3）→ destroy 流并抛 SSRF_TOO_MANY_REDIRECTS
        nextUrl = new URL(location, current.url.href)（解析失败拒绝）
        若 current.url.protocol === 'https:' 且 nextUrl.protocol === 'http:' 且非 allowHttpLoopback → 拒绝降级
        跨 origin 跳转时剥离调用方传入的 Authorization/Cookie 等业务凭证头
        redirectCount++；close 当前 res（res.resume() 丢弃数据）；回到循环顶部对 nextUrl 重新走完整步骤 1–5
    - 否则：
        status >= 400 或 2xx 同样适用响应大小限制：流式 for await 读取 chunk，total += chunk.byteLength，
        total > maxBytes（默认 5 * 1024 * 1024 = 5 MiB）→ res.destroy() 并抛 SSRF_RESPONSE_TOO_LARGE
        返回 { status, headers: 安全过滤后的 headers（剥 set-cookie 或按调用需要）, bodyBytes: Uint8Array }
```

- **接口签名（TypeScript，无新增外部依赖，只用 `node:url`/`node:net`/`node:dns/promises`/`node:http`/`node:https`）**：

```ts
export interface PinnedAddress { address: string; family: number }
export type DnsLookupAll = (host: string, opts: { all: true; verbatim: true }) => Promise<PinnedAddress[]>;
export interface SsrfGuardOptions {
  allowHttpLoopback?: boolean;
  allowlistHosts?: string[];
  dnsLookup?: DnsLookupAll;
  blockList?: InstanceType<typeof import('node:net').BlockList>;
}
export function createDefaultBlockList(): InstanceType<typeof import('node:net').BlockList>;
export function assertSafeOutboundUrl(rawUrl: string, opts?: SsrfGuardOptions): Promise<{ url: URL; pinnedAddresses: PinnedAddress[] }>;
export function createPinnedLookup(pinned: PinnedAddress[]): (hostname: string, options: unknown, callback: (...args: unknown[]) => void) => void;
export function safeOutboundFetch(rawUrl: string, init?: {
  method?: string; headers?: Record<string, string>; body?: string | Uint8Array;
  maxBytes?: number; timeoutMs?: number; maxRedirects?: number;
} & SsrfGuardOptions): Promise<{ status: number; headers: Record<string, string | string[] | undefined>; bodyBytes: Uint8Array }>;
```

- **测试铁律（`M5-SEC-03` `ssrf-webauthn.test.ts`）**：既用注入的 fake `dnsLookup` 做确定性单测（模拟第一次返回公网、第二次返回 `127.0.0.1` 的 TOCTOU 攻击，断言 `createPinnedLookup` 回调给出的 IP 永远是第一次已验证的公网 IP），也用**真实 `node:http` 在本机 `127.0.0.1` 随机端口起的 mock HTTP server** 验证 `safeOutboundFetch` 在 `allowHttpLoopback: true` 下能正常拿到 200、遇到 302 跳到 `http://169.254.169.254/` 时在**发出第二跳请求之前**就拦截、超 `maxBytes` 立即中止、`maxRedirects` 超限报错。`allowHttpLoopback` 只在显式开启且 IP 全为 loopback 时生效，因此测试绑定 `127.0.0.1` 不会触碰任何外网。

### C10 · 防篡改审计哈希链与 fail-closed 记录

#### C10.1 表与精确哈希公式（与 `M5-RAT-01` 契约逐字一致）

`remote_audit_log` 表列（`005_remote.sql` 预置）：
`id INTEGER PRIMARY KEY AUTOINCREMENT`、`ts`、`actor_principal_id`、`actor_account_id`、`auth_method`、`remote_ip`、`risk_class`（`low/medium/high`）、`action`、`target_kind`、`target_id`、`outcome`（`allow/deny/error`）、`detail_json`、`prev_hash`、`entry_hash`。

**`canonicalJson(v)` 定义**：对象键按 JS `Object.keys(v).sort()`（UTF-16 码元字典序，对 ASCII snake_case 键与 Unicode 码点序一致）递归排序，数组保持原顺序，`JSON.stringify` 原语（数字/字符串/null/boolean），不输出任何空格/缩进，UTF-8 编码。`undefined` 字段在构造对象前就已替换为 `null`（确保键集合固定为 12 个，绝不因可选字段缺省导致键数变化！）。

**写入算法 `AuditLogger.record(entry, db)`（必须在单写者 SQLite 连接上、`BEGIN IMMEDIATE ... COMMIT` 内执行）**：

1. 读尾行：`SELECT id, entry_hash FROM remote_audit_log ORDER BY id DESC LIMIT 1`。
   - 无行：`id = 1`，`prev_hash = '0'.repeat(64)`（64 个 ASCII `'0'`）。
   - 有行：`id = last.id + 1`，`prev_hash = last.entry_hash`。
2. 计算脱敏详情字符串：`detail_json = canonicalJson(redactAuditDetail(entry.detail ?? {}))`。
3. 构造 12 字段 `payload`：

```ts
const payload = {
  id,                                   // 显式单调 id（纳入哈希 → 删行/插行/重排都会暴露）
  ts,                                   // 毫秒时间戳整数（未传则注入 clock.now()）
  actor_principal_id: entry.actorPrincipalId ?? null,
  actor_account_id: entry.actorAccountId ?? null,
  auth_method: entry.authMethod ?? null,
  remote_ip: entry.remoteIp ?? null,
  risk_class: entry.riskClass ?? 'low',
  action: entry.action,
  target_kind: entry.targetKind ?? null,
  target_id: entry.targetId ?? null,
  outcome: entry.outcome,
  detail_json,                          // 注意：这里是字符串本身（已 canonical 的 JSON 文本），不是嵌套对象
};
```

4. 计算 `entry_hash = sha256Hex(prev_hash + '\n' + canonicalJson(payload))`（SHA-256 小写 hex，64 字符）。
5. 显式带 `id` INSERT 14 列并 `COMMIT`：

```sql
INSERT INTO remote_audit_log
  (id, ts, actor_principal_id, actor_account_id, auth_method, remote_ip, risk_class, action, target_kind, target_id, outcome, detail_json, prev_hash, entry_hash)
VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?);
```

#### C10.2 脱敏规则（`redactAuditDetail`）

- **敏感键匹配**：把键名转小写并去掉 `_`、`-` 后，若包含以下任一子串即把该值整体替换为字符串 `'[REDACTED]'`：
  `token`、`secret`、`password`、`passwd`、`authorization`、`cookie`（自动覆盖 `cookie` 与 `setcookie` 因为去掉了 `-`！）、`dpop`、`proof`（覆盖 `dpopProof`、`proofJwt`）、`privatekey`、`spki`、`credential`、`csrftoken`（去 `-` 后 `csrf-token` → `csrftoken` 亦中）、`apikey`、`sessionid`、`sessiontoken`。
  - 注意：键 `proof` 用于 DPoP proof 脱敏；普通业务字段若有合法非敏感 `proof` 名也不会造成安全问题（宁可多脱敏不可漏脱敏）。
  - **额外按值形态兜底扫描**：对字符串值检查是否形如 JWT（三段 `eyJ...` 开头的 base64url 以 `.` 分隔两段以上）或包含 `-----BEGIN ` 私钥 PEM 头，或长度 > 80 且看起来是 `workstation-gw-` 前缀 token → 即使键名不含敏感词也替换为 `'[REDACTED]'`（防业务把 token 放进 `message`/`note` 字段漏脱敏）。
- **URL query 剥离**：字符串值若以 `http://` 或 `https://` 开头且含 `?` → 只保留 `u.origin + u.pathname`（**query 里可能有 token、签名参数或邀请码**）。
- **尺寸与结构边界**：单字符串最多保留前 `512` 个字符（超长截断追加 `'…[truncated]'` 但总长仍 ≤512）；数组最多保留前 `50` 项；递归深度上限 `6`（超出替换为 `'[depth-limit]'`）；用 `WeakSet` 检测循环引用（重复引用替换为 `'[circular]'`）。
- **失败安全**：脱敏函数本身包 `try/catch`，若输入含怪异 Proxy/getter 抛错 → 返回固定字符串 `'{"redactionError":true}'`，绝不因脱敏异常把原始对象 fallback 写库！

#### C10.3 Fail-closed 与降级矩阵

| 场景 | 审计写入失败时行为 | 理由 |
|---|---|---|
| `riskClass === 'high'` 的 mutation（`grantScopes`、撤销他人设备、绑新 Passkey、`runner.quarantine`/`resume`、`riskClass=high` 的 gate resolve、敏感证据批量导出） | **拒绝执行 / 回滚业务事务**（`runAuditedMutation` 与业务写同一 `BEGIN IMMEDIATE` 事务提交最佳；若业务 Port 不在同一 DB，则先写一条 `outcome: 'allow'` 执行意图审计成功落库后再执行业务，执行结果异步补记） | 不能允许“安全关键操作在审计系统故障时悄悄执行”（C10 fail-closed） |
| 认证失败的 deny 审计（爆破被拒、BOLA 越权被拒、Host/Origin 被拒） | 内存计数器 + 降级 stderr 摘要（只含 action/code/计数，不含原始 token/IP 隐私明文之外敏感物）；并对审计失败本身做采样告警 | 防日志/审计故障把“拒绝攻击者”的防线也卡死（可用性优先），且拒绝动作本身无需业务回滚 |
| 普通只读请求 allow 审计（`task:read` 列表查询） | 默认**只审计列表级摘要或采样**，详情查询/下载证据记审计；写失败降级 stderr 告警计数，不阻塞只读可用性 | 避免高频只读轮询产生海量审计行导致表膨胀 |

- **审计写入量控制（防审计表被正常流量冲爆）**：只对 mutation、认证事件（成功/失败）、越权拒绝、管理操作、高危读取（证据下载）写逐条审计；普通 `GET /api/v1/tasks` 轮询不写逐行审计（只计入指标 `metrics`），`GET /api/v1/events` SSE 建立连接时写一条 `sse.subscribe` 而非每推一帧写一条。这样审计写入速率有硬上界。

#### C10.4 在线校验与离线只读校验脚本（已在 `node:sqlite` 实测）

`M5-RAT-01` 导出 `verifyAuditChain(db, { fromId?, toId? }?)`：从 `fromId`（默认 1 或链首）读 `prev_hash`（若从中间锚点恢复则传入预期起始 `prev_hash`），逐行核对 `id` 连续、`prev_hash` 等于前一行 `entry_hash`、重算 `entry_hash` 一致，并断言 `canonicalJson(JSON.parse(detail_json)) === detail_json`（防止有人用等价但不同空白的 JSON 改写而不重算哈希的边角情况）。

**归档后的链校验锚点（支持 C11 保留期清理而不丢可验证性）**：在归档 cutoff（例如保留热数据 90 天，90 天前的审计导出为 gzip JSONL 存到 CAS 并生成签名/哈希清单 `archiveManifest`）时，把最后一条被归档审计的 `(archivedThroughId, lastArchivedEntryHash, archiveSha256, archivedAt)` 持久写入本地 KV 表（如 `001_core.sql` 已有的通用 meta/kv 表，或 `<stateDir>/audit-archive-anchor.json` 0600 文件）作为**新链首锚点**：后续在线 `remote_audit_log` 的第一行（`id = archivedThroughId + 1`）其 `prev_hash` 就等于 `lastArchivedEntryHash`。离线校验器支持 `--anchor-id N --anchor-hash HEX`（从锚点继续校验）与 `--archive-manifest <file>`（先校验归档文件整体 sha256 与 manifest 一致，再把归档最后一行 `entry_hash` 作为在线表首行期望的 `prev_hash` 串起来验）。这样**删旧行归档后链条逻辑上依然连续可验，且不需要把永久无限增长的审计堆在热 SQLite 主库里**。

离线 Runbook 脚本已在 Node v24.19.0 + `node:sqlite` 真实文件库上验证三种结果：干净库输出 `{"ok":true,"checked":3}`（exit 0）、篡改第 2 行 `detail_json` 报 `{"ok":false,"reason":"hash_mismatch","id":2}`（exit 3）、删除第 1 行报 `{"ok":false,"reason":"id_gap_or_reorder","id":2,"expectedId":1}`（exit 2）。脚本全文见 Runbook 第 6 节（使用 `process.argv[2]` 读 DB 路径——实测 `node script.cjs <db>` 下 `argv[1]` 是脚本自身路径）。

### C11 · 数据最小化、密钥生命周期与表容量控制（防巨型慢表）

#### C11.1 预置 `005_remote.sql` 11 张表的职责、索引与清理闭环

**为什么这些表都不会成为拖垮 SQLite 的“巨型慢表”**——按增长来源分类治理，且所有热查询与清理 SQL 均经 `EXPLAIN QUERY PLAN` 验证无 `SCAN`（`audit-architecture.mjs` 强制 8 条 005 查询检查 + `M5-SEC-02` 迁移测试复核）：

| 表名 | 主键 / 关键索引 | 增长来源与上界估算 | 保留与清理策略（执行归属） |
|---|---|---|---|
| `principals` | PK `id`；`UNIQUE(public_key_fingerprint)`；索引 `(account_id)`；部分索引 `(kind) WHERE revoked_at IS NULL` | 每台设备/Runner/人一行。单用户几十行，重度多设备团队几千行封顶；**软撤销不物理删** | 永久保留主体账本（体积极小）。由 `M5-SEC-02` 契约保证不存私钥与 token 明文 |
| `pairing_invites` | PK `token_hash`；`UNIQUE` PK；部分索引 `pairing_invites_live_expiry(expires_at) WHERE used_at IS NULL AND revoked_at IS NULL`；索引 `(created_by, created_at DESC)` | 活跃邀请受“每创建者 ≤4 个”硬上限约束！历史邀请靠定期物理清理，表内总行数稳定有界 | 已过期超 24h、或已 used/revoked 且创建超 7 天的行由 `M5-SEC-03` `purgeExpiredAuthRows` 分批小事务清理（`DELETE FROM pairing_invites WHERE rowid IN (SELECT rowid FROM pairing_invites WHERE expires_at < ? LIMIT 1000)` 走 `expires_at` 索引前缀/rowid 小批删除） |
| `remote_sessions` | PK `id`；`UNIQUE(token_hash)`；部分索引 `remote_sessions_active_exp(expires_at) WHERE revoked_at IS NULL`、`remote_sessions_active_idle(idle_expires_at) WHERE revoked_at IS NULL`；部分索引 `cnf_jkt`；索引 `principal_id` | 活跃会话受每 principal 订阅与登录频率约束，正常为几十~几千行；历史会话若不清会随年份缓慢增长 | **先清 `ws_tickets` 再清 session**（FK `ws_tickets.session_id → remote_sessions.id` NO ACTION 约束）：`M5-SEC-03` 清理器删除 `expires_at < now - 7*86400000`（过期超 7 天）或 `revoked_at IS NOT NULL AND revoked_at < now - 7*86400000` 的 session（分批 1000 行/批，删除前同事务先删这些 session 关联的残留 `ws_tickets`），活跃查询只走部分索引不受历史行影响 |
| `ws_tickets` | PK `ticket_hash`；部分索引 `ws_tickets_live_exp(expires_at) WHERE used_at IS NULL`；索引 `session_id` | TTL ≤30s！即使 1000 次/s 铸票，30s 窗口内也只有 3 万行，稳态极小 | 已用或已过期的 ticket 由 `purgeExpiredAuthRows` 按 `WHERE expires_at < ?` 分批小事务清理（默认每 ≤60s 跑一次，过期即清，表内常驻量 ≈ 速率 × 90s） |
| `dpop_replay_proofs` | PK `replay_key`；索引 `dpop_replay_expiry(expires_at)` | 仅在 mutation/要求 DPoP 的请求写一行，`expires_at = now + 90s`；若 100 req/s，常驻 ≈ 9,000 行（几 MB 以内） | **TTL 极短（90s）** + `purgeExpiredAuthRows` 分批 `DELETE ... WHERE rowid IN (SELECT rowid FROM dpop_replay_proofs WHERE expires_at < ? LIMIT 1000)`（走 `expires_at` 索引）清理，常驻行数严格受“速率 × 90s”约束，绝不无限累积 |
| `webauthn_credentials` | PK `credential_id`；部分索引 `(principal_id) WHERE revoked_at IS NULL` | 每设备 1–2 把 Passkey，行数极小 | 软撤销（`revoked_at`）保留审计溯源，不物理删；体积极小无性能压力 |
| `remote_resource_owners` | PK `(resource_kind, resource_id)`；索引 `(owner_account_id, resource_kind)` | 每任务/gate/证据一行，与主库 `tasks`/`gates` 同量级（**注意：证据若按 artifactSha256 记 owner 会随证据数量增长——冻结规则：`evidence` 归属直接用 `(resource_kind='task', resource_id=taskId)` 在查询时解析证据所属 `taskId` 再查 task 归属，避免证据文件数翻倍撑大 owner 表；`remote_resource_owners` 只为 task/gate/thread/session_binding 写行，或 evidence 行与 task 1:1 映射 taskId**——**定稿简化：对 evidence 鉴权时先经 Domain Port 解析 `evidence → taskId`（走主库 `evidence`/`artifact_links` 主键索引），再用 `kind='task', resourceId=taskId` 查 `canAccess`！**这样 `evidence` 不在 `remote_resource_owners` 重复建海量行，但表 CHECK 仍保留 `'evidence'` 枚举兼容小范围直接挂载） | 随任务生命周期清理：当任务软删/归档超期后，可由数据生命周期 sweep（`M1-DLC-01`/`M3-DMN-01` 周期任务后续挂接）按 `(resource_kind, resource_id)` 主键精确删除关联 owner/grant 行；首版任务量级下主键点查零压力 |
| `remote_object_grants` | PK `(resource_kind, resource_id, grantee_account_id)`；索引 `(grantee_account_id, resource_kind)` | 跨账号单对象授权，首版默认极少使用（0 或几十行） | `expires_at` 过期后查询自动忽略（`WHERE` 条件判断 `expires_at IS NULL OR expires_at > now`），过期行随主资源清理一并删除 |
| `remote_runners` | PK `principal_id`；索引 `(status, last_heartbeat_at)` | 每 Runner 一行（几台到几十台机器） | 永久保留注册与状态机记录，软下线改 `status` 不删行；体积极小 |
| `remote_audit_log` | PK `id INTEGER PRIMARY KEY AUTOINCREMENT`（rowid 自增）；索引 `ts`、`(actor_principal_id, ts)`；部分索引 `(risk_class, ts) WHERE outcome != 'allow'` | **唯一只增不减的大表候选**——若不限流不归档，按年累积可达数百万行 | 三重治理：① C10.3 控制写入源头（只记 mutation/认证/越权/管理事件，轮询 GET 与 SSE 帧不逐条写）→ 日常增量约几百~几千行/天；② 热表在线保留窗口默认 **90 天**，超期由生命周期任务先导出 gzip JSONL 归档包到 CAS（生成 SHA-256 manifest），再按 **`WHERE id <= ?` 主键范围分批删除**（`DELETE FROM remote_audit_log WHERE id IN (SELECT id FROM remote_audit_log WHERE id <= ? LIMIT 10000)`，按主键 B-tree 定位，无 `SCAN` 慢查询），每次最多删 10 万行防长事务阻塞主库，归档 cutoff 锚点 `(archivedThroughId, lastArchivedEntryHash)` 写入 C10.4 锚点文件保证链可验；③ 数据库文件膨胀治理配合既有 `M1-DLC-01` 快照/VACUUM 窗口机制，不在线自动 `VACUUM` 卡主线程 |
| `distributed_leases` | PK `resource_key`；索引 `expires_at` | 每把跨机写者租约一行（按任务/工作区 key），与并发任务数成正比（几十~几百行） | 过期行由 `M5-SCH-02` 租约 broker 抢占/清扫逻辑复用处理（本机租约表 `resource_leases` 已在 `001_core.sql` 有 `released_at` 部分索引治理） |

- **时间戳与索引纪律**：所有过期清理 SQL 的条件列必须命中上表索引或主键/rowid，且**带 `LIMIT` 分批子查询**（SQLite 支持 `DELETE ... WHERE rowid IN (SELECT rowid ... LIMIT ?)` 做有界删除）。`audit-architecture.mjs` 已对 8 条核心 `005` 查询跑 `EXPLAIN QUERY PLAN` 断言不含 `SCAN `。
- **`purgeExpiredAuthRows` 调度归属与周期**：由 `M5-SEC-03` 实现并导出，由 `M5-DMN-01` 在 `remote-composition.ts` 中注册定时器每 **60 秒**执行一次（`timer.unref()`，进程退出不被挂住），并在服务启动初始化后 5 秒先跑一次冷启动清理。函数内部用 `BEGIN IMMEDIATE` 分批执行（单批 1000 行、每张表单次最多 50 批即最多 5 万行，若积压更多留到下一轮 60s 后继续，绝不长时间持有写锁阻塞主业务）。执行时通过注入的 `db`（`SqliteDbLike` 接口）操作，不 import `@workstation/storage`。

#### C11.2 密钥与秘密生命周期

- **设备 Ed25519 私钥**：仅存本机 `<stateDir>/keys/`（目录 `0700`、文件 `0600`，tmp+rename 原子写）或 Keychain；**不进 SQLite 任何表**（`principals` 只存公钥 `public_key_jwk_json`/`public_key_fingerprint`）、不进 bundle、不进快照外发物（注意：本机数据备份快照若打包 `<stateDir>` 需排除 `keys/` 私钥目录或在备份清单中标明私有加密备份！与 `M1-DLC-01` `data.backup` 对齐：**默认数据快照只含 SQLite 账本与 CAS 引用，绝不打包 `keys/` 目录私钥 PEM**）。
- **session token / CSRF secret / ws ticket / invite secret**：生成均为 32B CSPRNG；DB 只存 SHA-256 hex；只在 HTTPS 响应或本机 UDS 响应中返回一次明文；内存中 session token 原文只在验证请求的瞬间做 sha256 比对后即弃（cookie 由浏览器自动携带，服务端 handler 不持有 token 原文列表，所以泄露内存 dump 也不易批量捞长期秘密——CSRF 原文同样只存浏览器 `sessionStorage` 与内存，服务端只存 hash）。
- **Tailnet Lock 与 tailnet 安全建议**：推荐用户在 tailnet 开启 Tailnet Lock（`https://tailscale.com/kb/1226/tailnet-lock`），防 coordination server 账号失陷被塞入陌生节点；开启前把现有节点全部签名、妥善离线保管 disablement secret（不放 tailnet 内机器上）；注意 Tailnet Lock 与 tailnet 的“新设备管理员审批”互斥关系（见调研篇 §3.9）。同时 ACL 在 Tailscale 管理后台限制只有主人的用户/设备标签可访问工作台端口。

#### C11.3 通知与外部共享最小化

- **推送通知默认 Hide previews**：未来移动推送/APNs/FCM 通知 payload 只含非敏感计数与跳转类型 `{ "kind": "gate_pending", "unread": 3 }`，**不含任务标题、代码 diff、文件路径、审批摘要文本**；用户点开通知后客户端经完整认证拉取详情（吸取 Paseo `SECURITY.md` 关于 Expo→APNs/FCM 不经 E2EE 的已知边界教训）。
- **导出证据/审计到外部**：远程下载证据走 `/api/v1/tasks/:id/evidence` 鉴权后实时流式返回（或绑定 session 的短时效 ≤60s 受控代理路由且撤销 session 立即不可再用），**不签发长期有效的裸 bearer asset URL**（加严于 T3 的 signed asset URL 已知撤销窗口）。

### C12 · 安全测试门禁、供应链锁版与治理流程

#### C12.1 安全测试矩阵（C1–C12 → 必过测试与负责/验证任务）

| 控制 | 单元/契约测试任务 | 集成/E2E 测试任务 | 必过的核心断言（摘要） |
|---|---|---|---|
| C1 暴露门禁 | `M5-WAP-01` | `M5-DMN-01`、`M5-E2E-01` | `authMode:'none'`（TCP）拒启动；`funnel` 拒启动；`serve` 无 cookie 仍 401；非 loopback 无 TLS 拒启动；UDS 0700/0600 权限断言 |
| C2 Host/Origin/CSRF/CSP/Cookie/限流 | `M2-WEB-01`、`M5-RAT-01` | `M5-WAP-01`、`M5-E2E-01` | 伪造 Host（含后缀欺骗）403；`Origin: null` 403；缺 CSRF 403；`text/plain` 415；CSP 含 `frame-ancestors 'none'`；cookie 串精确匹配 `__Host-` 模板；`127.0.0.1` 连续失败 5 次封 15min；源码无 User-Agent 信任分支 |
| C3 邀请码 / Ed25519 challenge / WebAuthn | `M5-SEC-01`、`M5-SEC-03` | `M5-WAP-01` | 32B/10min/活跃≤4/attempts≤5/scopes 子集；20 并发恰 1 成功；统一错误码；audience/role 跨用验签失败、nonce 单次；WebAuthn 错 origin/rpId/过期 challenge/复用 challenge/UV 缺失/`signCount` 回退拒并自动吊销 |
| C4 DPoP / ws_tickets / TLS | `M5-SEC-03` | `M5-PRO-01`、`M5-DMN-01`、`M5-E2E-01` | RFC 9449 十二条逐条独立负向测试；先验后消费防预烧 `jti`；合法 proof 二次重放拒；`ath`/`jkt` 不符拒；`ws_ticket` 二次升级失败、>30s 失效、URL query token 无效；源码无 `rejectUnauthorized:false`/`NODE_TLS_REJECT_UNAUTHORIZED` |
| C5 Scope/ABAC/step-up/BOLA/BOPLA | `M5-SEC-02`、`M5-SEC-03` | `M5-WAP-01`、`M5-E2E-01` | `DEFAULT_REMOTE_SCOPES` 只读三件套；高危 gate 需 `gate:resolve:high`+5min step-up；step-up 跨 action/跨 session 搬运拒、>5min 过期拒；跨账号 BOLA 404 与真不存在逐字节一致、无主资源远程不认领；`.strict()` 拒 `actorPrincipalId`/`scopes`；响应不含内部绝对路径；撤销/`authz_version` 变更 ≤5s 断 SSE/WSS |
| C6 远程方法面白名单 | `M5-SEC-02` | `M5-DMN-01` | `isRemoteMethodAllowed` 对白名单 9 项 true、其余全 false；`REMOTE_FORBIDDEN_METHOD_PATTERNS` 样例全 false；远程 WSS `cmd` 调白名单外方法返回拒绝且未触达内部 handler；本机 `router.methods()` == `registry` 自检仍通过 |
| C7 Runner 双向零信任与隔离 | `M5-RUN-03`（集成测试于 Runner 启动测试） | `M5-E2E-01` | `aud='workstation-control'` token 在 Runner 拒；非 `RUNNER_ALLOWED_METHODS` 拒；cwd/realpath 越出 `allowedProjectRoots`（含 symlink 逃逸）拒；子进程 env 无 `SSH_AUTH_SOCK`/`NODE_OPTIONS`/`GIT_CONFIG_*`；git argv 含 `-c core.hooksPath=/dev/null` 且恶意 hook 不执行；Runner enroll token 不走 Web `session/exchange` |
| C8 auth-gateway 与 Bundle | `M5-XFR-03`、`M5-XFR-01` | `M5-E2E-01` | body/header `baseUrl` 覆盖无效且第二个 mock server 零收到请求；`//evil.com` 路径拒；跨 origin 3xx 不跟随；上游回显真 key 被 `[REDACTED]`；tar 含 `../`、绝对路径、symlink/硬链接/PAX path、超 2GiB/5万文件 bomb 拒且根外零文件 |
| C9 SSRF 守卫 | `M5-SEC-03` | （M5 后续消费方集成测试调用） | 云元数据 `169.254.169.254`、RFC1918、`0x7f000001`/`2130706433`/`0177.0.0.1`、IPv4-mapped `::ffff:127.0.0.1` 与 compatible `::7f00:1` 全拒；公网 `::ffff:8.8.8.8` 不误杀；DNS 混合记录拒；302 跳内网拒且不发出请求；超 `maxRedirects`/`maxBytes`/`timeoutMs` 拒；DNS TOCTOU pinned lookup 不重查 |
| C10 审计哈希链与 fail-closed | `M5-RAT-01` | `M5-E2E-01` | 连写 N 条 `verifyAuditChain` ok；改 `detail_json`/改 `ts`/删中间行/换行序全部检出并返回精确 `brokenAtId`；脱敏键与 JWT/PEM/URL query 不漏 token；`riskClass:'high'` 审计 INSERT 抛错时业务 `run` 未执行 |
| C11 清理与生命周期 | `M5-SEC-02`（迁移）、`M5-SEC-03`（清理） | `M5-DMN-01` | `001`+`005` 重复迁移幂等、39 张逻辑表（含 001 的 28 张）、FK=0、`integrity_check=ok`；`purgeExpiredAuthRows` 只删过期行且 SQL 无 `SCAN`；清理旧 session 前先删其 `ws_tickets` 不触发 FK 违约；审计分批删除不触发长事务 |
| C12 总门禁与混沌 | 上述全部 | `M5-E2E-01` + `scripts/plan/audit-architecture.mjs` | 默认离线 `node test-e2e/m5/run-local-chaos.mjs` 含全部 6 类安全负向场景且连续 3 次通过；`node scripts/plan/audit-architecture.mjs` 输出 `0 issues`；HTML 流程图 `remote-security-defense` 几何/剧本/任务引用校验通过 |

#### C12.2 供应链与依赖锁版纪律

- `packages/web-remote/package.json`（`M5-WAP-01` 独占创建）中第三方运行依赖精确锁版：`"jose": "6.3.1"`、`"@simplewebauthn/server": "14.2.1"`（精确版本字符串，无 `^`/`~`；workspace 内部包用 `workspace:*`）。
- `packages/protocol/package.json` 的 `ws` 依赖由 `M5-PRO-01` 声明，后续实施时锁定安装版本并提交 lockfile；CI 使用 `pnpm install --frozen-lockfile`。
- 不引入完整 Web 框架（Express/Fastify/Hono 均不需要，Node `node:http`/`node:https` 足够且攻击面最小）；不引入 Passport/Auth0 SDK（直接 WebAuthn + Passkey 比 OAuth 跳转链更短更可控）。
- `new-package.mjs` 按 `plan/package-exports-contract.json` 预生成 `exports`（当前 **37 个包 / 419 个子路径**，`packages/web-remote` 8 个子路径全部预声明），后续任务不改 `package.json` 结构。

#### C12.3 安全评审与变更门禁

- 修改 `REMOTE_SCOPES` 默认值、`REMOTE_ALLOWED_METHODS`、`assertSecureRemoteExposure`、CSP/Cookie 字符串、限流阈值、step-up 窗口、git `-c` 安全参数、BlockList 网段中任意一项：必须同步更新 `interface-freeze.md` §13 + 本专篇 + 对应任务卡 `tests`/`acceptance`，并通过 `validate-and-render.mjs --check` 与 `audit-architecture.mjs`。
- 发现疑似安全漏洞时按 §2 表 triage：P0（未认证 RCE/越权写/凭证外泄）立即关闭远程监听（保留 UDS 本机可用）、吊销相关凭证、修复并跑安全负向回归后再开放。

---

## 6.（补充交叉索引）端到端安全时序与协议交互

### 6.1 主人首次手机远程配对 → 绑 Passkey → 高危审批完整时序

```text
本机 Mac (local-owner UDS)            workstationd / web-remote                主人 iPhone 浏览器
        │                                     │                                     │
        │ ws remote pair --scopes gate:read,task:read,evidence:read,gate:resolve │
        │──────── UDS RPC (uds-owner) ────────>│                                     │
        │  校验创建者 scopes ⊇ 请求 scopes；活跃邀请 <4                          │
        │  生成 32B token，DB 只写 sha256(token)（TTL=10min, attempts=5）        │
        │<─── 返回 https://wb.../#t=<token> ────│                                     │
        │                                     │                                     │
        │  用户扫码/点开链接（或 AirDrop）─────┼────────────────────────────────────>│ 浏览器 GET /（只含公开登录页 HTML+JS，CSP/XFO/nosniff 头）
        │                                     │<────────────────────────────────────│
        │                                     │  前端 JS 立即 history.replaceState 抹掉 #t=...（地址栏与历史不再含 token）
        │                                     │<── POST /api/v1/session/exchange ────│ body {token}（Host 白名单过、exchange 按 IP 限流 burst 5）
        │                                     │  BEGIN IMMEDIATE：                  │
        │                                     │   条件 UPDATE pairing_invites      │
        │                                     │   （used_at IS NULL, expires_at>now,│
        │                                     │    attempt_count<max_attempts）     │
        │                                     │   changes==1 → 建 principal（account_id=主人 A_owner）│
        │                                     │   建 remote_sessions（默认 scopes=邀请默认∩请求=只读三件套 + 本次 invite 指定 scope）│
        │                                     │  COMMIT                            │
        │                                     │─── 201/200 + Set-Cookie: __Host-workstation_session=... ────────>│
        │                                     │    { principalId, accountId, scopes, csrfToken }        │  csrfToken 存内存/sessionStorage
        │                                     │                                     │
        │  （若需高危审批权限/长期方便登录）     │<── POST /security/webauthn/register/options ──────────│
        │   本机 owner 批准绑定窗口 或 已有     │   校验：首次配对 owner 确认窗口（TTL 内）或已有 session│
        │   step-up session ─────────────────>│   + securityOps 生成注册 options（challenge 存服务端，TTL≤2min）
        │                                     │── 返回 PublicKeyCredentialCreationOptions ──────────>│
        │                                     │<── POST /security/webauthn/register/verify ───────────│  Touch ID 签名 attestation
        │                                     │  验 origin/rpId/UP/challenge 单次 → 写 webauthn_credentials（sign_count）
        │                                     │  写审计（auth_method='webauthn'，riskClass='high'）   │
        │                                     │                                     │
        │  【后续高危 gate（riskClass=high）】 │                                     │
        │                                     │<── POST /security/step-up/challenge ─────────────────│
        │                                     │── 返回 assertion options（userVerification:'required'）>│
        │                                     │<── POST /security/step-up/verify ─────────────────────│  Touch ID UV assertion
        │                                     │  verifyAuthenticationResponse 通过 + signCount 严格递增│
        │                                     │  → UPDATE remote_sessions SET last_step_up_at=now     │
        │                                     │  → 签发 HMAC step-up token（绑定 sessionId+actionKey，exp≤5min）│
        │                                     │                                     │
        │                                     │<── POST /api/v1/gates/:id/resolve ───────────────────│ Cookie(__Host-) + X-CSRF-Token + Origin + JSON CT + Idempotency-Key + DPoP proof（若已绑 cnfJkt）
        │                                     │  ① C2 Host/Origin/CSRF/CT 检查通过                    │
        │                                     │  ② C4 verifyDpop（若 cnfJkt 非空）→ 12 条全过后原子写 jti│
        │                                     │  ③ C5 BOLA：gate 归属 account_id == session.accountId  │
        │                                     │  ④ C5 ABAC：riskClass=high → 查 gate:resolve:high scope│
        │                                     │     且 now - last_step_up_at ≤ 5min                   │
        │                                     │  ⑤ Idempotency-Key = sha256(principalId + ':' + key)  │
        │                                     │  ⑥ AuditLogger（BEGIN IMMEDIATE 哈希链）与 resolveGate│
        │                                     │     幂等逻辑执行（actorPrincipalId 取自 session）       │
        │                                     │── 200 { resolution, gateId, revision } ──────────────>│
```

### 6.2 恶意网页 DNS Rebinding 攻击被拦截时序

```text
攻击者网页脚本 (在受害者浏览器中运行)      受害者本机 web-server / web-remote (127.0.0.1:P)
  │  fetch('http://attacker-rebind.example:P/api/v1/gates', { headers: { 'User-Agent': 'CustomBot/1.0' } })
  │  或带 credentials:'include' 试图借用 cookie
  ├───────────────────────────────────────>│
  │                                        │  ① C2 中间件第 1 步剥伪造转发头；第 2 步检查 Host:
  │                                        │     req.headers.host === 'attacker-rebind.example:P'
  │                                        │     不在 allowedHosts（仅 '127.0.0.1:P'/'localhost:P'/publicOrigin host）
  │                                        │  ② 直接返回 403 + Connection: close，User-Agent 字段从未被读取！
  │<───────────────────────────────────────┤  403 Forbidden（即使 DNS 已重绑定到 127.0.0.1 也到不了业务层）
  │  攻击者退而尝试直连 'http://127.0.0.1:P'：│
  ├───────────────────────────────────────>│  Origin: http://attacker-rebind.example:P（跨源）→ 403
  │                                        │  或无 Origin / Origin: null → 403
  │                                        │  或无 X-CSRF-Token / text/plain Content-Type → 403 / 415
  │                                        │  且连续失败 5 次后即使源 IP 是 127.0.0.1 也封禁 15min（防猜 token）
```

### 6.3 跨机 Runner 注册、重连与远程任务执行安全时序

```text
Runner B (Linux/Android, 独立密钥对)        Control workstationd                    Runner 本地 Policy / 文件系统 / Gateway
  │ 启动：loadOrCreateDeviceKey（0700/0600）   │                                     │
  │ 出站 wss://control:port/ws/runner         │                                     │
  │ （TLS1.3，校验 pin 的 Control CA/指纹）    │                                     │
  ├──────────────────────────────────────────>│ C2 限流（IP 未认证并发≤16、握手≤5s）  │
  │<── challenge{nonce, audience:'runner:B', exp} │                                 │
  │ sign(workstation-auth-v1\nrunner\nrunner:B\nnonce\nexp)│                                   │
  │ （若首次 enroll：附一次性 enroll invite token，仅走此 Runner 握手路径）          │
  ├──────────────────────────────────────────>│ C3 验签+audience+nonce 原子消费；enroll 原子消费 invite │
  │                                          │ 写/更新 principals(kind='runner') 与 remote_runners(reconciling)│
  │<─── 对账请求 / reconcile inventory ──────│                                     │
  │── 存活 session 列表 / receipts 对账 ─────>│ C7 fencing token 递增校验 → 对账完成置 online       │
  │                                          │                                     │
  │                                          │  派 iOS/Android 任务 → 选 Runner B（按 labels/allowed_projects 过滤）│
  │                                          │  下发 envelope{ commandId, method:'session.open', fencingToken, payloadHash, cwd: ref }│
  │<─────────────────────────────────────────┤                                     │
  │  ① 本地 FenceGuard：fencingToken 不小于已见最大值 │                                │
  │  ② method ∈ RUNNER_ALLOWED_METHODS        │                                     │
  │  ③ cwdRef 映射到本地路径 → realpath 落在本地 allowedProjectRoots 内             │
  │  ④ 本地 PolicyEngine 检查（不被 Control 参数覆盖）                               │
  │  ⑤ receipts BEGIN IMMEDIATE claimOrGet(commandId, hash, token)：重复命令直接返回缓存 result      │
  │  ⑥ spawn Agent env 白名单（无 SSH_AUTH_SOCK/NODE_OPTIONS/GIT_CONFIG_*），模型走 127.0.0.1 auth-gateway        │
  │  ⑦ 本地事件写 runner_event_spool 后上行（at-least-once + Control 游标去重）       │
  │                                          │  网络分区：旧 token 被拒 STALE_GENERATION；新 holder 拿更高 fencingToken │
  │                                          │  quarantine 只改状态不远程 kill/wipe；in-flight 标 interrupted_unknown  │
```

---

## 7. 安全默认部署矩阵（用户实际怎么部署最安全）

| 形态 | 网络拓扑 | 推荐级别 | 必配参数与行为 | 禁止事项 |
|---|---|---|---|---|
| **S0 · 纯本机开发/单人使用（默认）** | 本机 CLI/Tern 走 UDS；本机浏览器审批页绑 `127.0.0.1:0` | **★★★★★ 默认推荐** | UDS 目录 0700/socket 0600 免密 `local-owner`；`web-server`（M2 本机页）即使绑 loopback 也启用随机 token 兑换 + Host 精确白名单 + CSRF + Origin + loopback 限流；`web-remote` 不启动 | 不要把本机 `web-server` 端口直接转发到公网或 tailnet |
| **S1 · 个人多设备远程审批（手机/平板/另一台电脑）** | 走 tailnet：`tailscale serve` 将 `web-remote` 的 loopback 端口暴露为 `https://<mac>.<tailnet>.ts.net`；或绑 tailnet 网卡直连 TLS | **★★★★★ 强烈推荐** | ① `tailscaleMode: 'serve'`（**Workstation 校验自身认证不依赖 Serve 免登**）；② `publicOrigin = 'https://<mac>.<tailnet>.ts.net'`（https）；③ `authMode` 开启 WebAuthn（RP ID 配 `<mac>.<tailnet>.ts.net`），首次配对在本机 UDS 用 `workstation remote pair` 生成 10min 邀请码扫码；④ 默认只读三件套，主人显式加 `gate:resolve`；⑤ 客户端会话 DPoP 绑定（WebCrypto 非导出密钥存 IndexedDB）；⑥ tailnet 后台 ACL 仅放主人设备 + 建议开 Tailnet Lock | **禁开 `funnel`**（代码硬拒）；禁把 Serve 当“已认证用户”免登；禁共享主人账号给不信任的人（要分享只开 `remote_object_grants` 单对象或另建独立 `account_id`） |
| **S2 · 跨机 Runner 执行（Mac Control + Linux/Windows/另一台 Mac Runner）** | Runner 主动**出站** WSS 连 Control（无需 Runner 开公网入站端口）；同 tailnet 直连 `wss://<mac>.<tailnet>.ts.net:<wssPort>/ws/runner` | **★★★★★ 推荐** | ① Runner `--control-url wss://...`（非 loopback 必须 wss）；② TLS 校验强制（自签 CA 用 `--ca-file`/配置 pin，禁关校验）；③ Runner 首次用 `--enroll-token-file`（0600，读完删）完成 `runner:enroll`，之后纯设备 Ed25519 challenge；④ Runner 本地配置 `allowedProjectRoots` 与本地 Policy 上限；⑤ 模型 key 只配在 Runner 本地 auth-gateway `credentialProvider`（或环境变量给网关进程），Agent 子进程只拿 per-binding 网关 token；⑥ SSH 引导时 `ForwardAgent=no` | 禁把 Runner 监听端口直接暴露公网；禁在 Runner 上配 `SSH_AUTH_SOCK` 转发给 Agent；禁传用户 Web token 给 Runner 用 |
| **S3 · 公网 VPS / 公网直连（无 tailnet 场景）** | `workstationd` 部署在有公网 IP 的机器上，`node:https` 直终结 TLS1.3 或用 Caddy/Nginx 受信反代 | **⚠️ 不推荐除非必要**（若必须，硬标准全部强制） | ① 公网域名 `publicOrigin = 'https://ws.example.com'`；② `trustedProxyCidrs` 精确填反代 CIDR（若反代与本服务同机则填 `127.0.0.1/32` 与 `::1/128`），且反代配置必须覆写（不是 append）`X-Forwarded-For` 与删除 `Tailscale-*`；③ **强制 WebAuthn Passkey 为唯一人工登录方式**（关闭纯密码登录与长期有效邀请码滥用，邀请码 TTL 压到最小）；④ DPoP 强制开启；⑤ 默认只读 scope，高危一律 step-up；⑥ 防火墙安全组只放 443（SSH 限管理 IP 或仅 tailnet），fail2ban/云防护可选叠加；⑦ 定期跑审计链校验与外发告警 | **仍硬禁 `funnel`**；禁自签证书跳验证给浏览器（用 Let's Encrypt 等公信证书）；禁裸 `0.0.0.0` 无 TLS 监听 |

---

## 8. 与既有架构和冻结契约的一致性（不破坏已有分层与体验）

1. **不改动 `001_core.sql` 的 28 张核心表**，远程域全部 11 张新表集中在预置的 `005_remote.sql`（逻辑表总数由 28 → **39**，`audit-architecture.mjs` 硬编码断言 001 为 28、001+005 合计为 39）。迁移账本唯一由 `@workstation/storage` `runMigrations` 管理；`M5-SEC-03` 只发 DML（`INSERT`/`SELECT`/`DELETE`）绝不发 DDL。
2. **分层与依赖方向不变**：
   - `packages/contracts/src/control/remote.ts`（`M5-SEC-02`）只 import `zod`（contracts 零内部依赖红线）；`registry.ts` 由 `M5-DMN-01` 统一合并 `remote` 组并保持启动 `router.methods() === registry` 自检。
   - `packages/protocol`（`M5-SEC-01`、`M5-RAT-01`）只用 `node:crypto` 与 `node:sqlite` 类型，不改 `protocol/package.json`（`ws` 依赖归 `M5-PRO-01`）。
   - `packages/web-remote` 的 `allowedDependencies` 保持 `["@workstation/contracts", "@workstation/web-server"]`（已在 `plan/package-layers.json`）：`M5-SEC-03` 用最小结构化 `SqliteDbLike` 接口不 import `@workstation/storage`；`M5-WAP-01` 通过 `authVerifierPort`/`securityOps`/`resourceAcl` 注入调用 `M5-SEC-03` 能力而不 import 后序文件，组合根 `M5-DMN-01`（`apps/workstationd` 允许依赖全部内部包公共子路径）负责最终接线。
3. **单一前端与路由常量不漂移**：Web 前端仍是零依赖纯 `.js` ESM 的 `clients/web`（无 React/Vite/Electron）；`WEB_API_ROUTES` 7 键保持唯一 HTTP 业务路径源，`REMOTE_WEB_ROUTES` 为其别名（`clients/web/src/api.js` 的 `WEB_API_PATHS` 与 `WEB_API_ROUTES` 集合相等断言不受影响）；安全专用端点放在独立常量 `REMOTE_SECURITY_ROUTES`（7 键），若前端安全面板需要调用这些端点，在 `clients/web/src/api.js` 另导出 `WEB_SECURITY_PATHS`（值与 `REMOTE_SECURITY_ROUTES` 路径部分字面量对齐并由测试核对），**绝不塞进 `WEB_API_PATHS`** 破坏现有断言。`clients/web` 前端发请求统一封装：非 GET 自动附 `X-CSRF-Token`、`Content-Type: application/json`、`Idempotency-Key`（crypto.randomUUID 生成一次或按用户操作意图生成，重试复用同一个！），以及 DPoP proof（用 `jose`？浏览器端不装 `jose`——浏览器端用原生 **WebCrypto `subtle.sign`** 手写 JWS 或生成 ES256 JWT 的 base64url 拼接？注意：**禁止手写密码学签名库，但 JWS compact serialization 的组装 `base64url(header) + '.' + base64url(payload)` 再用 `crypto.subtle.sign('ES256'|'Ed25519', key, data)` 签名是 Web 标准做法，不含自定义密码学原语**。若未来引入浏览器 `jose` 也须保持零构建纯 ESM 兼容；首版 Web UI 主要走本机/同源会话，浏览器端 DPoP 签名器作为独立纯 `.js` ESM 小模块 `clients/web/src/dpop.js` 时用 **WebCrypto `crypto.subtle`**（标准 API，零第三方依赖、零自写密码学原语）：EC 密钥用 `generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify'])` 生成非导出私钥（`CryptoKey` 句柄可存 IndexedDB 供刷新后复用），JWS compact 格式只是 `base64url(headerJson) + '.' + base64url(payloadJson)` 字符串拼接后交给 `crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, privateKey, data)`。注意浏览器 WebCrypto ECDSA 直接返回 **IEEE-P1363 raw `R || S`（64 字节）**签名——这正是 JWS ES256 要求的格式（无需 DER 转换；只有 Node 默认 `crypto.sign` 输出 DER 才需转换）。
5. **与 PolicyEngine / ApprovalBroker 的关系**：远程 gate resolve 最终仍调用 `M2-POL-03` `resolveGate`（走 ApprovalBroker 幂等与 `GATE_ALREADY_RESOLVED` 语义），Workstation 远程安全层只是在它**前面**加认证、scope/ABAC、step-up、BOLA、幂等键规范化与审计，不旁路审批状态机本身。
