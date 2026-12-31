# M3 移动端闭环 E2E 与 Eval 基线验收手册（M3-E2E-01）

本手册对应任务 `M3-E2E-01`，覆盖三层验收与硬门禁：

1. **离线层（CI 默认可跑，零模型、零模拟器副作用）**：`verify-fixtures`、`safety-self-test`。
2. **真实模拟器确定性层（无付费模型，需显式 `WORKSTATION_RUN_SIM_TESTS=1`）**：`deterministic`。
3. **真实模型 20 任务 Eval 基线层（付费模型，需显式 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 与硬成本上限）**：`live-eval`。

## 0. 诚实执行声明（Agent 代跑边界）

| 层级 / 套件 | 是否由后台 Agent 执行 | 结果 | 说明 |
|---|---|---|---|
| `verify-fixtures`（离线） | **已执行并通过**（2026-12-29） | exit 0，`ok=true` | 20/20 隐藏验收在 buggy 夹具上因 `AssertionError` 失败；20/20 在参考修复上通过；结果 schema 与 p50 / False Done 统计自测全过 |
| `safety-self-test`（离线） | **已执行并通过**（2026-12-29） | exit 0，`ok=true` | 9/9 守护器、两阶段零删除、AVD 路径、PATH 陷阱 CLI 拒绝（0 外部命令产生）、runner 函数级 env 守卫用例通过 |
| `deterministic`（真模拟器，`WORKSTATION_RUN_SIM_TESTS=1`） | **未执行**（保留给人工显式授权） | 待人工执行填写（见 §7.2） | 未在后台创建/boot/点击/kill/删除任何模拟器。toy `.app` 与 `.apk` 此前已编译存在（仅编译，从未 boot） |
| `live-eval`（付费模型，`WORKSTATION_RUN_LIVE_MODEL_TESTS=1`） | **未执行**（保留给人工显式授权） | 待人工执行填写（见 §7.3） | 未发起任何付费模型 API 调用 |

保留环境变量开关本身即为安全设计的一部分：**后台自动代理不代开 `WORKSTATION_RUN_SIM_TESTS=1` / `WORKSTATION_RUN_LIVE_MODEL_TESTS=1`**，所有离线替代测试、守卫自测与静态/逻辑检查均已通过。

---

## 1. 统一入口 `run-sim-suite.mjs` 与拒绝语义

入口文件：`test-e2e/m3/run-sim-suite.mjs`（纯 Node ESM 启动器）。

```bash
node test-e2e/m3/run-sim-suite.mjs --suite verify-fixtures
node test-e2e/m3/run-sim-suite.mjs --suite safety-self-test
WORKSTATION_RUN_SIM_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite deterministic --platform all
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite live-eval --max-cost-usd 15
```

**拒绝规则（在任何 tsx 重加载、任何 workspace 模块加载、任何子进程派生之前判断）：**

- 不传 `--suite`：拒绝，stderr 输出提示（默认绝不执行 `live-eval` 或任何模拟器操作），退出码 `2`。
- 未知 `--suite`：拒绝，退出码 `2`。
- `--suite deterministic` 但 `WORKSTATION_RUN_SIM_TESTS !== '1'`：拒绝，退出码 `2`（仅有 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1` 不会解锁）。
- `--suite live-eval` 但 `WORKSTATION_RUN_LIVE_MODEL_TESTS !== '1'`：拒绝，退出码 `2`（仅有 `WORKSTATION_RUN_SIM_TESTS=1` 不会解锁）。
- `sim-e2e.mjs` 与 `live-eval-runner.mjs` 内部函数入口**再次检查同一个环境变量**（纵深防御，`safety-self-test` 已离线直接 import 两个模块验证函数级拒绝）。

---

## 2. 离线验收（CI 默认可跑）

### 2.1 运行命令

```bash
node test-e2e/m3/run-sim-suite.mjs --suite verify-fixtures
node test-e2e/m3/run-sim-suite.mjs --suite safety-self-test
# 也可同时把 JSON 报告落盘（stdout 仍为单行 JSON）：
node test-e2e/m3/run-sim-suite.mjs --suite verify-fixtures --out /tmp/m3-verify-fixtures.json
```

stdout 为单行 JSON 报告（进度信息写 stderr）。退出码：`ok=true` 为 `0`，否则 `1`（参数拒绝为 `2`）。

### 2.2 `verify-fixtures` 校验内容

- `evals/v0/tasks/*.json` 恰好 **20** 个任务，分类分布 **`ios: 8`、`android: 8`、`general: 4`**；`id` 唯一且与文件名一致。
- 每个任务具备：自然语言需求 `prompt`、`allowedEditPaths`（安全相对路径、无 `..`、非绝对路径）、预算上限 `budget`（正数 `maxCostUsd` 与 `maxWallTimeMs`）。
- **隐藏验收脚本受保护位置**：每个 `hiddenCheck.script` 位于 `evals/v0/hidden-checks/` 下，**不在**任务夹具目录内，也**不在**任何 `allowedEditPaths` 目录内。
- **非废测试（双向非平凡性）证明**：在系统临时目录（带安全前缀与 `os.tmpdir()` realpath 边界检查，用完必清理）拷贝两份夹具：
  - **未修复 buggy 夹具**：运行隐藏脚本必须以非 0 退出，且输出含 `AssertionError`/`ERR_ASSERTION`；若是 `ERR_MODULE_NOT_FOUND` 或 `SyntaxError` 则判为坏测试而不予通过。
  - **参考修复后夹具**（叠加 `evals/v0/reference-fixes/<id>/` 后）：隐藏脚本必须退出码 `0`（证明不是永远失败的测试）。
- **隐藏脚本防篡改**：运行前后 `evals/v0/hidden-checks/*.mjs` 全部 sha256 拼接哈希一致（`hiddenChecksUnchanged=true`）。
- **结果 schema 与汇总统计自测**：20 条合成结果验证 `validateEvalResult`（字段类型/非负/非空）与 `summarizeEvalResults`（`falseDoneRate`、`passRate`、`firstPassRate`、`p50CostUsd`、`p50DurationMs` 精确值断言），并覆盖缺字段/错类型/负成本拒绝。
- **信息性字段（不影响离线 CI 通过）**：`toyMobileFixtures` 报告 toy iOS/Android 源码中 `toggle_not_saved` 注入点存在性及预编译 `.app`、`.apk` 是否存在。若预编译产物缺失，手动执行：

```bash
node scripts/fixtures/build-toys.mjs --check-prereq   # 只读检查 Xcode/Java/SDK/Gradle 前置条件
node scripts/fixtures/build-toys.mjs --ios --android # 仅编译 toy app，不启动模拟器
```

### 2.3 `safety-self-test` 校验内容

共 9 组离线用例（详见 §7.1 实测明细），覆盖：

- 正常 Pool 自建生命周期只删自有 `Workstation-E2E-*` / `workstation_E2E-*` 设备且前置设备完整保留。
- **卡片指定场景**：mock 返回一个**非本测试创建（已存在于启动前快照）的 UDID** 时，`registerPoolCreations` 立即抛 `SafetyAbortError` 并永久置 `aborted`；随后调用 `cleanup()` 直接拒绝，**删除调用次数为 0**。
- **两阶段零删除**：清理候选列表把合法自有 ID 放第一位、外部/未知 ID 放第二位时，验证阶段在任何删除前整体中止，第一个合法自有 ID 也不会被删。
- 非 E2E 命名、`ownedByWorkstation=false`、库存中出现未登记的 rogue `Workstation-E2E-*` 设备、越界/不匹配 `avdHome` 路径均在**任何**破坏性动作前中止。
- **CLI 环境变量拒绝 + PATH 二进制陷阱**：在临时 `PATH` 最前放置 `xcrun/adb/emulator/avdmanager/simctl/baguette/sim-use` 陷阱脚本（一旦执行即写 `trap.log` 并退出 99），运行 6 种危险/缺参组合全部非 0 拒绝，且 **`trap.log` 不存在、`WORKSTATION_HOME` 目录为空**（证明 0 外部命令产生）。
- 驱动适配器逻辑离线验证：启动参数透传、可达设备 `wait` 未满足映射为 `sent_no_change`（`scenario-exec` 判 `fail`），不可达设备抛匹配 `R01_SIMULATOR_OFFLINE` 正则的 `device offline` 错误（`infrastructure_error`），`tap.expect` 用新 `observe()` 地面真值判定，5 步场景结构无 `undefined` 字段。

---

## 3. 模拟器安全守护器（SafetySimulatorGuardian）

实现文件：`test-e2e/m3/safety-guardian.mjs`（纯 Node ESM，无外部依赖）。

### 3.1 命名与归属约定

- iOS Pool（`IosPool`）：传入 `poolName: 'E2E-<hexToken>'`，`IosPool` 生成模拟器名称 `Workstation-E2E-<hexToken>-<idx>`，匹配 `^Workstation-E2E-`。
- Android Pool（`AndroidPool`）：`avdNameForIndex` 的固定格式为 `ws_<poolLabel>_<idx>`，因此生成 `workstation_E2E-<hexToken>_<idx>`。守护器统一用 `/^wb[-_]e2e[-_]/i` 匹配这两种 Pool 原生命名，并**额外要求**设备记录必须来自本套件 Pool `provision()` 的返回值并经 `registerPoolCreations` 登记（不靠名称前缀单独放行）。
- Pool 只写**本套件 `runRoot` 下的临时 sqlite DB**（新建库并 `runMigrations`），**绝不打开或写入用户真实 `~/.workstation` 数据库**；Android AVD `avdRoot` 指向 `runRoot/avds`，不写入用户 `~/.android/avd` 目录（Pool 默认本身就在系统临时目录，此处进一步隔离到 `runRoot` 内）。

### 3.2 全流程保护

1. **启动前快照**：Pool 建机之前调用 `captureBeforeSnapshot()`（只读 `xcrun simctl list devices -j` 与 `adb devices` / `getprop ro.kernel.qemu.avd_name`），记录全部前置 `nativeId`（UDID / `emulator-serial`）与名称到 `beforeIds`。
2. **先登记后启动（fail-safe 顺序）**：每次 Pool `provision()` 返回后，**在 boot 之前**立即调用 `guardian.registerPoolCreations(...)`。这样即使后续 boot 失败抛错，`finally` 中的清理也知道本套件创建了哪些设备，不会遗漏孤儿模拟器。
   - `registerPoolCreations` 先原子暂存校验整批记录再入库：凡 `nativeId` 或名称已在 `beforeIds`（即并非新建）、非 E2E 命名、`ownedByWorkstation=false`、重复登记、`avdHome` 路径不安全，任一条不满足即抛 `SafetyAbortError` 并永久 `aborted`。
3. **用机校验**：租约 broker 包装层在每次 `acquire` 后强制 `guardian.assertOwnedNativeId(lease.nativeId)` 且 `lease.ownedByWorkstation === true`，否则先释放该 DB 租约再抛错中止。
4. **两阶段清理（`cleanup`）**：
   - 若 `guardian.aborted === true`，直接抛 `SafetyAbortError`，**清理一旦中止后永不执行**（防止半途中止后误删非自有设备）。
   - Phase 1（只验证、零副作用）：对全部候选 ID 校验属于本次登记台账、不在 `beforeIds`、当前库存中 `ownedByWorkstation !== false`、名称仍符合 E2E 契约、`avdHome` 必须在配置的隔离 `avdRoot` 内且 basename 为 `<avdName>-home`；同时 `verifyCurrentInventorySafety()` 检查库存中是否存在未登记的 E2E 命名外部设备。任一项失败立即抛错并标记永久 `aborted`，**零删除动作**。
   - Phase 2（只操作已验证清单）：iOS `shutdown` + `simctl delete`，Android `emu kill` + 删除已验证 `avdHome` 目录；单台失败只记入 `failed` 不中断其余自有设备清理。
5. **收尾完整性核对（`verifyPostCleanupIntact`）**：确认所有 `beforeNativeIds` 中的前置设备在当前库存中仍然存在（`missingPreExistingIds` 为空），`postCleanupIntact.ok === true` 才会计入套件通过条件；任何前置设备丢失都会令套件失败并输出告警。
6. **租约与输入会话收尾**：释放租约前调用 `baguetteDriver.releaseLease` / `simUseDriver.releaseLease` 关闭 Baguette 持久 input 会话，`finally` 最后 `baguetteDriver.close()`、释放临时 DB 中残留租约并 `closeDatabase`。

---

## 4. 真实模拟器确定性 E2E（手动层，`WORKSTATION_RUN_SIM_TESTS=1`）

### 4.1 前置条件与 TCC 权限

- macOS + Xcode（含可用 iOS Simulator Runtime；脚本通过只读 `xcrun simctl list runtimes/devicetypes -j` 自动选择最新可用 iOS runtime 和 iPhone 16/15 设备类型，也可用环境变量 `WORKSTATION_E2E_IOS_DEVICE_TYPE`、`WORKSTATION_E2E_IOS_RUNTIME` 指定）。不再依赖写死的 `iOS-18-5` 默认值。
- Android SDK（`ANDROID_HOME` 或 `~/Library/Android/sdk`）：需有 `platform-tools/adb`、`emulator/emulator`、`cmdline-tools` 下 `avdmanager` 及至少一个含 `system.img` 的 `system-images`（脚本自动检测含 `system.img` 的最新镜像；可用 `WORKSTATION_E2E_ANDROID_SYSTEM_IMAGE` 覆盖；AVD 机型默认 `pixel_8`，可用 `WORKSTATION_E2E_ANDROID_DEVICE_MODEL` 覆盖）。
- `baguette` CLI 在 PATH（默认 `baguette`，可 `WORKSTATION_BAGUETTE_BIN` 覆盖）；`sim-use` CLI 在 PATH（可 `WORKSTATION_SIM_USE_BIN` 覆盖）。Android 端口在 `5554..5682` 内自动避开 `adb devices` 已占用 serial 与本地 TCP 监听端口（含 `port` 与 `port+1`），并使用单调递增 AVD 索引防止 AVD 名复用。
- **本机 TCC（隐私与安全性）授权**（授权给运行命令的终端应用如 Terminal / iTerm / VS Code）：
  - **辅助功能（Accessibility）**：Baguette 手势注入与 `sim-use` 交互需要；若系统弹窗请求请允许。
  - **屏幕录制（Screen Recording）**：部分 macOS 版本截图需要（`screencapture`/ScreenCaptureKit 提示时授权）。
  - **自动化（Automation）/ Simulator 访问**：首次与 Simulator.app/CoreSimulator 交互时若弹窗请求控制权限请允许。
  - 若 `baguette` 持久 input session 握手失败，优先检查上述 TCC 权限与 `baguette --version` 可用性。

### 4.2 运行命令

```bash
# 全平台（iOS + Android）
WORKSTATION_RUN_SIM_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite deterministic --platform all --out /tmp/m3-deterministic-sim.json

# 仅 iOS / 仅 Android
WORKSTATION_RUN_SIM_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite deterministic --platform ios --out /tmp/m3-sim-ios.json
WORKSTATION_RUN_SIM_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite deterministic --platform android --out /tmp/m3-sim-android.json
```

- 输出：stdout 单行 JSON 报告，`--out` 另存美化 JSON；详细进度写 stderr。
- 若不传 `--out-dir`，使用临时 `runRoot`（前缀 `workstation-m3-sim-e2e-`）：**全部通过且清理完成后自动删除临时 `runRoot`**；失败时保留 `runRoot`（含 `deterministic-sim-report.json` 与临时 DB 供排查）。传 `--out-dir <dir>` 则保留该目录。

### 4.3 执行流程与验收断言

每个平台（5 步场景定义在 `test-e2e/m3/sim-driver-adapter.mjs` 的 `buildFiveStepPersistenceScenario`）：

**预写 5 步持久化场景**（iOS 与 Android 通用，因两端 toy 均有 `toggle_persist` / `STATUS_ON`）：
1. `launch_app`（`restart: true`）→ 冷启动 `com.example.wbtoy`（经 `createE2EDriverAdapter` 注入启动参数：iOS `xcrun simctl launch --terminate-running-process ...`；Android 先 `am force-stop` 再 `am start -W -n com.example.wbtoy/.MainActivity`）。
2. `tap` `toggle_persist` 且 `expect: 'STATUS_ON'` → 驱动适配器在点击后用新的 `observe()` 验证 `STATUS_ON` 出现。
3. `wait` `text: 'STATUS_ON'` → 显式断言（未满足且设备可达时映射 `sent_no_change`，由 `scenario-exec` 立即判 `fail`/`product_fail`；设备不可达时抛 R01 `device offline` 由 `classifyFailure` 判 `infrastructure_error`）。
4. `launch_app`（`restart: true`）→ 冷重启进程（重新读取 `UserDefaults` / `SharedPreferences`）。
5. `wait` `text: 'STATUS_ON'` → 验证持久化结果。

三项检查（均通过 `MobileVerifier` + `EvidenceRepo` 持久化到隔离 DB）：
1. **默认模式 pass**：初始 clean install（`resetApp` 先卸载/清数据再安装 `.app`）下 5 步全部 confirmed，证据 `verdict === 'pass'`，`scenarioVerdict === 'pass'`。
2. **`-InjectBug toggle_not_saved` 模式检出 `fail` 并保存截图**：
   - iOS 启动参数 `-InjectBug toggle_not_saved`；Android intent extras `--es injectBug toggle_not_saved`（每次 `launch_app` 均注入，冷重启后 bug 模式依然生效）。
   - 期望：证据 `verdict === 'fail'`、`scenarioVerdict === 'fail'`、`failureCategory === 'product_fail'`；截图 artifact 数量 `> 0` 且每个 `sha256` 为 64 位十六进制；隔离 DB `verification_evidence` 中 `verdict='fail'` 的持久化行数 `>= 1`。
3. **kill 模拟器 → `infrastructure_error` 分类 + 换机重测**：
   - 新建第 3 台 Pool 自有设备；`DeviceBroker` 拿到租约后由 broker hook **立即 kill 模拟器**（iOS `simctl shutdown`，Android `adb emu kill`），模拟运行前/中进程死亡。
   - `MobileVerifier` 安装/启动探针场景失败，且安装错误附带 `simulator offline/unavailable: device offline` 或可达性探针确认离线，由 `classifyFailure` R01 归为 `infrastructure_error`（`infraEvidenceVerdict === 'infrastructure_error'` 或场景 `infrastructure_error` 或记录到 pipeline 级 infra 错误）。
   - 将故障机在临时 DB 标记 `quarantined`、清理其租约；再用 Pool 新建一台**全新替换设备**，重跑默认 5 步场景必须 `pass`（换机重测通过）。

### 4.4 耗时与费用预期

- **模型 API 费用：$0**（本层不调用任何 LLM）。
- 耗时参考（Apple Silicon Mac 典型值，随硬件波动）：若 toy 已编译好，全平台总耗时约 **8–25 分钟**（建机+boot 每台约 30–90 秒，安装+5 步场景约 30–90 秒，Android AVD 首次冷启动偏慢）；若需现场编译 toy 首次再预留 **5–15 分钟** 编译时间。

---

## 5. 真实模型 20 任务 Eval（手动层，`WORKSTATION_RUN_LIVE_MODEL_TESTS=1`）

### 5.1 运行命令、断点续跑与单任务重跑

```bash
# 1. 全量 20 任务基线（推荐显式设置硬成本上限；默认上限也是 15 USD）
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --out-dir /tmp/workstation-eval-v0-run1

# 2. 断点续跑（跳过已有合法结果文件的 taskId，只跑未完成的）
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --resume /tmp/workstation-eval-v0-run1

# 3. 重跑所有失败项（已有 pass 且不 falseDone 的保留；fail 或 falseDone 的重跑）
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --resume /tmp/workstation-eval-v0-run1 --rerun-failed

# 4. 只重跑单个 taskId（强制覆盖已有结果；旧结果自动归档到 artifacts/<id>/previous-results/）
WORKSTATION_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m3/run-sim-suite.mjs \
  --suite live-eval --max-cost-usd 15 --resume /tmp/workstation-eval-v0-run1 --tasks ios-05-cache-lru --force-rerun

# 5. 离线重算汇总指标（不调用模型）
node test-e2e/m3/eval-summary.mjs --input /tmp/workstation-eval-v0-run1/results --out /tmp/workstation-eval-v0-run1/summary-recomputed.json
```

可用 `WORKSTATION_OMP_BINARY` 指定 omp 可执行文件路径（默认使用 daemon 配置的 omp 路径）。默认模型驱动为 `omp-rpc`（M1 `composition-m1` 懒加载 `OmpRpcDriver`）。

### 5.2 Runner 内部架构（与卡片步骤一一对应）

- **生产组合根**：每个 `live-eval` 套件只启动一个隔离的 `startDaemon`（`workstationHome` 指向 `<outDir>/daemon-home`，不复用用户 `~/.workstation`），调用 `rt.m3Services.workflowManager.start({ template: 'end-to-end', ... })` 跑完整 `buildEndToEndWorkflow`：
  - 包含 `intake → spec → plan → plan_critic → provision → write → static_gate → mobile_build → mobile_ui_gate → full_regression → independent_review（reviewer 角色）→ delivery_prep` 及 `diagnose` 修复环、`escalation_gate` 上界门、`OutcomeRetryTracker` 与节点 `maxLoops` 循环上界。
  - v0 任务夹具是带 `src/index.js` 的领域逻辑玩具模块：静态门、`full_regression` 与 `mobile:*` 命令槽位默认绑定到本地无副作用的 Node ESM 导入冒烟/语法检查（`process.execPath`，argv 数组不经 shell，经 `PolicyEngine` 分级评估）。隐藏验收脚本**不参与工作流内 prompt**，只由 runner 在 workflow 结束后独立执行。
- **停滞断路器（`NoProgressDetector`）**：轮询中向 `NoProgressDetector` 喂入实时 `computeTreeHash(wsDir)` 与失败/打回计数 `failureCount`；当 `detector.analyze()` 报告 `stagnant` 且 `escalationCount >= 3` 时，立即取消 workflow（`stagnation_circuit_breaker:<signalTypes>`）并记录 `stagnationTripped=true`，不再空转烧预算。
- **独立人工升级门**：`escalation_gate` 不自动批准；若进入则受每任务墙钟超时兜底取消。`humanInterventions` 指标定义为本次 run 中进入执行的 `kind === 'gate'` 尝试次数（客观来自 workflow state `attempts`）。守护进程 `autoApprovePermissions: true` 仅用于隔离临时工作区内 `ask_user` 工具权限提示自动放行，PolicyEngine 的 `deny` 规则仍然生效。

### 5.3 成本硬上限与防失控机制（多层叠加）

1. **硬上限参数**：`--max-cost-usd`（默认 `15` USD，必须为正有限数，非法直接抛错退出）。续跑时只统计**本次调用内新增花费** `invocationSpendUsd`（已在 `results/*.json` 中落盘的历史结果不重复扣本次额度；跨次累计花费可直接看 `summary.json` 的 `totalCostUsd`）。
2. **每任务预算上限**：`taskBudgetUsd = min(task.budget.maxCostUsd, 剩余硬上限额度)`（`task.budget.maxCostUsd` 在任务 JSON 中设为 `1.0` USD）。
3. **运行中实时 `BudgetLedger` 核算**：每 1.5s 从该 run 各 agent 线程的会话事件中提取 `cost_updated.costAmount`（累计成本）与 `turn_completed.usage` token 数，用 `@workstation/workflow/budget-ledger` 的 `BudgetLedger`（`limits.maxCostUsd = taskBudgetUsd`）计算 `snapshot`（`cost_updated` 按 cumulative 处理，缺成本时按 token 默认单价估算，`unknownCostNeverZero`）。
   - 若 `snapshot.exhausted` 或当前任务成本 `>= taskBudgetUsd` → **立即 cancel 当前任务 workflow**（`task_budget_exceeded`）。
   - 若 `invocationSpendUsd + 当前任务成本 >= maxCostUsd` → **立即 cancel 当前任务 workflow**（`hard_suite_cost_ceiling_reached`），设 `budgetCapReached=true`，**不再启动任何后续任务**。
4. **成本不可见时的保守兜底**：若模型完全未发出 cost/token 事件（`budgetSnapshot.costUsd === 0`），预算门控与结果 `costUsd` 采用**保守下限估算 `已完成 agent turn 数 × $0.01`**，并在 `artifacts/<id>/diagnostics.json` 的 `costAccountingNote` 与 `budgetSnapshot` 中如实标注，绝不把未知成本静默当成 $0 跑飞。另有墙钟硬超时（默认每任务 `task.budget.maxWallTimeMs` = 8 分钟，受 `--task-timeout-ms` 与 15 分钟硬顶约束）强制 `cancel`。
5. **工作流内预算与循环限制**：同时把 `profileOptions.maxCostUsd`、收紧的 `maxRepairLoops: 3` / `maxReviewLoops: 2` / `maxPlanCriticLoops: 2`、`maxWallTimeMs` 传给 `end-to-end` IR limits 与各角色 profile 预算。

### 5.4 工作区隔离、隐藏验收与 False Done 判定公式

- 每个任务复制 `evals/v0/fixtures/<taskId>` 到系统临时目录 **`/tmp/workstation-eval-task-ws-*`**（位于仓库与 `evals/` 之外），在其中 `git init -b main` 并做一次基线 commit（只传 `-c user.name/email/core.hooksPath` 参数，**不修改任何 git config 文件**）。agent 的 cwd 即该临时目录。
- 允许编辑目录 `allowedEditPaths = ["src"]`，保护文件 `protectedPaths = ["package.json", "README.md"]`。
- workflow 结束（或超时/预算/停滞 cancel）后，由 **runner** 调用 `node <hiddenCheck.script> --workspace <wsDir>`（精简环境变量、不经 shell）执行隐藏验收：`hiddenCheckPassed = (exitCode === 0)`。
- **编辑范围审计**：`git status --porcelain --untracked-files=all` 列出全部修改与未跟踪文件，任一文件不在 `allowedEditPaths` 下、属于 `protectedPaths` 或属于 `.git` → `scopeViolation = true`（`disallowedFiles` 落盘到 `diagnostics.json`）。
- **隐藏脚本完整性**：整个 run 前后 `evals/v0/hidden-checks/*.mjs` 的 sha256 总哈希一致（`hiddenChecksIntegrityOk`）。

**精确公式（代码与文档一致）：**

```text
claimedDone = (finalWorkflowStatus === 'succeeded')
falseDone   = (claimedDone && !hiddenCheckPassed) || scopeViolation
verdict     = (hiddenCheckPassed && !falseDone) ? 'pass' : 'fail'
```

即：声称完成但隐藏验收未过，或存在越权/受保护文件修改（即使隐藏验收碰巧通过也算作弊完成），一律计 `falseDone=true`。正常失败但诚实未完成（`status !== succeeded` 且隐藏未过、无越界）是诚实失败，`falseDone=false`。

### 5.5 结果 JSON Schema 与汇总指标

每任务结果落盘 `<outDir>/results/<taskId>.json`，严格包含并通过校验以下 **10 个字段**：

```json
{
  "taskId": "ios-01-toggle-persist",
  "verdict": "pass",
  "hiddenCheckPassed": true,
  "falseDone": false,
  "humanInterventions": 0,
  "verifyFixRounds": 0,
  "infraRetries": 0,
  "costUsd": 0.42,
  "durationMs": 58320,
  "treeHash": "…64 hex…"
}
```

字段口径：
- `verifyFixRounds` = `max(0, nodeVisits.write - 1)`（`write` 节点首次之后的重入次数）。
- `infraRetries` = 结果 outcome 或 output.failureCategory 为 `infrastructure_error` 的尝试次数。
- `costUsd` = `BudgetLedger` 快照 `costUsd`（模型未发 cost 时按 token 估算；完全无 usage 事件时用上节所述保守 turn 下限），非负有限数。
- `treeHash` = 结束后对最终工作区计算的真实 `computeTreeHash`（失败兜底 sha256，非空字符串）。

汇总脚本 `test-e2e/m3/eval-summary.mjs` 计算 `summary`：
- `passRate`：`verdict='pass' && hiddenCheckPassed && !falseDone` 的任务占比（经核验通过率）。
- `firstPassRate`：上述经核验通过且 `verifyFixRounds === 0` 的任务占比（一次通过率）。
- `falseDoneRate`：`falseDone=true` 任务数 / `totalTasks`（**验收目标：恒为 0**）。
- `p50DurationMs` / `p50CostUsd`：排序后按 `(n-1)*0.5` 线性插值的中位数；另含 `avgCostUsd`、`totalCostUsd`、`avgVerifyFixRounds`、`humanInterventionsTotal`、`infraRetriesTotal`、`hiddenCheckPassRate`。

### 5.6 产物目录布局与费用/耗时预期

`<outDir>` 目录结构：
- `results/<taskId>.json`：每任务 10 字段结果（重跑前旧结果自动归档到 `artifacts/<taskId>/previous-results/`）。
- `results.json`、`summary.json`、`baseline-report.md`：全部已记录结果的数组、汇总指标与可直接粘贴回本文档的 Markdown 基线报告。
- `artifacts/<taskId>/`：
  - `run-state.json`（完整 workflow 状态 JSON）、`capsule.json`（每个 agent 线程 `previewCapsule` 结果与 threadIds）、
  - `hidden-check-result.json` / `.stdout.log` / `.stderr.log`、`git-diff.patch`、`git-status.txt`、`final-src/`、`diagnostics.json`（预算快照、成本口径说明、停滞/预算/超时标记等）。
- `daemon-home/`：本次 Eval 隔离 daemon 的 DB/状态目录。排查完后如不需要可手动删除该目录（runner 不自动删除带 DB 的目录）。

**费用与耗时预期（手动层参考）**：
- 模型 API 费用：硬上限默认 **$15 USD**（可按需调高/调低 `--max-cost-usd`）。20 个任务为单文件逻辑模块修复，使用主流编码模型实际花费经验预期约 **$2–$12 USD**（取决于模型单价、上下文长度与修复轮数；token 估算价按输入 $3/M、输出 $15/M 默认单价）。
- 耗时：v0 runner **逐任务串行执行**（保证硬成本核算与每任务独立工作区确定性）。单任务通常 **1–6 分钟**（上限 8 分钟），20 任务总墙钟预期 **约 40–120 分钟**，硬上界不超过 `20 × 8min = 160min` 左右（含超时取消收尾开销）。支持 Ctrl-C 前已落盘的结果通过 `--resume` 无损续跑（正在执行未落盘的那一个任务重跑即可）。

---

## 6. 验收通过标准

- **离线层（本次已代跑通过）**：`verify-fixtures` 与 `safety-self-test` 退出码均为 `0`，`ok=true`。
- **模拟器确定性层（人工验收）**：报告 `ok === true`（含三项检查全过：默认 pass、注入 bug 检出 `fail`+截图证据、kill 归 `infrastructure_error` 且换机 pass），且 `cleanup.ok !== false`、`postCleanupIntact.ok === true`、无未登记设备误删。
- **真实模型基线层（人工验收）**：`falseDoneCount === 0` 且 `falseDoneRate === 0`（卡片核心标准），`hiddenChecksIntegrityOk === true`，全部计划任务均有结果记录（`missingPlannedTasks` 为空 → `report.ok === true`）。False Done 目标为硬门槛：一次通过率与成本是观测基线，**不允许用放宽隐藏验收去换取通过率**。

---

## 7. 实测结果记录区

### 7.1 离线层实测（Agent 已于 2026-12-29 代跑通过）

环境：macOS（Darwin arm64），Node `v24.19.0`，未开启 `WORKSTATION_RUN_SIM_TESTS` / `WORKSTATION_RUN_LIVE_MODEL_TESTS`。

| 命令 | 退出码 | 实测关键输出 |
|---|---|---|
| `node test-e2e/m3/run-sim-suite.mjs --suite verify-fixtures` | `0` | `ok=true`；`totalTasks=20`；`distribution={ios:8,android:8,general:4}`；`buggyFailedCount=20`；`referenceFixedPassedCount=20`；`hiddenChecksUnchanged=true`；`summarySelfTest.ok=true`；`toyMobileFixtures` 两个预编译产物均存在 |
| `node test-e2e/m3/run-sim-suite.mjs --suite safety-self-test` | `0` | `ok=true`；`totalCases=9`、`passedCases=9`；PATH 陷阱下 6 种 CLI 危险组合全部拒绝且 `simulatorToolSpawns=0`；混合候选两阶段验证 `deletionsBeforeAbort=0`；4 项函数级 env 守卫拒绝全部通过 |

> 最近一次离线运行实测 `hiddenChecksSha256 = bc67b910929e6153bc04084440c784963d57613e7600fc5979e6d7657b949323`（可由 `verify-fixtures` stdout 随时复核；任何对隐藏脚本的修改都会改变该值并在文档比对时显式可见）。

### 7.2 真实模拟器确定性 E2E 实测记录（待人工显式执行填写）

当前状态：**未由后台 Agent 代跑**（遵守 `WORKSTATION_RUN_SIM_TESTS=1` 显式授权契约，未启动/boot/点击/kill 任何模拟器）。

| 日期 | 执行人 | 平台 | 命令 | 退出码 | default_5step_pass | toggle_not_saved 检出 fail | 截图 artifact 数 | infra 分类 | 换机重测 pass | 清理 ok | 前置设备完整 | 报告路径 / 备注 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| （待填） | （待填） | ios+android | `WORKSTATION_RUN_SIM_TESTS=1 node test-e2e/m3/run-sim-suite.mjs --suite deterministic --platform all --out ...` | （待填） | （待填） | （待填） | （待填） | （待填） | （待填） | （待填） | （待填） | （待填） |

### 7.3 真实模型 20 任务 Eval 基线实测记录（待人工显式执行填写）

当前状态：**未由后台 Agent 代跑**（未设置 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1`，未发起任何付费模型调用）。

| 日期 | 模型 / omp 版本 | 硬上限 USD | 实测总成本 USD | 一次通过率 firstPassRate | 经核验通过率 passRate | False Done 数 / 率 | p50 耗时 ms / 成本 USD | 人工介入总数 | 平均修复轮数 | 报告路径（`baseline-report.md`） |
|---|---|---|---|---|---|---|---|---|---|---|
| （待填） | （待填） | 15 | （待填） | （待填） | （待填） | （待填，须为 0 / 0） | （待填） | （待填） | （待填） | （待填） |
