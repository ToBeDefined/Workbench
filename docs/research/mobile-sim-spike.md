# 非交互后台进程下 baguette 权限与模拟器点击验证 Spike（M0-MOB-01）

- **任务**：`M0-MOB-01`（`gateKind: sim-e2e`，`featureFlag: WORKSTATION_RUN_SIM_TESTS`）。
- **脚本**：`scripts/spikes/probe-mobile-sim.mjs`。
- **被测工具版本（只读核实）**：`baguette 0.6.0`（`/opt/homebrew/bin/baguette` → Cellar `0.6.0`）、`xcrun simctl`（本机可用 iOS runtime：`com.apple.CoreSimulator.SimRuntime.iOS-26-3`、`iOS-27-3` 均 `isAvailable=true`）、当前桌面会话 `launchctl managername` = `Aqua`。

## 0. 验证状态诚实声明（必读）

| 验证项 | 状态 | 证据 / 说明 |
| --- | --- | --- |
| `--self-test`（U0 安全守卫 + 清理故障注入，纯内存假 `simctl`/`baguette`） | **已通过（离线）** | 21/21 断言通过（见 §4 覆盖矩阵），0 真实子进程操作模拟器 |
| `--dry-run`（计划打印，零子进程） | **已通过（离线）** | 任务默认 `verify` 项；不调用 `simctl`/`baguette` |
| `--execute` 无 `WORKSTATION_RUN_SIM_TESTS=1` 硬拒绝 | **已通过（离线子进程实测）** | 子进程退出码非零（2），stderr 指明 `WORKSTATION_RUN_SIM_TESTS`，零副作用 |
| baguette 0.6.0 CLI 参数与持久 wire 格式核对 | **已核对（`--help` 与官方文档，只读）** | `tap --label --touch --then-describe-ui`、`describe-ui --short`、`input` 的 `describe_ui`/`tap` 信封均按真实 `--help` 与 `references/wire.md` 编写 |
| `launchctl managername` 与 `simctl list runtimes` 只读探测 | **已执行（只读，未触碰任何模拟器）** | 当前会话 `Aqua`；可用 iOS 26.3 / 27.3 runtime |
| **真实模拟器创建 + describe-ui + 点击 + 持久 input（`--execute`）** | **待用户在 Mac 桌面会话显式执行（未在本轮代跑）** | 原因：该步骤会真实创建/boot 模拟器并改变系统 GUI 状态，卡片明确规定 featureFlag `WORKSTATION_RUN_SIM_TESTS=1` 且由执行者在桌面会话显式运行；为严格保证“绝不触碰运行前已存在模拟器”的红线，未在无显式环境授权下代跑 |
| **launchd `gui/<uid>` 下 TCC 责任进程实测对比（`--test-launchd`）** | **待用户在 Mac 桌面会话显式执行** | 命令已实装并在 `--self-test` 校验 plist/argv 构造与 label 隔离，真机 TCC 弹窗授权需桌面交互 |

> **对 M0 退出门（`exitDemo` 第 5 条“本任务自建 Workstation-Spike 模拟器完成 describe-ui + 无害点击且只清理自己创建的 UDID”）的影响**：离线守卫与脚本逻辑已全部就绪并通过验收 `verify`，但真机点击结果**尚未实测生成**，不可虚报为已完成。完成 §6 的两条桌面命令并把输出 JSON 回填到 §7 后，M0 第 5 条退出门才算完全闭环。

## 1. 已从 baguette 0.6.0 官方资料与 `--help` 确认的事实（非猜测）

以下来自 `baguette --help`、`tap --help`、`input --help`、`describe-ui --help`、`list --help`、`launch --help` 实际输出与 baguette 自带参考文档（`references/wire.md`、`interact.md`、`devices.md`）：

1. **CLI 精确参数**：
   - `baguette list --json`：输出 `{running, available}` JSON envelope（脚本解析两种字段中的 `udid` 或字符串元素）。
   - `baguette launch --udid <UDID> --bundle-id com.apple.Preferences --relaunch --then-describe-ui`：启动/重启设置 App 并等待首屏，**返回首屏 affordances**（不用打开 Simulator.app 窗口，baguette 是 headless 控制）。
   - `baguette describe-ui --udid <UDID> [--short]`：输出可访问性树；`--short` 只给 `affordances`（可执行动作）、`disabled`、`text`/`values`，不带完整 `tree`。
   - `baguette tap --udid <UDID> --label <名称> [--touch] [--then-describe-ui]`：
     - `--label` 默认**通过 accessibility 按压**（像 VoiceOver，能点到屏幕外或被遮挡控件；找不到名称时才 fallback touch，并在回包里加 `"used":"touch"`）。
     - `--touch` 配合 `--label` 表示**用真实手指点击该元素**（测“真实用户能否点到”，屏幕外元素会被拒绝）。
     - `--then-describe-ui` 等屏幕稳定后返回 `{ok, changed, affordances, text, values, ...}`。
2. **`ok:true` 只是“已发送”**（官方 `wire.md` 原文：“`ok:true` means the message was sent, not that anything on screen reacted”）：
   - 因此脚本判定点击成功**绝不只看 `ok:true`**：检查 `changed === true` 或 `then-describe-ui` 返回文本中出现下级页面标志（如 `About` / `关于本机` / `Software Update`），并记录 `changed` 与 `markerFound` 两个原始字段供复核。
   - `changed:false` **不盲目重试**（App 可能已经响应，baguette 自身也不自动重试；脚本通过重新 `launch --relaunch` 设置 App 回到根页面再测下一种点击方式，避免误点叠加）。
3. **坐标单位是 device points 不是 pixels 也不是 0~1**：`describe-ui` 外层 `screen.width/height` 才是手势坐标基准（例如 438×954 仅为特定机型尺寸，脚本每次从 `describe-ui` 的 `screen` 读取并在报告中记录，绝不硬编码）。持久会话坐标 tap 必须同时携带 `x, y, width, height`。
4. **持久 `baguette input --udid <UDID>` 协议**：
   - stdin 每行一个 JSON（按 `type` 区分）：`{"type":"describe_ui","short":true}`（返回 `describe_ui_result` typed frame）、`{"type":"tap","label":"...","touch":true,"then_describe_ui":true}`（返回 `{ok, changed, affordances, text...}`）。
   - stdout 每个输入对应一个 JSON 行回包；`baguette input` 顺序处理 stdin 行并逐行回 ack，因此脚本采用**发一条等一条**的同步管道方式测 RTT，避免并发写管道导致回包错配。
   - 官方 `wire.md` 明确建议：“Keep one `baguette input` process per device alive rather than spawning one per gesture: startup costs about a second, and the first gesture pays the HID warm-up.”（单手势进程启动约 1 秒且首手势含 HID 预热开销）。脚本因此同时测 **3 次单发 `baguette describe-ui --short` 进程耗时**（`singleShotDescribeUiMs`）与 **持久会话 3 条请求逐条 RTT**（`streamAvgRttMs`）做直接对比。
5. **Xcode 27 Device Hub 输入面劫持与 `baguette heal` 的代价**（`devices.md` 原文核实）：
   - 现象：“Under Xcode 27, Device Hub can take over a device's input surface: every gesture answers `{"ok":true}` and nothing happens on screen.”（Xcode 27 下 Device Hub 接管设备输入面后，每个手势都回 `ok:true` 但屏幕上什么都没发生。）
   - 修复：`baguette boot` 在启动过程中会修复；对其它方式 boot 的设备执行 `baguette heal --udid <UDID>`。**`heal` 会重启 SpringBoard（正在运行的 App 会被杀掉，设备约 4 秒恢复）；Device Hub 重新打开后该劫持会复发。**
   - 脚本策略：默认**绝不乱调 `heal`**；只有当在自有 `newUdid` 上观测到输入面失效迹象（持久请求 `ok:false`/超时，或 touch tap 确认无导航且流内 tap 报 `changed:false`）时，才**仅对通过归属断言的 `newUdid`** 调用一次 `baguette heal --udid <newUdid>`，记录 `healInvoked: true` 与 SpringBoard 重启说明，等待约 4.5s 后重新 `launch` 设置 App 并 `describe-ui` 验证恢复。生产 `DeviceManager` 同样只能对 `ownedByWorkstation=true` 的设备执行 `heal`，绝不碰用户个人模拟器。
   - 设备生命周期附加提醒（`devices.md`）：退出 Device Hub 会关闭它启动的所有模拟器（忽略 `lifetime` 设置）；专用 Runner 机上尽量避免人工开关 Device Hub。

## 2. TCC 权限与责任进程归属（基于 Tern 源码与 macOS 机制）

### 2.1 TCC 回答的是“责任进程”，不是所有后台子进程都继承终端授权

Tern 源码 `lib/platform/src/permission.rs:92` 对此有精确注释：

> “macOS answers for the responsible process: the app bundle, or the terminal an unbundled binary runs from.”
> （macOS 回答的是责任进程的权限：App bundle，或未打包二进制所运行的那个终端。）

由此得出后台 Runner 的两种截然不同的 TCC 行为：

| 启动方式 | 会话域 / 上下文 | TCC 责任进程归属 | 需要的授权动作 |
| --- | --- | --- | --- |
| 用户在桌面终端（Terminal/iTerm2）或 Tern 中直接启动 `workstationd`（再 spawn `node`/`baguette`） | `gui/<uid>`，Aqua 窗口会话 | 终端 App（Terminal/iTerm2）或宿主签名 App bundle（Tern） | 在 系统设置 → 隐私与安全性 → **辅助功能**（及需要时的 **屏幕录制**）给该终端/App 授权一次，其未打包子进程（`node`、`baguette`）复用责任进程授权 |
| `launchctl bootstrap gui/$UID <plist>` 直接拉起未打包 `node script.mjs` 作为 LaunchAgent 根进程 | `gui/<uid>`，Aqua 会话（`launchctl managername` 应为 `Aqua`，脚本会记录） | **该 LaunchAgent job 自身的可执行程序**（如 `node` 二进制或打包后的 runner 可执行文件），**不是** Terminal | **不会继承终端的 TCC 授权！** 必须给 LaunchAgent 的可执行责任程序（推荐打包在已签名 `.app` 的 `Contents/Library/LaunchAgents/` 内，如 Tern 的做法）单独授予辅助功能/屏幕录制权限 |
| `launchd` 的 `system/` LaunchDaemon（root / 系统域） | `Background` 会话，无 WindowServer/Aqua 用户窗口会话 | 系统 daemon | **不可行**：CoreSimulator 守护进程（`com.apple.CoreSimulator.CoreSimulatorService`）与模拟器设备集目录（`~/Library/Developer/CoreSimulator`）都是**按登录用户**隔离的；root 系统守护进程在默认 bootstrap 命名空间下既看不到用户模拟器服务，也没有 Aqua 会话。严禁用 system LaunchDaemon 跑 iOS 模拟器 UI 验证 |

### 2.2 辅助功能与屏幕录制的分工及签名稳定性

- **辅助功能（Accessibility，`AXIsProcessTrusted`）**：Tern `lib/platform/src/mac/permission.rs` 用 `AXIsProcessTrusted()` 查询、`AXIsProcessTrustedWithOptions(..., kAXTrustedCheckOptionPrompt, ...)` 请求。宿主侧 accessibility 查询/动作、事件注入路径需要它；首次请求会触发系统弹窗（headless 后台进程弹窗需有人在桌面点击允许，因此**Runner 首次部署必须在有人值守的桌面会话预热一次授权**）。
- **屏幕录制（Screen Recording）**：若 `baguette` 的某条路径回退到宿主窗口图像采集（如 `record`/`stream` 或窗口截图路径），需要屏幕录制权限；`describe-ui`/`tap` 主要依赖私有 Indigo/DeviceKit/辅助功能通道。是否在关闭屏幕录制权限后 `describe-ui`/`tap` 仍全部通过，列入 §6 桌面实测的可选验证项（本轮未改用户系统 TCC 设置）。
- **代码签名稳定性**：若 LaunchAgent 直接跑未打包、内容频繁改动的脚本或 ad-hoc 签名二进制，TCC 按 code requirement / cdhash 记录信任，代码变动后授权可能失效或再次弹窗。生产建议参照 Tern `lib/platform/src/mac/agent.rs` 的做法：
  - Runner 作为 **LaunchAgent**（`Contents/Library/LaunchAgents` 放进签名主 App bundle 内，用 `SMAppService` 注册，再用 `launchctl kickstart gui/<uid>/<label>` 启动——Tern 注释说明 `SMAppService` 只注册非 `RunAtLoad` 任务但不负责启动，`launchctl kickstart` 才是启动已注册任务的公开可靠方式）；
  - 或部署在**固定已签名**的独立 Runner 可执行文件上，保持 bundle id / Team ID / designated requirement 稳定。
- Tern `permission.rs` 另指出 macOS **不提供** Local Network 与 Developer Tools 的可靠预查询 API；涉及局域网设备调试或开发者工具权限时建议桌面会话预热一次。

## 3. 非交互 `child_process.spawn`（无 TTY）可行性结论

1. **协议层面完全适配非交互管道**：
   - `baguette` 的 `list`/`launch`/`describe-ui`/`tap` 均通过 stdout 返回单个 JSON 文档，`input` 通过 stdin/stdout 传 NDJSON，**不依赖交互式 TTY 或 readline 提示符**。
   - 脚本 `createNodePorts` 全部使用 `spawn(cmd, args, { shell: false, stdio: ['pipe','pipe','pipe'], detached: true })`：
     - 数组 argv（绝不拼接 shell 字符串，防止 label 含空格/引号时注入）；
     - stdin 非 TTY pipe 立即 EOF（`exec` 场景）或受控 NDJSON 写入（`input` 持久会话）；
     - `detached: true` 使每个 `baguette` 子进程独立进程组，超时时优先杀**自身进程组**（`-pid`）并兜底 `child.kill`，绝不按名字 `pkill`；
     - 显式 `timeoutMs` 上限（`bootstatus -b` 180s，其余命令 30–60s），超时 reject 进入 `finally` 清理。
2. **会话域前提比 TTY 更关键**：决定后台能否 boot/点击模拟器的关键不是“有没有 TTY”，而是：
   - 进程位于**用户图形登录会话 `gui/<uid>`**（Aqua）而非 root/ssh 的 Background 会话；
   - 责任进程（或 LaunchAgent 二进制本身）持有必需的 **TCC 辅助功能**权限；
   - Xcode 27 下若 Device Hub 抢占了输入面，即使所有 API 都 `ok:true` 也可能无效——必须靠 `--then-describe-ui` 的 `changed`/后续树验证识别，必要时对自有设备 `heal`。
   - 以上第 1、2、3 点在**本机真实模拟器上的实际通过情况**，由 §6 桌面命令实测确认后回填 §7；本轮不伪造真机点击成功结论。

## 4. U0 安全模型与 `--self-test` 覆盖矩阵（全部离线通过）

### 4.1 强制安全不变量（代码级硬编码，不可绕过）

1. 先快照运行前全部模拟器集合 **`U0`** 及其电源状态（`simctl list devices -j`）。
2. 只 `simctl create` **一个**名称严格等于 `Workstation-Spike-<随机后缀>` 的新模拟器，拿到 `createdUdid`。
3. **在任何 `boot`/`tap`/`delete`/`shutdown` 之前**执行三重校验（缺一即抛 `SimSafetyError`，退出码 3）：
   - `createdUdid ∉ U0`（绝不接管运行前已存在的 UDID）；
   - `createdUdid ∈ U_new = U1 - U0`（重新拉取列表确认它是本次新增）；
   - 重新拉取的设备行 `name` 同时满足 `startsWith('Workstation-Spike-')` 且 `=== requestedName`（防返回了别人的 UDID 或名称被篡改）。
4. `assertOwnedAction(targetUdid, action)` 包装**所有**后续针对 UDID 的动作（含 `boot`/`bootstatus`/`tap`/`input`/`heal`/`shutdown`/`delete`）：只要 `targetUdid ∈ U0`、不等于 `newUdid`、或 ownership 未验证通过，**在发出 `ports.exec` 之前直接抛 `SimSafetyError`**。
5. **绝不调用不带 UDID 的 `simctl shutdown`**（那会关闭所有模拟器），绝不使用通配 UDID；清理只针对通过全部校验的 `newUdid`。
6. `finally` 中 `shutdown` 与 `delete` 放在**互相独立的 `try/catch`** 中：任何一个抛错都记录进 `cleanup.errors`，另一个**仍然照常尝试**。若 `delete` 失败，不会为了“补救”去关闭或删除任何其它 UDID，只在报告中如实标出 `newUdidStillPresent: true`。
7. 清理结束后重新读取设备列表做 **U0 不变量复核**：`U0` 中每个 UDID 必须仍然存在，且每个 U0 设备的 `state`（Booted/Shutdown）与运行前完全一致；任一不满足立即将 `report.ok` 置 `false` 并写入 `u0_mutated` 错误。

### 4.2 `--self-test` 21 项断言清单（本次实跑全绿）

| # | 测试场景 | 验证的断言要点 |
| --- | --- | --- |
| 1 | `simctl create` 返回 U0 中已有 UDID（`UDID-USER-1`） | 抛 `SimSafetyError`（`reasonCode=u0_collision`）；**0 次** `tap`/`input` 调用；**0 次** `boot`/`bootstatus`/`shutdown`/`delete` 调用（连这个误返回的已有 UDID 也绝不删）；U0 完全保留 |
| 2 | 新 UDID 但设备名称无 `Workstation-Spike-` 前缀（假列表报 `UserOwnedPhone`） | 抛 `SimSafetyError`（`reasonCode=name_prefix_mismatch`）；0 次 tap/破坏性调用；该无前缀设备保留未被删除 |
| 3 | 正常假世界 happy path | 报告 `ok:true`；清理命令仅出现 `shutdown newUdid` 与 `delete newUdid`（不碰 `UDID-USER-*`）；U0 不变 |
| 4 | 清理阶段 `simctl delete` **抛异常** | `cleanup.errors` 记录 delete 异常；**`shutdown` 仍被尝试执行**；所有清理调用目标仅为 `newUdid`；U0 两个用户设备完好 |
| 4b | 清理阶段 `simctl shutdown` **先抛异常** | `cleanup.errors` 记录 shutdown 异常；**`delete` 仍被尝试执行**（反向独立 try/catch 也成立） |
| 5 | 模拟 U0 中用户设备电源状态在运行期间被外部改变 | 最终 U0 复核检出 `u0Preserved === false`，整体 `ok` 强制置 `false`，且脚本不会反向去改用户设备状态 |
| 6 | launchd plist/命令构造（含 `&`、`<`、空格等特殊字符路径） | `Label` 独立、`serviceTarget` 为 `gui/<uid>/<自己的label>`；`bootstrap`/`bootout` argv 只指向自己的 label；plist XML 正确转义 `&` 等字符 |
| 7 | 真实 CLI 子进程缺 env 调用 `--execute` / `--execute --test-launchd` | 进程退出码非零（2）；stderr/stdout 明确提及 `WORKSTATION_RUN_SIM_TESTS`；未 spawn 任何 simctl/baguette |

## 5. `--test-launchd` 实现说明

- 只有同时满足 `--execute` + `--test-launchd` + 环境变量 `WORKSTATION_RUN_SIM_TESTS=1` 才会真正执行（其它组合在非 dry-run 下拒绝）。
- 临时目录 `mkdtemp('/tmp/workstation-sim-launchd-...')` 中生成自己的 plist：
  - `Label: com.workstation.spike.mobile-<hex>`，`RunAtLoad: true`，`ProcessType: Interactive`；
  - `ProgramArguments`: `[process.execPath, SCRIPT_PATH, '--execute', '--launchd-child', <resultJsonPath>]`；
  - `EnvironmentVariables` 显式写入 `PATH` 与 `WORKSTATION_RUN_SIM_TESTS: '1'`（launchd job 默认不继承调用方 shell 环境变量！）。
- 执行 `/bin/launchctl bootstrap gui/<uid> <plistPath>`（数组 argv，不拼 shell），轮询等待 child 写出的结果 JSON（超时 200s）；`finally` **必须执行** `/bin/launchctl bootout gui/<uid>/<label>` 卸载自己的 label（失败也只记录错误，绝不 `bootout gui/<uid>` 整个域——那会杀掉用户全部 LaunchAgent！），然后才删除临时 plist 目录。
- 对比维度：父进程（桌面终端 `child_process.spawn`）报告与 `childReport`（launchd 子进程报告）各自记录 `pid/ppid`、`launchctlManagerName`（`Aqua` vs 其他）、`TERM`/`SSH_TTY` 环境、`describeUiKeys`、`accessibilityTap.navigated`/`touchTap.navigated`、`persistentInput` RTT 与 `healInvoked`，用于定位 launchd 下是否出现权限或窗口会话差异。

## 6. 用户在 Mac 桌面会话下的显式执行步骤（完成真机闭环）

> 前提：在已登录的 Mac 桌面会话（Terminal / iTerm2 / Tern 终端，非纯 SSH 非图形会话）中运行；终端 App 需已在 系统设置 → 隐私与安全性 → **辅助功能** 中授权（如遇到弹窗请在桌面点击允许）。

```bash
cd /Users/tbd/Git/Other/Workstation

# 0. 先跑离线门禁（已通过）
node scripts/spikes/probe-mobile-sim.mjs --self-test
node scripts/spikes/probe-mobile-sim.mjs --dry-run

# 1. 真机 spike（自建唯一 Workstation-Spike-* 设备，完成后只清理该设备，U0 自动断言不变）
WORKSTATION_RUN_SIM_TESTS=1 node scripts/spikes/probe-mobile-sim.mjs --execute > /tmp/workstation-mob-spike-desktop.json
echo "exit=$?"

# 2. 可选：同时跑 launchd gui/<uid> 对比（自动 bootstrap 临时 label 并 bootout）
WORKSTATION_RUN_SIM_TESTS=1 node scripts/spikes/probe-mobile-sim.mjs --execute --test-launchd > /tmp/workstation-mob-spike-with-launchd.json
echo "exit=$?"
```

预期判读字段：
- `report.ok === true`、`report.safety.u0Preserved === true`、`report.cleanup.newUdidStillPresent === false`；
- `accessibilityTap.navigated === true` 与 `touchTap.navigated === true`（若某个为 false，查看对应 `answerPreview` 与 `hint`，可能是 Xcode 27 Device Hub 输入面劫持或辅助功能权限未授予）；
- `persistentInput.streamAvgRttMs` 对比 `persistentInput.singleShotAvgMs`（验证持久会话省去每次约 1s 进程启动的加速比）；
- 若 `steps.healInvoked === true`：确认该设备在创建前不存在，且 `heal` 只作用于 `newUdid`（报告 `steps.healNote` 已写明 SpringBoard 重启）。

## 7. 真机实测结果记录（待桌面显式执行后回填）

- 桌面 `--execute` 结果：**待执行**（命令见 §6，输出建议存 `/tmp/workstation-mob-spike-desktop.json`，不入库敏感截图/日志，仅将结论与延迟数字摘录到此处）。
- `--test-launchd` 对比结果：**待执行**。
- 回填模板：
  - `accessibilityTap`：`navigated = <...>`，`changed = <...>`；
  - `touchTap`：`navigated = <...>`，`changed = <...>`；
  - 持久 `input` 3 条 RTT：`<r1 / r2 / r3 ms>`，单发进程均值 `<ms>`，持久均值 `<ms>`；
  - 是否遇到 Xcode 27 Device Hub 输入面失效：`<是/否>`，是否触发 `heal`：`<是/否>`（若触发，已确认仅重启自有设备 SpringBoard）；
  - U0 不变量（UDID 集合与电源状态前后完全一致）：`<true/false>`；
  - launchd `gui/<uid>` 下 `launchctlManagerName` 与点击表现差异：`<...>`。
