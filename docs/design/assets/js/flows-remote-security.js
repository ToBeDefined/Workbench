// Remote security zero-trust pipeline: C1-C12 defense layers from edge exposure to cross-machine runner execution.
globalThis.WORKSTATION_FLOWS = globalThis.WORKSTATION_FLOWS || [];
globalThis.WORKSTATION_FLOWS.push({
  id: 'remote-security-defense',
  group: 'remote',
  title: '远程控制安全第一：零信任入口、凭证防伪与跨机执行全链路防线',
  shortTitle: '远程安全防线全链路',
  badge: '安全第一',
  lead: '面向 Ray/Ollama/MCP DNS rebinding、OpenClaw 配置投毒与 Serve 漏认证等真实漏洞设计：任何非 UDS 连接都依次穿过 C1 暴露门禁、C2 浏览器与限流防线、C3/C4 认证与 DPoP 防伪、C5/C6 最小权限/BOLA/方法白名单，最后进入本机 Policy 或 Runner 双向零信任执行域，全程由 C10 哈希链审计 fail-closed 兜底。',
  badges: ['TCP 永不免认证 · funnel 硬拒', '默认只读 scope · 高危 5 分钟 step-up', '盗 token 无 DPoP 私钥不可用', 'Runner 拒用户 token 透传'],
  width: 1960,
  height: 1448,
  groups: [
    { id: 'g-src', title: '① 调用者与威胁来源', x: 20, y: 16, w: 320, h: 1204, tone: '' },
    { id: 'g-edge', title: '② C1/C2 暴露与边界防线', x: 364, y: 16, w: 330, h: 1204, tone: 'warn' },
    { id: 'g-auth', title: '③ C3/C4 认证与凭证防伪', x: 718, y: 16, w: 350, h: 1204, tone: 'accent' },
    { id: 'g-authz', title: '④ C5/C6 授权门禁 → C7/C8/C9 执行域', x: 1092, y: 16, w: 848, h: 1204, tone: 'accent' },
    { id: 'g-audit', title: 'C10 审计链 · C11 容量治理 · C12 锁版', x: 20, y: 1240, w: 1920, h: 184, tone: 'warn' },
  ],
  nodes: [
    // ---- Col A: sources ----
    {
      id: 'src-web', x: 44, y: 80, w: 272, h: 88, title: '远程浏览器 / 手机 Web', sub: 'HTTPS · cookie + CSRF', icon: 'globe',
      desc: '主人在手机/第二台电脑浏览器打开远程审批页，经 fragment #t= 邀请码或 Passkey 登录，复用零依赖 clients/web 前端。',
      inputs: 'HTTPS 请求（Host / Origin / Cookie / JSON body）', outputs: '同源 /api/v1/* 请求与 SSE 订阅',
      invariants: ['invite token 只在 fragment，前端 history.replaceState 立即抹除', 'csrfToken 存内存/sessionStorage，不写 localStorage'],
      tasks: ['M5-WAP-01', 'M5-WUI-01'], ref: 'remote-security-architecture §6.1'
    },
    {
      id: 'src-evil', x: 44, y: 210, w: 272, h: 88, tone: 'bad', title: '恶意网页 / 爆破脚本', sub: 'DNS rebinding · CSRF · 猜邀请码', icon: 'alert-triangle',
      desc: '攻击者诱导主人打开恶意页面，把域名重绑定到 127.0.0.1，伪造 Host/Origin 或自定义 User-Agent 尝试调用本机端口。',
      inputs: 'Host: evil.example、Origin: null 或跨源、伪造 UA', outputs: '未认证恶意 HTTP/WSS 请求',
      invariants: ['源 IP 是 127.0.0.1 也不代表可信（loopback TCP 不豁免认证与封禁）', 'User-Agent 永不作为放行依据（Ray CVE-2025-62593 教训）'],
      tasks: ['M2-WEB-01', 'M5-WAP-01'], ref: 'remote-security-architecture §2 AT-01/AT-03'
    },
    {
      id: 'src-runner', x: 44, y: 340, w: 272, h: 88, tone: 'accent', title: '跨机 Runner 出站拨号', sub: 'wss:// · Ed25519 challenge', icon: 'cpu',
      desc: '远端 workstation-runner 主动出站连接 Control /ws/runner，无需公网入站端口；首次用 0600 enroll 文件兑换 runner:enroll 凭证，之后纯设备签名。',
      inputs: '出站 WSS + 设备密钥签名 + runner_generation', outputs: '认证后的 Runner Peer 通道',
      invariants: ['TLS 校验强制开启，禁 rejectUnauthorized:false / NODE_TLS_REJECT_UNAUTHORIZED=0', 'enroll secret 走 0600 --enroll-token-file 不进 argv'],
      tasks: ['M5-RUN-03', 'M5-PRO-01', 'M5-SEC-01'], ref: 'interface-freeze.md §8.3/§13.8'
    },
    {
      id: 'src-owner', x: 44, y: 470, w: 272, h: 88, tone: 'ok', title: '本机主人 CLI / Tern', sub: 'UDS · 0700 目录 / 0600 socket', icon: 'user',
      desc: '主人在 Mac 本机通过 UDS 管理控制，连接上下文由服务端显式打 channelKind="uds-owner" 标记。',
      inputs: '本机 Unix domain socket 连接（OS 权限边界）', outputs: 'local-owner 会话上下文',
      invariants: ['uds-owner 身份只在 UDS 上下文有效，绝不跨 WSS/SSE 转发', '绝不靠源 IP == 127.0.0.1 判定 uds-owner'],
      tasks: ['M0-DMN-01', 'M5-DMN-01'], ref: 'remote-security-architecture §1.3'
    },
    {
      id: 'src-thief', x: 44, y: 660, w: 272, h: 88, tone: 'warn', title: '持盗来 token 的攻击者', sub: '偷 cookie / token 异地重放', icon: 'key',
      desc: '攻击者通过浏览器恶意扩展、代理日志或 XSS 拿到某 session token 原文，拿到另一台机器/进程尝试直接使用或重放抓到的 DPoP proof。',
      inputs: '被盗 session token（无对应 DPoP 私钥）', outputs: '携带被盗 cookie 的伪造 API 请求',
      invariants: ['绑定 cnf_jkt 的 session 无有效 DPoP proof 一律 401，绝不回退纯 cookie', '合法 proof 原样重放第二次必撞 dpop_replay_proofs 主键'],
      tasks: ['M5-SEC-03', 'M5-WAP-01'], ref: 'remote-security-architecture §2 AT-04'
    },

    // ---- Col B: C1 / C2 ----
    {
      id: 'e-expose', x: 388, y: 80, w: 282, h: 88, kind: 'decision', tone: 'warn', title: 'C1 暴露门禁检查', sub: 'assertSecureRemoteExposure', icon: 'shield-check',
      desc: '启动与 reload 统一调用，覆盖全部暴露模式，禁止分散特判（OpenClaw #50630 Serve+mode none 漏网教训）。',
      inputs: 'bindHost / unixSocketPath / tls / publicOrigin / authMode / tailscaleMode', outputs: '通过或抛错拒绝启动',
      invariants: ['非 UDS 禁 authMode="none"（抛 INSECURE_EXPOSURE_REFUSED）', 'tailscaleMode="funnel" 硬拒（抛 FUNNEL_FORBIDDEN）', 'serve 模式仍需 Workstation 自身 session 认证且 publicOrigin 为 https'],
      tasks: ['M5-WAP-01', 'M5-DMN-01'], ref: 'interface-freeze.md §13.1'
    },
    {
      id: 'e-host', x: 388, y: 210, w: 282, h: 88, title: 'C2 Host 精确含端口白名单', sub: '防 DNS rebinding 第一硬墙', icon: 'globe',
      desc: '入口先剥伪造 X-Forwarded-* / Tailscale-* 头（仅 trustedProxyCidrs 内采信代理 IP，默认空集），再对 Host 做精确全等比对。',
      inputs: '原始 Host header（必须单值非缺失）', outputs: 'Host 匹配才进入后续管线',
      invariants: ['只允许 publicOrigin.host 或显式监听 host:port 精确相等', '禁 .endsWith / 通配 / Host.includes("localhost")', '不匹配返回 400/403 + Connection: close'],
      tasks: ['M2-WEB-01', 'M5-WAP-01'], ref: 'interface-freeze.md §13.4'
    },
    {
      id: 'e-origin', x: 388, y: 340, w: 282, h: 88, title: 'C2 Origin / CSRF / JSON', sub: 'Origin 必存 + X-CSRF-Token', icon: 'lock',
      desc: '非 GET/HEAD 请求必须同时通过 Origin 精确匹配（拒绝缺失与 null）、X-CSRF-Token 哈希常量时间比对、Content-Type 严格为 application/json。',
      inputs: 'Origin、X-CSRF-Token、Content-Type、Cookie', outputs: '跨站 simple request 无法穿透',
      invariants: ['Origin: null（sandbox iframe/data URL）一律 403', 'text/plain 或 form-urlencoded POST 一律 415', 'Idempotency-Key 必填（8..128），键含 sha256(principalId)'],
      tasks: ['M5-WAP-01', 'M2-WEB-01'], ref: 'interface-freeze.md §13.4'
    },
    {
      id: 'e-hdr', x: 388, y: 470, w: 282, h: 88, title: 'C2 Cookie 与 CSP 头矩阵', sub: '__Host-workstation_session · 禁内联脚本', icon: 'eye',
      desc: '生产固定 __Host-workstation_session cookie（Secure; HttpOnly; Path=/; SameSite=Strict 无 Domain），响应带完整 CSP 防 XSS 与点击劫持。',
      inputs: 'session 响应与 HTML/API 输出', outputs: '带安全响应头的响应',
      invariants: ['绝不发出不带 Secure 的 __Host- cookie（loopback 测试用 workstation_local_session）', 'CSP 含 frame-ancestors none / base-uri none / form-action self', 'X-Frame-Options: DENY + Referrer-Policy: no-referrer + no-store'],
      tasks: ['M5-WAP-01', 'M2-WEB-01'], ref: 'interface-freeze.md §13.4'
    },
    {
      id: 'e-rate', x: 388, y: 600, w: 282, h: 88, tone: 'warn', title: 'C2 限流与失败封禁', sub: 'AuthFailureTracker · 5 次封 15min', icon: 'zap',
      desc: 'token bucket 按 IP 与 principal/session 双维限流；exchange 连续失败 5 次封禁 15 分钟，loopback TCP 同样封禁；UDS owner 单独通道豁免。',
      inputs: '请求动作键 + 来源 IP（经 net.isIP 规范化）', outputs: '{ allowed, retryAfterMs }',
      invariants: ['exchange 10/min burst 5；连续失败 ≥5 次封 900_000ms', '未认证 WSS 并发每 IP ≤16、握手 5s 超时；单帧 ≤1MiB', '普通轮询 GET 不写逐行审计防表膨胀'],
      tasks: ['M5-RAT-01', 'M5-PRO-01'], ref: 'interface-freeze.md §13.4 限流表'
    },
    {
      id: 'e-uds', x: 388, y: 750, w: 282, h: 88, tone: 'ok', title: 'UDS local-owner 通道', sub: '本机可信 · 仍过 Router scope/Zod', icon: 'lock',
      desc: '本机 UDS owner 连接跳过远程防爆破封禁与远程方法白名单，保留本机流畅体验；但仍统一走 router.register 的 Zod 与 requiredScope 检查并写审计。',
      inputs: '0700/0600 Unix socket 连接（channelKind=uds-owner）', outputs: 'local-owner CallerScope',
      invariants: ['父目录非 0700 启动收紧并告警，socket 0600', 'local-owner 连接仍做参数 Zod 校验与输入大小上限'],
      tasks: ['M0-DMN-01', 'M5-DMN-01'], ref: 'remote-security-architecture §8.4'
    },

    // ---- Col C: C3 / C4 ----
    {
      id: 'a-invite', x: 742, y: 80, w: 302, h: 88, title: 'C3 一次性邀请码兑换', sub: '32B · TTL ≤10min · 活跃 ≤4', icon: 'key',
      desc: 'POST /api/v1/session/exchange 只收 { token }；在 BEGIN IMMEDIATE 内原子条件 UPDATE 消费并建 principal/session。',
      inputs: '邀请 token 明文（只算 sha256 比对）', outputs: '__Host-workstation_session cookie + csrfToken + 默认 scopes',
      invariants: ['WHERE used_at IS NULL AND revoked_at IS NULL AND expires_at > ? AND attempt_count < max_attempts', 'max_attempts=5；失败统一 INVITE_INVALID_OR_EXPIRED 防枚举', '创建者被撤销或降权时未消费邀请一并失效；拒 runner:enroll 邀请走 Web 兑换'],
      tasks: ['M5-SEC-01', 'M5-WAP-01'], ref: 'interface-freeze.md §13.3'
    },
    {
      id: 'a-chal', x: 742, y: 210, w: 302, h: 88, title: 'C3 Ed25519 设备挑战', sub: '域分隔签名 · nonce ≤120s 单次', icon: 'key',
      desc: '用 node:crypto 校验设备签名 workstation-auth-v1\\n<role>\\n<audience>\\n<nonce>\\n<exp>，绑定 audience 与 role 防跨场景重放。',
      inputs: 'nonce + 客户端 Ed25519 签名 + 公钥指纹', outputs: '设备 principal 身份',
      invariants: ['Control audience="workstation-control"，Runner audience="runner:"+id', '每台主机独立 keypair；私钥 0600/Keychain 不入 DB'],
      tasks: ['M5-SEC-01'], ref: 'interface-freeze.md §13.3'
    },
    {
      id: 'a-webauthn', x: 742, y: 340, w: 302, h: 88, title: 'C3 WebAuthn Passkey', sub: 'UV 强制 · signCount 防克隆', icon: 'user',
      desc: '用 @simplewebauthn/server@14.2.1 验证注册与断言，用于登录与 step-up 再认证，定位 NIST AAL2 级抗钓鱼（不虚标 AAL3）。',
      inputs: 'PublicKeyCredential response + 服务端 challengeKey', outputs: '验证通过 credential + last_step_up_at',
      invariants: ['origin 精确数组匹配（拒 .evil.com 后缀欺骗）+ rpIdHash + UV=1', 'challenge ≤120s 原子取出即删；signCount 回退拒并自动 revoked_at'],
      tasks: ['M5-SEC-03', 'M5-WAP-01'], ref: 'interface-freeze.md §13.3'
    },
    {
      id: 'a-sess', x: 742, y: 470, w: 302, h: 88, kind: 'store', title: 'C5 remote_sessions 实时校验', sub: 'revoked / 双 TTL / authz_version', icon: 'database',
      desc: '每次请求从 SQLite 校验 session 未撤销、未超绝对 TTL(≤8h)与 idle TTL(≤15min)，且 session.authz_version == principals.authz_version。',
      inputs: 'cookie token sha256 或已认证 challenge 会话', outputs: '绑定 sessionId/principalId/accountId/scopes/cnfJkt 的会话',
      invariants: ['principals.revoked_at 非空或 authz_version 不一致立即 401', '存量 session scopes 绝不因版本升级静默扩大'],
      tasks: ['M5-SEC-02', 'M5-WAP-01'], ref: 'interface-freeze.md §13.4'
    },
    {
      id: 'a-wsticket', x: 742, y: 600, w: 302, h: 88, title: 'C4 ws_tickets 一次性票据', sub: '≤30s · 单次 UPDATE 消费', icon: 'clock',
      desc: '浏览器 WSS 升级先用已认证 HTTPS（含 CSRF/Origin/DPoP）铸 ≤30s ticket，URL 绝不携带长期 token；消费票据只是换传输通道。',
      inputs: 'ticket 哈希（子协议/header 提交，不走 URL query）', outputs: '绑定原 session 的 WSS 连接',
      invariants: ['UPDATE ws_tickets SET used_at=? WHERE ticket_hash=? AND used_at IS NULL AND expires_at>? 须 changes=1', '升级后再查 session 未撤销，升级本身不授予额外权限'],
      tasks: ['M5-SEC-02', 'M5-PRO-01', 'M5-DMN-01'], ref: 'interface-freeze.md §13.5'
    },
    {
      id: 'a-dpop', x: 742, y: 730, w: 302, h: 88, tone: 'accent', title: 'C4 DPoP 十二条全验', sub: 'RFC 9449 §4.3 · jose@6.3.1', icon: 'shield-check',
      desc: '严格校验 ES256/EdDSA 白名单、无私钥 jwk、typ、htm、规范化 htu（忽略 query/fragment 且 origin 取自 expectedOrigins）、iat、nonce、ath 与 cnf.jkt。',
      inputs: 'DPoP header（恰好 1 个）+ method + htu + accessToken + session.cnf_jkt', outputs: '{ jkt, jti } 或抛 DpopError → 401',
      invariants: ['显式拒 alg=none 与 HS256/384/512 密钥混淆', 'session 绑 cnf_jkt 时缺 proof 或验签失败绝不回退纯 cookie', 'DPoP 只做 sender-constraining，仍须 session 有效'],
      tasks: ['M5-SEC-03'], ref: 'interface-freeze.md §13.5'
    },
    {
      id: 'a-replay', x: 742, y: 860, w: 302, h: 88, kind: 'store', title: 'C4 dpop_replay_proofs 去重', sub: '先全验通过后才原子 INSERT', icon: 'database',
      desc: 'replay_key = base64url(sha256(jkt + ":" + jti)) 为主键，仅在十二条全过后 INSERT，PK 冲突判 DPOP_REPLAY；TTL 90s 后由周期任务清理。',
      inputs: '已通过密码学验证的 (jkt, jti)', outputs: '首次允许 / 重放拒绝',
      invariants: ['绝不先 INSERT 占位再验签（防攻击者预烧受害者 jti）', '禁 INSERT OR REPLACE；单表单轮清理 ≤50×1000 行'],
      tasks: ['M5-SEC-03', 'M5-SEC-02'], ref: 'interface-freeze.md §13.5'
    },

    // ---- Col D-left: C5 / C6 gates ----
    {
      id: 'z-scope', x: 1116, y: 80, w: 300, h: 88, title: 'C5 Scope 最小权限匹配', sub: '默认只读三件套 · 禁 omnibus', icon: 'filter',
      desc: 'DEFAULT_REMOTE_SCOPES = [gate:read, task:read, evidence:read]，不再默认给 gate:resolve；task:control 仅存量兼容展开为 steer+interrupt。',
      inputs: 'session.scopes_json 与接口 requiredScope', outputs: 'scope 集合包含判定',
      invariants: ['精确字符串成员判断，禁 * / all / full-access，禁按 role 名分支', 'body 绝不接受客户端自报 scopes'],
      tasks: ['M5-SEC-02', 'M5-WAP-01'], ref: 'interface-freeze.md §13.6'
    },
    {
      id: 'z-abac', x: 1116, y: 210, w: 300, h: 88, kind: 'decision', tone: 'warn', title: 'C5 高危 ABAC + Step-up', sub: 'riskClass=high → scope + ≤5min UV', icon: 'clock',
      desc: 'gate:resolve 只批 low/medium gate；riskClass=high 必须同时具备 gate:resolve:high scope 与近 5 分钟 Passkey UV step-up（绑定 session+actionKey）。',
      inputs: 'gate 服务端 riskClass + session.last_step_up_at / step-up token', outputs: '允许进入归属与参数校验或 403',
      invariants: ['riskClass 取自服务端 gate 而非请求 body', 'step-up 窗口硬上限 300_000ms；HMAC 绑定 sessionId+principalId+actionKey'],
      tasks: ['M5-WAP-01', 'M5-SEC-03'], ref: 'interface-freeze.md §13.6'
    },
    {
      id: 'z-bola', x: 1116, y: 340, w: 300, h: 88, title: 'C5 BOLA 归属与授权', sub: 'account_id 隔离 · 跨账号 404', icon: 'user',
      desc: '主人的多台设备共享 account_id；不同账号默认隔离。有效权限 = session.scopes ∧（owner_account_id 相等 ∨ 未过期 remote_object_grants 覆盖动作）。',
      inputs: 'session.accountId + (resource_kind, resource_id)', outputs: '可见或统一 404（与不存在逐字节一致）',
      invariants: ['列表在 SQL WHERE 层过滤，禁全量查出后内存 filter', '无主资源仅 uds-owner 惰性认领，远程请求绝不认领', '证据归并所属 taskId 查归属，不每 artifact 建行'],
      tasks: ['M5-WAP-01', 'M5-DMN-01'], ref: 'interface-freeze.md §13.6'
    },
    {
      id: 'z-bopla', x: 1116, y: 470, w: 300, h: 88, title: 'C5 BOPLA 与预算边界', sub: '.strict() + DTO 白名单 + ceiling', icon: 'list',
      desc: '所有 body/query `.strict()` 拒额外字段；任务提交只收 projectRef 白名单 key 与服务端预算 ceiling 夹紧；响应手工 DTO 投影。',
      inputs: 'JSON body（≤256KiB）与 query 参数', outputs: '校验后的强类型参数与安全 DTO',
      invariants: ['拒 actorPrincipalId / scopes / cliPath / baseUrl / riskClass 注入', '响应禁 ...row 展开 DB 行（防泄露内部绝对路径）'],
      tasks: ['M5-WAP-01'], ref: 'interface-freeze.md §13.6'
    },
    {
      id: 'z-method', x: 1116, y: 600, w: 300, h: 88, kind: 'gate', tone: 'accent', title: 'C6 远程方法白名单', sub: 'REMOTE_ALLOWED_METHODS · 9 项', icon: 'shield',
      desc: '远程 WSS cmd 只放行 9 个 remote.* 方法；另配 REMOTE_FORBIDDEN_METHOD_PATTERNS 双保险。禁终端 exec、任意文件写、config.apply 改 cliPath、stdio 注册等。',
      inputs: '远程 cmd envelope.method', outputs: '允许转发或 METHOD_NOT_ALLOWED_FOR_REMOTE',
      invariants: ['未列入白名单一律 default-deny，即使存在于内部 registry', '远程永不开放修改监听/funnel/auth.mode 或自动 merge 的方法'],
      tasks: ['M5-SEC-02', 'M5-DMN-01'], ref: 'interface-freeze.md §13.7'
    },
    {
      id: 'z-router', x: 1116, y: 730, w: 300, h: 88, title: 'ControlRouter 统一入口', sub: 'router.register(spec, handler)', icon: 'layers',
      desc: '所有 RPC 经 router.register 统一做 requiredScope 鉴权、Zod 请求/响应校验与方法名查重；启动自检 router.methods() == registry。',
      inputs: '通过边缘白名单的调用', outputs: '调用固定 Domain Port（HTTP 无通用 method 透传）',
      invariants: ['严禁绕开 register 挂裸 handler', '远程 WSS 不暴露直接透传 method 到内部 router 的通用桥'],
      tasks: ['M5-DMN-01', 'M0-DMN-01'], ref: 'interface-freeze.md §12/§13.7'
    },
    {
      id: 'z-audit-in', x: 1116, y: 860, w: 300, h: 88, title: 'C10 AuditLogger 统一入口', sub: '深度脱敏 · 风险分级记录', icon: 'eye',
      desc: 'mutation、认证成败、越权 deny、管理与证据下载统一写审计；token/dpop/proof/cookie 键与 JWT/PEM 值替换 [REDACTED]，URL 剥 query。',
      inputs: 'actor、action、outcome、risk_class、detail', outputs: '脱敏后的规范 detail_json 与审计请求',
      invariants: ['脱敏异常 fallback 固定 {"redactionError":true}，绝不写原文', '普通只读轮询与 SSE 每帧不逐行写审计'],
      tasks: ['M5-RAT-01'], ref: 'interface-freeze.md §13.10'
    },

    // ---- Col D-right: execution domains ----
    {
      id: 'x-local', x: 1452, y: 80, w: 464, h: 88, tone: 'ok', title: '本机执行：Domain Service + PolicyEngine + ApprovalBroker', sub: '本机 Policy 不被远程参数关闭', icon: 'check-circle',
      desc: 'gate 审批最终调 M2-POL-03 resolveGate（actorPrincipalId 取 session，幂等冲突 GATE_ALREADY_RESOLVED），策略引擎仍在服务端本地强制裁决。',
      inputs: '已授权且过 BOLA/BOPLA 的领域调用', outputs: '领域结果或领域错误',
      invariants: ['远程不能调全局 A4/yolo 或关闭 policy-guard', '远端不可达绝不静默回退本机 loopback 执行'],
      tasks: ['M2-POL-03', 'M5-DMN-01'], ref: 'remote-security-architecture §8.5'
    },
    {
      id: 'x-sse', x: 1452, y: 210, w: 464, h: 88, tone: 'accent', title: 'SSE / WSS 事件流与 ≤5s 撤销断连', sub: 'account 过滤 + SubscriptionBudget 背压', icon: 'wifi',
      desc: '事件流按 account_id 与 remote_object_grants 过滤（无归属全局事件仅发 local-owner）；撤销/改权经内部广播 + ≤2s 兜底轮询 ≤5s 内关闭连接。',
      inputs: 'DomainEvent 流 + session.accountId', outputs: '按账号过滤的事件流；撤销 close(4401) / SSE 关闭帧',
      invariants: ['每 principal 并发订阅 ≤8，60s ≤20MB/2000 帧预算', '15s keepalive 注释帧不含敏感数据；支持 Last-Event-ID'],
      tasks: ['M5-WAP-01', 'M5-DMN-01', 'M5-PRO-02'], ref: 'interface-freeze.md §13.4/§13.6'
    },
    {
      id: 'x-runner-aud', x: 1452, y: 340, w: 464, h: 88, kind: 'decision', title: 'C7 Runner audience 隔离门', sub: "只认 aud = 'runner:'+ownRunnerId", icon: 'key',
      desc: 'Runner 收到命令先核通道与 audience：携带 aud="workstation-control" 的用户 Web token 在 Runner 一律拒绝，禁止 token passthrough（MCP 安全准则）。',
      inputs: 'Control WSS 已认证通道 + 命令 envelope（含 fencingToken）', outputs: '确认为授权给本 Runner 的指令',
      invariants: ['用户 token 不能冒充 Runner 上线，Runner 凭证也不能登 Web API', 'Control 公钥指纹非预期变化拒绝自动信任（防 MITM 换证）'],
      tasks: ['M5-RUN-03', 'M5-SEC-01'], ref: 'interface-freeze.md §13.8'
    },
    {
      id: 'x-runner-sandbox', x: 1452, y: 470, w: 464, h: 88, title: 'C7 Runner 本地围栏与凭证隔离', sub: '方法白名单 · realpath 根 · 无 ssh-agent · 禁 hooks', icon: 'shield',
      desc: 'Runner 本地二次执行 RUNNER_ALLOWED_METHODS（6 个 session.*）与本地 Policy；realpath 段边界检查限制在 allowedProjectRoots；子进程剥离 SSH_AUTH_SOCK 等危险 env。',
      inputs: '白名单内 session 命令 + 本地项目根配置', outputs: '受控 Agent/Job 子进程（最小权限 env）',
      invariants: ['本地 PolicyEngine 不可被远端关闭；fencingToken 过期拒 STALE_GENERATION', '剔除 SSH_AUTH_SOCK / NODE_OPTIONS / GIT_CONFIG_* / LD_PRELOAD / DYLD_*', 'git 固定 -c core.hooksPath=/dev/null -c protocol.ext.allow=never + GIT_TERMINAL_PROMPT=0'],
      tasks: ['M5-RUN-03', 'M5-RUN-01', 'M5-SCH-02'], ref: 'interface-freeze.md §13.8'
    },
    {
      id: 'x-remote-block', x: 1452, y: 600, w: 464, h: 88, tone: 'bad', title: '拒绝并告警：越界方法 / 越权 / 伪造入口', sub: '403 / 404 防枚举 / 429 / 401 + deny 审计', icon: 'x',
      desc: '所有被 C2–C6 拦截的请求统一进入拒绝路径：跨账号访问返回与真不存在一致的 404 防枚举；白名单外方法返回拒绝且绝不触达内部 handler。',
      inputs: '被拦截请求的非敏感元数据（不记原始 token）', outputs: '安全错误响应 + deny 审计记录',
      invariants: ['不给攻击者返回“资源存在但不归你”的 403 BOLA 预言机', 'DpopError 对外统一 401 + WWW-Authenticate: DPoP error="invalid_token"'],
      tasks: ['M5-WAP-01', 'M5-DMN-01'], ref: 'remote-security-architecture §C5/§C6'
    },
    {
      id: 'x-gateway', x: 1452, y: 730, w: 464, h: 88, tone: 'accent', title: 'C8 auth-gateway 凭证代理', sub: '锁死 upstream origin · 防 baseUrl 劫持与回显', icon: 'lock',
      desc: '模型真 API Key 只留在网关内存；upstreamBaseUrl 只取本地配置，拒客户端 baseUrl/x-base-url 覆盖；剥入站 Authorization 后注入真 key；上游回显真 key 子串替换 [REDACTED]。',
      inputs: 'omp per-binding workstation-gw-* 短期 token + 标准模型 body', outputs: '仅向白名单 origin+路径前缀发出的上游请求',
      invariants: ['拒 // 开头路径与绝对 request-target；跨 origin redirect 不跟随', '上游 3xx 不携带凭证跳转；set-cookie 不回传给客户端', '预算 pre/post 检查与硬熔断；客户端断开 abort 上游'],
      tasks: ['M5-XFR-03', 'M5-RAT-01'], ref: 'interface-freeze.md §13.8'
    },
    {
      id: 'x-bundle', x: 1452, y: 860, w: 464, h: 88, title: 'C8 WorkspaceBundle 安全导入', sub: '流式防 tar bomb · 拒链接/PAX · ≤2GiB', icon: 'box',
      desc: '流式 ustar 解析只收普通文件/目录 typeflag，拒硬/软链接、设备、PAX path 覆盖、绝对路径、..、盘符、NUL；累计解压字节/文件数实时限额，目标在本地根内。',
      inputs: 'files.tar + manifest + commits.bundle（来自 Runner 调度器隔离目标）', outputs: 'treeHash 与 manifest 一致的隔离工作区',
      invariants: ['maxTotalBytes ≤2GiB、maxFiles ≤50,000、maxFileBytes ≤256MiB 默认硬顶', '写文件 wx 且屏蔽 setuid/setgid；realpath 在 allowedProjectRoots 内'],
      tasks: ['M5-XFR-01', 'M5-RUN-03'], ref: 'interface-freeze.md §13.8'
    },
    {
      id: 'x-ssrf', x: 1452, y: 990, w: 464, h: 88, tone: 'warn', title: 'C9 出站 SSRF 守卫 safeOutboundFetch', sub: 'BlockList + DNS pin 防 TOCTOU + redirect ≤3', icon: 'globe',
      desc: '所有非模型上游的出站 URL 请求统一走 ssrf-guard：WHATWG URL 规范化、net.BlockList 拦私网/元数据/IPv4-mapped 与 compatible IPv6、全 DNS 记录校验并 pin 建连 IP、逐跳重定向复检。',
      inputs: '目标 URL + 响应字节/超时/跳数预算', outputs: '校验通过的响应字节（≤5MiB）或拒绝',
      invariants: ['拦 169.254.169.254、0x7f000001、整数、八进制、[::ffff:127.0.0.1]、::7f00:1', '不加 ::ffff:0:0/96（实测会误杀公网 ::ffff:8.8.8.8）', 'lookup 只返回已验证 pinned IP 不重查 DNS；超时 15s / maxBytes 5MiB'],
      tasks: ['M5-SEC-03'], ref: 'interface-freeze.md §13.9'
    },

    // ---- Bottom band: C10 / C11 / C12 ----
    {
      id: 'au-supply', x: 44, y: 1300, w: 312, h: 88, kind: 'store', tone: 'accent', title: 'C12 锁版与静态红线门禁', sub: 'jose@6.3.1 · simplewebauthn 14.2.1', icon: 'shield-check',
      desc: '密码学/WebAuthn 只用审计过的库并精确锁版（M5-WAP-01 声明 package.json）；CI 静态扫描禁 rejectUnauthorized:false、NODE_TLS_REJECT_UNAUTHORIZED=0 与 User-Agent 信任分支。',
      invariants: ['audit-architecture.mjs 检查 39 逻辑表 + 24 条 EXPLAIN 零全表扫', 'M5-E2E-01 默认离线安全混沌连续 3 次通过'],
      tasks: ['M5-WAP-01', 'M5-E2E-01'], ref: 'interface-freeze.md §13.12'
    },
    {
      id: 'au-fc', x: 380, y: 1300, w: 370, h: 88, tone: 'warn', title: 'C10 fail-closed 写入闸', sub: 'high-risk 审计失败 → 拒执行业务', icon: 'shield',
      desc: 'grantScopes、撤销他人设备、绑新 Passkey、隔离/恢复 Runner、高危 gate 审批等 riskClass=high 操作，审计 INSERT 失败直接中止或回滚业务（runAuditedMutation）。',
      inputs: '脱敏后审计载荷 + 业务写事务', outputs: '允许提交（审计与业务一致）或整体回滚',
      invariants: ['审计与业务同一 BEGIN IMMEDIATE 事务提交为最佳实现', 'deny 与只读审计失败降级告警计数，不卡拒绝动作与只读可用性'],
      tasks: ['M5-RAT-01'], ref: 'interface-freeze.md §13.10'
    },
    {
      id: 'au-chain', x: 774, y: 1300, w: 370, h: 88, title: 'C10 SHA-256 哈希链成链', sub: '12 字段含显式 id · prev_hash 衔接', icon: 'hash',
      desc: '在 BEGIN IMMEDIATE 内读尾 entry_hash 作为 prev_hash（创世 64 个 0），entry_hash = sha256Hex(prevHash + "\\n" + canonicalJson(12字段payload))，显式 id INSERT。',
      inputs: 'nextId、ts、actor/outcome 等 12 个规范字段（detail_json 为 canonical 字符串）', outputs: '写入 remote_audit_log 的一行链上记录',
      invariants: ['id 纳入哈希 → 删行/插行/重排行号都会破坏链', '多路径写入全部走单写者 BEGIN IMMEDIATE 防链分叉'],
      tasks: ['M5-RAT-01', 'M5-SEC-02'], ref: 'interface-freeze.md §13.10'
    },
    {
      id: 'au-verify', x: 1168, y: 1300, w: 370, h: 88, tone: 'ok', title: 'C10/C11 离线校验与归档锚点', sub: 'verifyAuditChain · 90 天热保留锚点续验', icon: 'check-circle',
      desc: '在线 verifyAuditChain 与 Runbook 零依赖只读脚本（支持 --anchor-file / --anchor-id+--anchor-hash）逐行重算；90 天前审计先 gzip 归档 CAS 记录 sha256 与末行 hash 锚点再小批删。',
      inputs: 'remote_audit_log 行 + 可选归档锚点文件', outputs: '{ ok:true, checked } 或精确 brokenAtId / exit 2|3',
      invariants: ['按 id 范围 LIMIT 5000 小批删旧（不在线 VACUUM）', '清空已归档行后 AuditLogger 读锚点续 id 与 prev_hash 不断链'],
      tasks: ['M5-RAT-01', 'M5-E2E-01'], ref: 'runbooks/remote-security-operations §4.3/§6'
    },
    {
      id: 'au-ttl', x: 1562, y: 1300, w: 354, h: 88, kind: 'store', title: 'C11 purgeExpiredAuthRows 周期清理', sub: '每 60s · 分批 1000 行 · 零全表扫', icon: 'database',
      desc: '由 M5-SEC-03 实现、M5-DMN-01 注册 60s unref 定时器清理过期 dpop_replay_proofs / ws_tickets / 终结超 24h 邀请与超 7 天旧 session（先删其 ws_tickets 防 FK 阻塞）。',
      inputs: '当前时间 now（ms）', outputs: '有界物理删除行数（单轮单表 ≤50 批）',
      invariants: ['全部走 expires_at 索引或 rowid 小批子查询，EXPLAIN 无 SCAN', '定时器 unref 不阻塞进程退出，长积压留到下轮不卡主线程'],
      tasks: ['M5-SEC-03', 'M5-DMN-01'], ref: 'interface-freeze.md §13.11'
    },
  ],
  edges: [
    // C1 -> C2 chain
    { from: 'e-expose', to: 'e-host', fromSide: 'bottom', toSide: 'top', label: '配置合规' },
    // Col A -> Col B (corridor x in (316,388))
    { from: 'src-web', to: 'e-host', fromSide: 'right', toSide: 'left', via: [[330, 124], [330, 254]] },
    { from: 'src-evil', to: 'e-host', fromSide: 'right', toSide: 'left', kind: 'bad' },
    { from: 'src-runner', to: 'e-host', fromSide: 'right', toSide: 'left', via: [[342, 384], [342, 254]] },
    { from: 'src-owner', to: 'e-uds', fromSide: 'right', toSide: 'left', via: [[352, 514], [352, 794]], kind: 'ok' },
    { from: 'src-thief', to: 'e-rate', fromSide: 'right', toSide: 'left', via: [[374, 704], [374, 644]], kind: 'warn' },
    // C2 vertical chain
    { from: 'e-host', to: 'e-origin', fromSide: 'bottom', toSide: 'top', label: 'Host 通过' },
    { from: 'e-origin', to: 'e-hdr', fromSide: 'bottom', toSide: 'top', label: 'Origin/CSRF 通过' },
    { from: 'e-hdr', to: 'e-rate', fromSide: 'bottom', toSide: 'top', label: '安全头就绪' },

    // Col B -> Col C fan-out (corridor x in (670,742))
    { from: 'e-rate', to: 'a-invite', fromSide: 'right', toSide: 'left', via: [[680, 644], [680, 124]] },
    { from: 'e-rate', to: 'a-chal', fromSide: 'right', toSide: 'left', via: [[694, 644], [694, 254]] },
    { from: 'e-rate', to: 'a-webauthn', fromSide: 'right', toSide: 'left', via: [[708, 644], [708, 384]] },

    // Col C auth fan-in & chains (corridor CD tracks 1052/1062/1076/1090)
    { from: 'a-invite', to: 'a-sess', fromSide: 'right', toSide: 'right', via: [[1052, 124], [1052, 514]], kind: 'accent' },
    { from: 'a-chal', to: 'a-sess', fromSide: 'right', toSide: 'right', via: [[1062, 254], [1062, 514]], kind: 'accent' },
    { from: 'a-webauthn', to: 'a-sess', fromSide: 'bottom', toSide: 'top', label: 'UV 通过' },
    { from: 'a-sess', to: 'a-wsticket', fromSide: 'bottom', toSide: 'top', label: 'WSS 分支' },
    { from: 'a-sess', to: 'a-dpop', fromSide: 'right', toSide: 'right', via: [[1076, 514], [1076, 774]], label: '' },
    { from: 'a-dpop', to: 'a-replay', fromSide: 'bottom', toSide: 'top', label: '12 条全过' },
    { from: 'a-replay', to: 'z-scope', fromSide: 'right', toSide: 'left', via: [[1090, 904], [1090, 124]], kind: 'accent' },
    { from: 'a-wsticket', to: 'z-method', fromSide: 'right', toSide: 'left', kind: 'accent' },

    // Col D-left vertical authZ chain
    { from: 'z-scope', to: 'z-abac', fromSide: 'bottom', toSide: 'top', label: 'scope 通过' },
    { from: 'z-abac', to: 'z-bola', fromSide: 'bottom', toSide: 'top', label: 'ABAC 通过' },
    { from: 'z-bola', to: 'z-bopla', fromSide: 'bottom', toSide: 'top', label: '归属通过' },
    { from: 'z-bopla', to: 'z-method', fromSide: 'bottom', toSide: 'top', label: '参数收敛' },
    { from: 'z-method', to: 'z-router', fromSide: 'bottom', toSide: 'top', label: '白名单内' },
    { from: 'z-router', to: 'z-audit-in', fromSide: 'bottom', toSide: 'top', label: '写审计' },

    // C6 deny short red link
    { from: 'z-method', to: 'x-remote-block', fromSide: 'right', toSide: 'left', kind: 'bad' },

    // z -> execution fan-out (corridor 1416..1452 tracks 1424 / 1436)
    { from: 'z-router', to: 'x-local', fromSide: 'right', toSide: 'left', via: [[1436, 774], [1436, 124]], kind: 'ok' },
    { from: 'z-router', to: 'x-runner-aud', fromSide: 'right', toSide: 'left', via: [[1436, 774], [1436, 384]] },
    { from: 'z-router', to: 'x-gateway', fromSide: 'right', toSide: 'left' },
    { from: 'z-router', to: 'x-bundle', fromSide: 'right', toSide: 'left', via: [[1424, 774], [1424, 904]] },
    { from: 'z-bola', to: 'x-sse', fromSide: 'right', toSide: 'left', via: [[1424, 384], [1424, 254]], kind: 'accent' },

    // Runner execution chains
    { from: 'x-runner-aud', to: 'x-runner-sandbox', fromSide: 'bottom', toSide: 'top', label: 'aud 通过' },
    { from: 'x-runner-sandbox', to: 'x-gateway', fromSide: 'right', toSide: 'right', via: [[1934, 514], [1934, 774]], kind: 'accent' },

    // Audit pipeline trunk & bottom band flow
    { from: 'z-audit-in', to: 'au-fc', fromSide: 'bottom', toSide: 'top', via: [[1266, 1252], [565, 1252]], label: '统一审计事务' },
    { from: 'au-fc', to: 'au-chain', fromSide: 'right', toSide: 'left', kind: 'ok' },
    { from: 'au-chain', to: 'au-verify', fromSide: 'right', toSide: 'left' },
    { from: 'au-verify', to: 'au-ttl', fromSide: 'right', toSide: 'left' },
  ],
  scenarios: [
    {
      id: 'sec-attack-blocked',
      title: '攻击剧本：DNS rebinding、盗 token 重放与跨账号越权全部被拦',
      steps: [
        { node: 'src-evil', text: '攻击者网页把 evil.example 的 DNS 重绑定到 127.0.0.1，带着自定义 User-Agent（伪装非浏览器或 Mozilla）请求本机审批端口。' },
        { node: 'e-expose', text: 'C1：TCP 监听绝不允许 authMode=none；如果是 tailscaleMode=funnel 或非 loopback 明文配置，进程根本不会启动监听。' },
        { node: 'e-host', text: 'C2 Host 白名单：请求 Host 是 evil.example 而非 127.0.0.1:<port>/publicOrigin host → 直接 400/403 + Connection: close，User-Agent 从未被读取。' },
        { node: 'e-origin', text: 'C2 Origin/CSRF 兜底：即便请求直连 127.0.0.1，跨源 Origin 或 Origin:null、缺 X-CSRF-Token、text/plain Content-Type 分别触发 403/415。' },
        { node: 'e-rate', text: 'C2 防爆破：攻击者改在线猜邀请码，同一 IP 连续失败 5 次被封 15 分钟——源 IP 是 127.0.0.1 也照样封（loopback TCP 不豁免），单邀请 attempt_count 到 5 也永久失效。' },
        { node: 'src-thief', text: '换个更强的攻击者：偷到了受害者 session token（cookie）和一条旧的 DPoP proof，拿到自己机器上重放。' },
        { node: 'a-sess', text: 'session 本身查询尚未过期，但该 session 绑定了 cnf_jkt（DPoP 公钥指纹）——服务端绝不回退为只信 cookie。' },
        { node: 'a-dpop', text: 'C4 DPoP：攻击者没有对应私钥，新签的 proof 验签失败或 htm/htu 不符直接 401；把偷来的旧 proof 原样重发，ath/jkt 虽对但 jti 已在重放表中。' },
        { node: 'a-replay', text: '重放表原子 INSERT 撞 PRIMARY KEY 冲突 → DPOP_REPLAY 拒绝；注意顺序是先全部验签通过才写表，攻击者事先拿假签名同 jti 来预烧会失败且不污染表。' },
        { node: 'z-bola', text: '再退一步：攻击者拿的是另一个合法队友账号 B 的 session（有 task:read）试图读主人的任务/截图 → account_id 不一致且无 grant → 统一返回与“不存在”逐字节一致的 404。' },
        { node: 'z-audit-in', text: '以上每次拒绝都经 AuditLogger 脱敏记录（token/proof/cookie 替换 [REDACTED]），越权 BOLA 另记 medium 风险 deny 审计供安全巡检。' },
        { node: 'au-chain', text: 'C10：审计记录以含显式 id 与 prev_hash 的 SHA-256 哈希链落库——事后任何人删行灭迹都会被 verifyAuditChain 与离线脚本抓出精确行号。' },
      ],
    },
    {
      id: 'sec-legit-owner-flow',
      title: '正向剧本：主人手机配对 → Passkey step-up → 高危审批与跨机执行全链路',
      steps: [
        { node: 'src-web', text: '主人在本机 UDS 执行 ws remote pair 得到 https://<mac>.<tailnet>.ts.net/#t=... 链接，扫码在手机浏览器打开；前端立即抹掉 fragment。' },
        { node: 'e-expose', text: 'C1：Tailscale serve 模式合法（非 funnel、publicOrigin 为 https），但 Serve 反代不豁免认证，所有请求仍走 Workstation 会话。' },
        { node: 'a-invite', text: 'C3：exchange 在单个 BEGIN IMMEDIATE 内原子消费邀请码（changes=1），默认授予只读三件套 gate:read / task:read / evidence:read。' },
        { node: 'a-sess', text: '建立 remote_sessions（DB 只存 token_hash 与 csrf_secret_hash，cnf_jkt 绑定后记录），返回 __Host-workstation_session cookie 与 csrfToken。' },
        { node: 'a-webauthn', text: '主人在手机上通过本机 owner 批准窗口绑定 Passkey；之后执行高危操作前做 Passkey UV（Touch ID），更新 last_step_up_at 与 sign_count。' },
        { node: 'a-dpop', text: '后续 mutation 请求携带 WebCrypto 非导出私钥签发的 DPoP proof：十二条全验（含 ath 绑定 token 哈希、jkt 匹配 session cnf_jkt）。' },
        { node: 'a-replay', text: '全部校验通过后原子 INSERT replay_key，完成单次消费；过期重放行由每 60s 周期清理回收。' },
        { node: 'z-scope', text: 'C5：session scopes 含显式授予的 gate:resolve 与 gate:resolve:high（非默认白送）。' },
        { node: 'z-abac', text: 'C5 ABAC + Step-up：目标 gate 服务端 riskClass=high → 检查 gate:resolve:high scope 且距 last_step_up_at ≤5 分钟、actionKey 匹配本 gate。' },
        { node: 'z-bola', text: 'C5 BOLA：该 gate 所属 task 的 owner_account_id 与手机 session 的 account_id 一致（主人的 Mac 与手机同一账号）→ 放行。' },
        { node: 'z-bopla', text: 'C5 BOPLA：body 只有 choice/note/expectedRevision（.strict()），Idempotency-Key 规范化防重，actorPrincipalId 强制取 session。' },
        { node: 'z-method', text: 'C6：若这次请求来自 WSS cmd 通道，method 必须在 9 个 REMOTE_ALLOWED_METHODS 内；HTTP 路径本身也只调固定注入 Port。' },
        { node: 'z-router', text: '所有 RPC 经 router.register(spec, handler) 统一校验，启动时 router.methods() 与 registry 方法集自检一致。' },
        { node: 'x-local', text: '本机 GateService / ApprovalBroker 执行幂等 resolveGate；若任务调度到远端 Runner，Control 通过出站 WSS 下发带 fencingToken 的命令。' },
        { node: 'x-runner-aud', text: 'C7：Runner 收到命令检查通道 aud=runner:<自身id> 与 fencingToken——任何用户 Web token 不能透传到 Runner 使用。' },
        { node: 'x-runner-sandbox', text: 'Runner 本地二次把关：RUNNER_ALLOWED_METHODS、本地 PolicyEngine（不被远端关闭）、allowedProjectRoots realpath 围栏；spawn 子进程剔除 SSH_AUTH_SOCK/NODE_OPTIONS，git 关闭 hooks。' },
        { node: 'x-gateway', text: 'Runner 上 omp 调模型只拿 per-binding workstation-gw-* 短期 token；auth-gateway 锁死本地配置 upstream origin，剥离伪造 baseUrl 与入站凭证后注入真 API Key。' },
        { node: 'z-audit-in', text: '本次高危审批与 Runner 派发均进入统一 AuditLogger，敏感字段脱敏，riskClass=high 标记。' },
        { node: 'au-fc', text: 'C10 fail-closed：若 high-risk 审计无法写入 SQLite，业务事务直接回滚不执行——宁可操作失败也不留无审计的高危变更。' },
        { node: 'au-chain', text: '审计与业务成功提交，12 字段 payload 连同上一行 entry_hash 算出本行哈希，串成不可静默篡改的链。' },
        { node: 'au-verify', text: '事后可用 Runbook 只读脚本离线重算整条链（含 90 天归档锚点续链），验证无任何删行/改行。' },
        { node: 'au-ttl', text: '后台每 60s 小批清理过期票据/重放 proof/失效会话，保证这些高频表永远保持在万行级以内、零全表扫。' },
      ],
    },
  ],
});
