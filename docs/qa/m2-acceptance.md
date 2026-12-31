# M2 验收报告：真实 Tern `tern-acpchat`、ACP Facade 线级契约与 Mission Control 插件

状态：自动化离线验收已执行通过；iPhone 远程人工验收、推送/Live Activity、付费真实模型与模拟器真机点击保留为人工显式授权验收（未由后台代跑，未产生任何模型 API 费用）。

## 1. 一键离线验收命令

```bash
node test-e2e/m2/run-all.mjs
# 可选：把结构化 JSON 报告写到指定路径，并指定证据目录
node test-e2e/m2/run-all.mjs --out /tmp/m2-report.json --artifacts-dir /tmp/m2-artifacts
```

- 入口支持纯 `node` 调用：首次启动若未带 tsx loader，会自动 re-exec 一次 `node --conditions=source --import <tsx绝对路径>`。
- 开始前自动执行 `pnpm --filter @workstation/protocol run build`，确保 Mission Control 插件的 `stdio-bridge` 子进程加载最新 `packages/protocol/dist/stdio-bridge.js`。
- 所有场景串行执行；stdout 只输出一份结构化 JSON 报告，进度日志写到 stderr。
- 证据目录（默认 `os.tmpdir()` 下 `workstation-m2-e2e-artifacts-*`）按场景子目录保存：
  - 每个场景的 `summary.json`（`ok`、`durationMs`、`evidence`、清理备注、残留进程列表）；
  - TUI 关键画面的 `capture --json --surfaces` 文本快照；
  - Facade / 隔离 daemon 的 stderr 尾部日志（非空时）；
  - 插件场景的 `after-approve.png` 截图、layout JSON 与 `mc-open*.layout.json`，以及根目录 `report.json`。
- 场景临时目录通过 `/tmp` realpath 下的 `wb2-<code>-XXXXXX` 短路径创建，路径长度 `<48` 字符，确保 macOS UDS `SUN_LEN`（104 字节）限制内（daemon socket 与 Core socket 均约 35–45 字符）。每个场景结束只删除该场景 `mkdtempSync` 的精确 realpath（带前缀与父目录双重断言），绝不对父目录或系统临时目录做递归删除。

## 2. 实测结果（连续两次完整运行）

本机（macOS arm64，Tern 1.0.6 `/Applications/Tern.app/Contents/MacOS/tern`，Node v24.19.0）连续执行两次 `node test-e2e/m2/run-all.mjs`：

| 指标 | 第 1 次 | 第 2 次 |
| --- | --- | --- |
| 退出码 | `0` | `0` |
| 场景通过 | `11 / 11`（0 失败） | `11 / 11`（0 失败） |
| 真实 `tern-acpchat` TUI 场景数 | `9`（要求 ≥ 8） | `9` |
| 总耗时 | `31,374 ms`（约 31.4 s，10 分钟上限内） | `31,180 ms`（约 31.2 s） |
| 用户默认 Tern 配置哈希/mtime 不变 | `true`（`settings.json` sha256 + mtimeMs，`files.json` sha256） | `true` |
| 场景结束残留子进程 | `0`（每场景独立断言 + 全局 `ps` 断言） | `0` |
| 插件 Luau 单元测试（`run-all.mjs` 内执行） | `3 / 3` 通过 | `3 / 3` 通过 |

测试前后自动断言：

- `@workstation/testkit` 的 `snapshotDefaultTern()` / `assertDefaultTernUnchanged()`（校验真实 `settings.json` 的 sha256、存在性与 `mtimeMs`）；
- 额外记录并比对 `~/Library/Application Support/Tern/files.json` 的 sha256；
- 不对 `state.json`/`daemon.state` 或配置目录 mtime 做断言，避免用户本机正在运行的 Tern daemon 正常心跳/状态写入造成误报；
- 每个场景结束后执行 `ps -eo pid,command`，确认没有任何进程命令行引用该场景的 `ws.root`（覆盖隔离 `tern daemon`、PTY 内 `tern acp`、wrapper exec 出的 `node ... acp-facade --core-socket <ws.root>/core.sock`、插件 `stdio-bridge --socket <ws.root>/core.sock` 与 lease `tern events` 进程）。若发现残留需 SIGKILL 才清除，该场景直接判失败。

## 3. 场景覆盖矩阵

### 3.1 真实 Tern 隔离 daemon + 真实 `tern-acpchat` TUI（9 个场景，覆盖要求 ≥ 8）

每个场景独立临时目录、独立 `settings.json` custom agent（`id: 'workstation-test'`，`command: <tmp wrapper.sh>`，`args: ['--scenario', ...]`）、独立 `daemon.sock` 和独立 fake Core UDS socket。`settings.json` 只写入隔离 `TERN_CONFIG_DIR`，绝不写用户真实 Tern 配置。

| 场景 ID | 覆盖能力 | 关键断言 |
| --- | --- | --- |
| `s01-welcome-streaming` | 欢迎页、`tern wait`、`tern capture --surfaces`、`tern send`、流式回复 | `capture --surfaces` 含 `WS Test Facade` 与 `0.1.0`；真实 `tern wait <block> --until idle=200 --timeout 3 --json` 返回合法退出码（`0` 或 `124`）；prompt 到 Core 且 `WORKSTATION_REPLY_S1_OK` 出现在 surfaces 文本 |
| `s02-tool-card` | 工具卡 `tool_started` / `tool_completed` 与工具回复渲染 | `WORKSTATION_TOOL_DONE_4242` 与 `WORKSTATION_TOOL_REPLY_T2_OK` 均出现在 capture；fake Core 持久事件含完整工具生命周期 |
| `s03-permission-approve` | 权限卡出现、未批准前保持挂起、键盘 `Enter` 批准 | 权限卡 wire 请求到达且 Core gate open；等待 450ms 后仍为 `open`（不自动批准）；按 `Enter` 后 gate 变 `resolved` 且 `choice === 'allow_once'`，capture 出现 `WORKSTATION_PERM_APPROVED_OK` |
| `s04-steer-injected` | steer `injected`（运行中普通 Enter 走 `_session/steering`） | LONG turn 进行中发送 steer，`core.steer` 记录 `outcome: 'injected'`，`acpRpcLog` 有 `_session/steering`，capture 出现 `WORKSTATION_STEER_ACK` |
| `s05-steer-prompt-required` | steer `promptRequired`（拒绝后 TUI 重新入队为普通 prompt） | `forceSteerRefusal=true` 时 `core.steer` 记录拒绝，`session/prompt` 随后收到原文 `fallback steer text after refusal`；`finally` 恢复开关 |
| `s06-cancel-escape` | `Escape` 取消运行中 turn | `core.cancel` 到达、Core 发出 `session_settled` 且 `payload.cancelled === true`、capture 文本匹配 `/interrupt/i` |
| `s07-tui-fork-pane` | TUI `/fork` 分叉新 pane 与历史前缀回放 | `ls --json` 出现新 block id；fake Core 持久化子 thread 且包含父 `prompt_sent` 前缀事件；新 pane capture 含父 prompt 与 `WORKSTATION_REPLY_F7_OK` |
| `s08-close-pane-resume` | 关闭 pane 断窗后 `--resume` 恢复 | `tern close <block>` 后 fake Core `agent.running === true`、`agent.id` 不变；新 pane 用 `tern acp workstation-test --resume <threadId>` 重开，回放含之前 prompt 回复与工具输出，新 ACP 流量含 `session/load` 或 `session/resume`，`agent.id` 不变 |
| `s09-daemon-restart-resume` | 重启隔离 Tern daemon 后恢复 | 停止 daemon #1 后 fake Core `agent.running === true` 且 `agent.id` 不变；在同一 fake Core socket 上启动全新隔离 daemon #2，`--resume <threadId>` 回放完整历史，`agent.id` 不变 |

### 3.2 官方 ACP SDK `client()` 线级契约直连（1 个场景）

`s10-official-acp-wire` 通过 `@agentclientprotocol/sdk`（从 `packages/acp-facade/package.json` 解析 SDK 绝对路径）真实连接 wrapper stdio（底层是真实 `workstation acp-facade` 子进程 + 真实 `packages/acp-facade` 引擎 + UDS fake Core），断言：

- `initialize`（`protocolVersion: 1`）与 `session/new`；
- `session/prompt` 返回 `{ stopReason: 'end_turn' }`，`session/update` 通知拼接含完整 `WORKSTATION_REPLY_W1_OK`（prompt 保持到 settled）；
- `session/fork` 返回独立子 sessionId；fork 后在父会话再发 prompt（`WORKSTATION_TAG_AFTER1`），子会话 `session/load` 回放包含 fork 点前缀 `WORKSTATION_REPLY_W1_OK` 且**不包含** fork 点后的 `WORKSTATION_REPLY_AFTER1_OK`（精确切点验证）；
- `_session/steering` 精确返回 `{ outcome: 'injected' }`（运行中）与 `{ outcome: 'promptRequired' }`（空闲、`idleBehavior: 'promptRequired'`）；
- `session/cancel` 通知使进行中的 `session/prompt` 以 `{ stopReason: 'cancelled' }` 返回；
- `session/request_permission` 客户端请求到达、带非空 `options`，自动选 `allow_once` 后 prompt 完成且 Core gate 为 `resolved`；
- 多 controller/多客户端：第二个独立 wrapper 子进程执行 `initialize` + `session/load` 同样回放完整父前缀；
- 两个客户端连接均 `conn.close()` + `stdin.end()` 后子进程在超时内以退出码 `0` 退出（实测 `childExitCode: 0`）。

### 3.3 Mission Control 插件端到端（1 个场景）

`s11-plugin-gate-approve` 全程使用真实 Tern 二进制与真实 `stdio-bridge.js` 子进程 + 真实 `UdsServer` fake Core，不注入假 UI 状态：

1. 先在 Core fake UDS 端创建 open gate `g-m2-plugin-1`（模拟 Core 侧发送/产生待审批 gate）。
2. **官方 `tern plugin test` 冒烟 + 三重防假绿**：临时 `mkdtemp` 内用 `copyPluginPackage` 复制插件包，以隔离 `HOME` 和 `TERN_CONFIG_DIR` 执行 `tern plugin test <pkg> <scenario>`（自动跑浅色与深色两遍）。直接复用 `clients/tern-plugin/scripts/verify.mjs` 导出的 `evaluateTripleCheck`，断言：
   - 退出码 `0`、无 signal/error；
   - stdout+stderr 不含 `plugin failed to load`、`runtime error:`、`WARN tern_plugins`；
   - 产出非空且全部可 `JSON.parse` 的 `*.layout.json`，且每份 layout 都包含 `workstation-mission-root` 挂载节点（确保不是 fault 卡片）。
3. **真实点击批准按钮改 Core gate**：用官方 `tern shot --theme light --prelude <plugins load ...>` 执行交互场景：
   `palette "New Mission Control"` → `key Enter` → `expect-node "main button[data-tab=gates]"` → 点击 Gates tab → `expect-node "main button.workstation-btn-approve"` → 点击 Approve → `expect-node "main section.workstation-gate-row[data-status=resolved]"`（服务端确认后的 selector，按真实墙钟等待 UDS 往返完成）→ `shot after-approve`。
   断言：
   - 退出码 `0` 且 stderr/stdout 无上述 forbidden markers；
   - fake Core 中 gate `g-m2-plugin-1` 变为 `status === 'resolved'` 且 `choice === 'approve'`，`resolveCalls` 记录了来自插件 `gate.resolve` 的 RPC（带 `idempotencyKey`）；
   - 最终 layout 中仍有 `workstation-mission-root`，但 `workstation-btn-approve` 按钮与 `workstation-gate-pending` 提示节点均已从 DOM 移除（视觉截图亦确认批准按钮消失、tab 原生高亮、风险 badge 正常渲染）。
   - 注：点击场景用 `--theme light` 单遍运行，是因为 `tern plugin test` 固定连跑深浅两遍并共享外部 Core 状态；浅色遍批准后深色遍的 gate 已 resolved，会合理地不再渲染批准按钮。因此官方 `tern plugin test` 用于双主题加载/渲染三重防假绿，`tern shot --theme light` 用于单次干净点击闭环。

### 3.4 同时纳入本套件的插件离线检查

`run-all.mjs` 内置调用 `verify.mjs --unit` 执行全部 3 个 Luau 单元测试文件，全部通过：

- `tests/model_spec.luau`
- `tests/window_spec.luau`
- `tests/host_store_spec.luau`

单独复核亦通过：

- `node clients/tern-plugin/scripts/verify.mjs --mode typecheck`：`typecheck OK: 22 Luau files checked (luau-lsp)`；
- `pnpm --filter @workstation/tern-plugin run test`（即 `--mode smoke`）：`smoke OK: 2 layout files parsed; workstation-mission-root mounted; stderr clean`。

## 4. E2E 真实验证暴露并已修复的插件 UI 缺陷（重要记录）

本次用真实 Tern 渲染截图与 `layout.json` 做端到端验证，发现并修复了此前仅靠 mock `ui` 单测无法暴露的真实缺陷：

1. **命令式 `ui.el` 只增不删导致旧 DOM 永久残留**：早期 `ui.luau` 在重渲染时只在切 tab 或数量减少时 `ui.remove` 几个根 key，`#gates` 从 0 变 1 后旧的 `No gates waiting for review.`（`gt-empty`）仍留在屏幕上，已 resolved 的批准按钮也继续显示。
   - 修复：`views/shared.luau` 新增纯函数树录制 + diff 协调器（`beginTree`/`applyTree`），每帧收集完整目标树，对不再声明的节点显式 `ui.remove`（深度优先排序），对 tag/parent 变化节点重建后代，并用 `ui.insert` 维护兄弟顺序（仅在新节点或右邻居变化时调用）。`ui.luau` 改为每实例独立 `prevState`（每个 UI mount 在 Tern replica 中拥有独立 Lua VM），三个 mount 不再共享模块级 tab 状态。
2. **`window.luau` 的 sidebar/statusbar mount 复用 `ui = "main"` 导致状态栏画出整套 tabs 与表格**：截图左下角状态栏和 sidebar 都出现了完整 tab 栏与过滤器。
   - 修复：`ui.luau` 按 model 形态区分三种挂载：`statusbarModel`（含 `text`）渲染单行紧凑 `workstation-statusbar-widget`；非 block 的 sidebar summary model 渲染紧凑任务列表（行 key 保留 `task-row-<id>` 供 `window.luau` 事件匹配）与待审批计数；`host.luau` 的 block model（含 `nativeLeaves`/`loading`/`summary`）才渲染完整 tab chrome。冒烟断言 `workstation-mission-root` 继续满足。
3. **Tern replica 沙箱限制**（查源码 `app/tern-plugins/src/replica/script.rs` 与 `replica.rs` 确认并实测验证）：
   - 沙箱不提供 `setmetatable`（调用即 fault，fault 卡片只把错误渲染在 `<p>` 而不打 stderr——这也是早期仅凭 stderr 检查不易发现的原因，通过读取 fault 截图 `<p>` 文本定位）；
   - 节点 attribute 禁止 `style`（报 `unsupported resource attribute: style`）与外部 URL；`ui.text` 不能落在已有子元素的节点上；
   - 修复：不用 `setmetatable` 和内联 `style`；改用 Tern 全局内置类（按钮自动附加 `btn sm`、`btn sm tint`（approve）、`btn sm quiet`（reject/tab 未选中），风险标签附加 `badge`），保留原有 `ws-*` class 与稳定 key（所有 `decodeIntent` 和选择器不变）。`input` 值同步走 `ui.field` 避免打字回显覆盖光标；移除 attribute 用 `ui.unset`。
   - 上述修复通过 `fix(m2-plg-01)` 与 `fix(m2-plg-04)` 独立提交并逐提交校验 `files` 白名单（提交 `03558ec`、`1da7800`、`421f07f`）。

## 5. 相关离线单元/集成测试实测计数

以下 Vitest / `node:test` 均为本次本机真实执行结果（非模拟器点击、非付费模型）：

| 范围 | 命令 | 实测结果 |
| --- | --- | --- |
| ACP Facade / Web Server / TSP Panes / Policy | `pnpm exec vitest run packages/acp-facade packages/web-server packages/tsp-panes packages/policy packages/policy-hook` | `Test Files 14 passed (14)`，`Tests 74 passed (74)` |
| stdio-bridge / workstationd（含 M2 合并后控制方法 parity、gate.resolve 内核与 M2 分流） | `pnpm exec vitest run packages/protocol/test/stdio-bridge.test.ts apps/workstationd` | `Test Files 6 passed (6)`，`Tests 43 passed (43)`（含插件 smoke 防假绿正反测试） |
| Web 审批前端 reducer 与 API client | `node --test clients/web/test/*.test.mjs` | `tests 4`、`pass 4`、`fail 0` |

工具链注意事项：

- **`luau-lsp`**：项目工具缓存路径 `.workbench-local/tools/luau-lsp/luau-lsp`（官方 release `luau-lsp-macos.zip` 1.71.0，sha256 `612629aebc90b80d5925409d42958bacbca4921879ed01474308af1324dea726` 核对一致）。目录 `.workbench-local/` 已 gitignore；`verify.mjs` 的 `typecheck` 模式会自动找到它（也可用 `--luau-lsp <path>` 或环境变量指定）。若在新机器上缺失，`typecheck` 会明确报错提示安装路径而不静默跳过，`smoke`/`unit` 模式不依赖 `luau-lsp` 可直接离线运行。
- **Node v24.19 的 `node --test <目录>` 行为**：本机 Node v24.19.0 把 `node --test test/` 中的目录参数当作模块入口加载而报 `MODULE_NOT_FOUND`；而 `node --test`（无参数自动发现）或 `node --test clients/web/test/*.test.mjs`（显式文件）正常通过（4/4）。`clients/web/package.json` 的 `"test": "node --test test/"` 按 `M2-WEB-01` 预声明契约字面保留未改。

## 6. 保留的人工验收项（未由后台代跑）

### 6.1 付费真实模型验收（`WORKSTATION_RUN_LIVE_MODEL_TESTS=1`）

- 状态：**未代跑，模型 API 费用 $0**。本套件全部 ACP/RPC 对端均为脚本化 fake Core（`test-e2e/m2/fake-core.mjs`）与 fake omp 行为，不调用任何真实模型 API。
- 离线守卫自测（已执行通过）：
  - `node test-e2e/m0/live-smoke.mjs`（不带 `WORKSTATION_RUN_LIVE_MODEL_TESTS`）实测退出码 `2`，输出 `Refusing to run live-model acceptance...`；
  - `node test-e2e/m1/live-acceptance.mjs`（不带 `WORKSTATION_RUN_LIVE_MODEL_TESTS`）实测退出码 `2`，输出 `[live-acceptance] REFUSED...`；
  - `scripts/ci/run-local-gates.mjs` 的 `safeGateEnv` 强制 `WORKSTATION_RUN_LIVE_MODEL_TESTS=0`、`WORKSTATION_RUN_SIM_TESTS=0`、`WORKSTATION_GITLAB_SANDBOX_TOKEN=""`，并内置对篡改环境变量/CI workflow 启用付费开关的拒绝自测。
- 人工执行步骤（由用户显式决定并承担预算上限，硬上限 `$5`）：
  ```bash
  WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m0/live-smoke.mjs --max-cost 1
  WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m1/live-acceptance.mjs --max-cost 2 --target-driver omp-rpc
  ```
  执行环境需已配置真实 omp 模型凭证；runner 每次使用全新临时 git 仓库，不操作用户真实 worktree，不自动拉起桌面 Tern 窗口。

### 6.2 模拟器真机点击验收（`WORKSTATION_RUN_SIM_TESTS=1`）

- 状态：**未由后台开启，未执行桌面 GUI / 模拟器点击副作用**。M2 范围聚焦 Tern/Facade/Policy/Mission Control，不含模拟器点击；移动端验证驱动与模拟器脚本属于后续里程碑任务。
- 离线保护已验证：local-gates 与 CI workflow 强制关闭 `WORKSTATION_RUN_SIM_TESTS` 并拒绝任何将其改为 `1` 的配置。用户后续在移动端验证里程碑完成后，可在确认模拟器已启动且允许自动化点击的前提下显式运行 `WORKSTATION_RUN_SIM_TESTS=1 <对应套件命令>`。

### 6.3 iPhone 远程查看 Mission Control 人工步骤

前置条件：Mac 与 iPhone 已配对（Tern Remote / Tailscale 或同一可信局域网），Mac 侧用户真实环境已安装并 link Workstation 插件（注意：自动化测试只用隔离配置；以下步骤需要用户在自己允许的测试配置中执行）：

1. 用户在测试用 Tern 配置目录中启用插件（或在干净测试 profile 下执行 `tern plugin link <abs path to clients/tern-plugin>`，检查 `tern plugin list` 无 `problems`）。若连接本地真实 Core daemon，先确保 `WORKSTATION_CORE_SOCKET` 指向用户测试 Core 的 socket（而非自动化临时 socket）。
2. 在 Mac Tern 窗口执行命令面板 `New Mission Control`（或快捷键 `cmd+alt+shift+m` / `plugin.workstation.open_mission`），确认 Mission Control block 打开。
3. 在 iPhone Tern App 连接同一远程主机/窗口，打开远程会话列表中的 Mission Control block（或从 iPhone 侧远程终端发送 `tern new -- ...` 打开 `workstation.mission`）。
4. 在 iPhone 上逐项检查：
   - Overview tab 显示进行中/待审批/已完成分组与过滤框；
   - 切到 Gates tab，确认风险标签（如 Medium risk / Elevated risk）、推荐项、备注输入框与 Approve/Reject 按钮完整可见、点击区域可触达；
   - 在 iPhone 点击 **Approve** 后，按钮进入 `Pending server confirmation` 并在 Core 确认后消失，gate 状态在 Mac 侧 Mission Control 同步变为 resolved（多客户端同源一致）；
   - 切到 Detail 与 Evidence tab 查看目标、成本、treeHash 门禁状态与 iOS/Android 验证状态展示。

### 6.4 推送通知与 Live Activity（未触发推送，记录原因与替代证据）

- 状态：**未触发 APNs 推送，未在后台设备上启动 Live Activity**。
- 未触发原因：
  1. 推送与 Live Activity 需要真实 APNs 凭证/推送 key、与开发者账号绑定的 App 签名以及用户实机配对 token；后台自动化环境不应读取用户密钥文件或向用户手机发送不可撤销的推送；
  2. 契约规定外部副作用验收须由用户显式开启（与 `WORKSTATION_RUN_LIVE_MODEL_TESTS` / `WORKSTATION_RUN_SIM_TESTS` 同级的显式授权纪律）。本机 headless 环境不能证明远程推送实际到达手机锁屏/灵动岛。
- 已执行的本地替代证据（全部通过）：
  - **同机 Web 审批闭环替代通道**：`packages/web-server`（`9` 个 Vitest 测试全绿）覆盖一次性 token exchange 换 `HttpOnly; SameSite=Strict` cookie、CSRF 与 Origin 校验、`__Host-` 前缀强制 Secure、防爆破封禁与限流、Host 头白名单与静态文件防穿越；`clients/web` 4 个 `node:test` 全绿（`X-CSRF-Token` 与 `Idempotency-Key` 自动携带、绝不发送 `actorPrincipalId`、URL fragment token 先抹除再交换）。用户本机浏览器打开带一次性 `#t=` fragment 的审批链接即可批准 gate，无需 APNs 即可远程闭环（M5 远程安全里程碑将进一步覆盖 DPoP/ABAC 远程链路）。
  - **Tern 原生实时状态提示**：`host.luau` `title()` 在有 open gate 时返回 `Mission Control (<n>)`，批准关闭后自动回落为 `Mission Control`；TUI `tern-acpchat` 权限卡在未操作前保持挂起、批准后即时更新并继续会话流（`s03` 实测）。
  - **Mission Control 插件内即时审批**：iPhone 远程窗口与 Mac 窗口共享同一 Tern daemon 时，插件 `event` → `gate.resolve` → Core 状态变更在两端视图模型同步（本地链路已在 `s11` 用真实插件桥验证）。
- 用户人工验证推送 / Live Activity 步骤（需用户在场授权）：
  1. 在已签名安装 Workstation/Tern Remote 配套 App 的 iPhone 上登录同一远程主机，并在系统设置中授予通知权限；
  2. 触发一个会开启 `ApprovalBroker` gate 的测试任务（可用测试 Core 的 `gate.open` RPC 发送 `riskClass: 'A3'` 的待审批 gate）；
  3. 将 iPhone 锁屏或切到后台，确认收到 gate 审批推送（标题含任务/gate 摘要，不含敏感密钥），点击推送冷启动/热启动 App 并直达对应审批详情；
  4. 在审批详情页点击 Approve，确认 Mac 侧 Core gate 状态在 2s 内变为 `resolved`、Tern Mission Control 同步消失该待办；
  5. 若任务开启 Live Activity：确认锁屏/灵动岛出现进行中状态，任务结束或 gate resolved 后 Live Activity 在系统时限内更新并结束。若未触发推送，记录设备 token 注册日志、APNs 环境（sandbox vs production）与 App entitlements 三项信息后重试。
