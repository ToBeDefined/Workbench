# 本地验证、隔离环境与高风险 Spike 操作 Runbook

> **目的**：让执行任务的 agent/人类用**精确、已核实**的命令完成验证，不踩“命令参数猜错、误连用户真实 daemon、误碰用户模拟器、测试假绿、误花模型费用”五类坑。
> **安全总红线**：
> - 任何测试进程只清理**自己 spawn 记录的精确 PID/进程组**；禁止 `pkill`、`killall`、`sudo`、无 lease `git push --force`、`git reset --hard`、`--no-verify`、以及 `|| true` 假通过。
> - 不读写用户真实 Tern 配置与状态目录 `~/Library/Application Support/Tern`、默认 daemon socket；不读写真实 `~/.workstation` / `~/.workstation-runner`（测试一律 `mktemp -d`）。
> - **绝不触碰本机用户正在运行的模拟器**（撰写时 `baguette list` 可见一台运行中的 `iPhone 17 Pro Max - 26.3.1`）。所有模拟器测试只操作本测试刚创建、名称以 `WS-` 或 `ws_` 开头且通过 U0 差集校验的 UDID，并在结束后恢复原列表状态。
> - `verify` 默认离线安全：不调付费模型、不写真实 GitLab、不自动执行真实模拟器变更；真实外部验证通过显式 env 开关执行，并写进任务卡 `steps` 作为必做步骤。

---

## 1. 本机已核实的工具链事实（2026-12-28 实测）

| 工具 | 路径 / 版本（实测输出） | 备注 |
| --- | --- | --- |
| Node | `v24.19.0`（`node:sqlite` 内置可用，已实测建表/部分唯一索引/FTS5/CAS 查询通过） | 引擎要求 `>=24.0.0` |
| pnpm | `11.17.0` | 根 `pnpm-workspace.yaml` 需含 `packages/*`、`apps/*`、`clients/*` |
| Tern CLI / App | `command -v tern` → `/Applications/Tern.app/Contents/MacOS/tern`，版本 `tern 1.0.6 (d6485d8)` | 源码只读参考：`/Users/tbd/Git/Other/tern` |
| Tern 自带 omp | 文件存在于 `/Users/tbd/Library/Application Support/Tern/omp/bin/omp`（`M0-OMP-01` 指定首选路径，可用 `--omp` 覆盖） | 版本在 `M0-OMP-01` probe 时用 `omp --version` 实测核对（计划按 19.8.15 设计） |
| Xcode / xcresulttool | `Xcode 27.3` (`Build version 27C47`)；`xcrun --find xcresulttool` → `/Applications/Xcode-27.3.app/Contents/Developer/usr/bin/xcresulttool` | `xcresulttool` 具体子命令 flag 以 `xcrun xcresulttool --help` 实测为准（`M3-IOS-02` 专门做这一步） |
| glab | `glab 1.136.0 (bf1be9739)`（`/opt/homebrew/bin/glab`） | 参数坑多，见 §5 精确规则 |
| baguette | `0.6.0`（`/opt/homebrew/bin/baguette`） | 见 §4 |
| maestro | 存在于 `/Users/tbd/.local/bin/maestro` | `maestro test` 输出/设备 flag 由 `M3-UID-04` 先跑 `maestro test --help` 核验 |
| luau-lsp | 撰写时 PATH 中**未发现** `luau-lsp` | `M2-PLG-01` `verify.mjs --mode typecheck` 需支持工具缓存目录/PATH 定位并在缺失时明确非零报错提示安装，不静默跳过 |

---

## 2. 隔离 Tern daemon 与 pane 自动化测试（源码已核实参数）

以下 flag 与子命令语法**逐条核对自** `/Users/tbd/Git/Other/tern/app/tern/src/daemon/cli.rs`（`SYNTAX`、`VALUED`、`LAUNCH` 常量）、`daemon/mod.rs`（`SOCKET_ENV`、`socket_path`、`main`）与 `app/tern/src/main.rs`：

### 2.1 环境变量与 socket 选择规则
- **`TERN_CONFIG_DIR`**（`settings.rs:55` `CONFIG_DIR_ENV`）：隔离 `settings.json`、state 与插件目录，**必须设为临时目录**（如 `$TMPDIR/tern-cfg-XXXX`）。
- **`TERN_DAEMON_SOCKET`**（`daemon/mod.rs:817` `SOCKET_ENV`）与 `tern daemon --socket PATH`：指定隔离 session daemon 的 UDS 路径。
  - `socket_path()` 查找顺序：`$TERN_DAEMON_SOCKET` → `$XDG_RUNTIME_DIR/tern/daemon.sock`（若设了 XDG）→ settings 目录下 `daemon.sock`（`daemon/mod.rs:856-864`）。所以只要 export 了 `TERN_DAEMON_SOCKET` 与 `TERN_CONFIG_DIR`，所有 `tern ls`/`tern run`/`tern send`/`tern wait` 命令都会打到隔离 daemon。
  - **Tern 透传规则**（`main.rs:191-199` 附近）：Tern 启动 pane 内程序时会把 `TERN_CONFIG_DIR` 与 `TERN_DAEMON_SOCKET` 传入 pane 子进程环境——隔离 daemon 里的子进程执行 `tern` 也会连回隔离 daemon（有利隔离）；反之，若你在隔离 daemon 的 pane 里启动测试脚本，记得测试脚本自己也显式设置这两个 env，避免误继承外部环境。
- **daemon 生命周期命令**（`daemon/mod.rs:1004-1054`）：
  - 启动（前台进程，后台跑请用 spawn 并记录 PID，或 shell `&` 记录 `$!`）：`tern daemon --socket <SOCK>`（也可只设 `TERN_DAEMON_SOCKET`）。
  - 停止（只停该 socket 对应的 daemon，不写用户默认 socket）：`tern daemon stop --socket <SOCK>`。
  - 停止超时兜底：只对**本测试脚本自己 spawn 且记录下来的精确 daemon PID（及已核实的子进程组）**发 `SIGTERM`，再超时 `SIGKILL`；绝不按进程名批量杀。

### 2.2 精确脚本命令语法（来自 `cli.rs` `SYNTAX`）
```text
tern ls [--json]
tern inspect [--json]
tern new session NAME [--cwd DIR] [--keep-open] [--end-on-success] [-- COMMAND...]
tern new tab [SESSION] [--cwd DIR] [--keep-open]
tern split BLOCK right|down [--cwd DIR] [--keep-open]
tern run BLOCK COMMAND...
tern send BLOCK keys COMBO... | text TEXT | paste TEXT
tern wait BLOCK [--until exit|prompt|idle=MS] [--timeout SECONDS]
tern keep-open BLOCK on|off
tern capture BLOCK [--html|--ansi] [--scrollback] [--surfaces]
tern process BLOCK [--json]
tern events [--filter KIND,...]
tern close BLOCK
tern kill session SESSION
```
**易错点提醒**：
1. **`tern send` 必须带子动作**：写文本是 `tern send <BLOCK_ID> text "ls -la"`（**不是** `tern send BLOCK "ls -la"`）；发按键是 `tern send BLOCK keys Enter` / `keys ctrl+c`（具体 combo 写法以 `cli.rs` `keys` 解析为准）；粘贴是 `tern send BLOCK paste "多行文本"`。
2. **`--` 分隔符与 LAUNCH flags**：`LAUNCH` flag 只有 `--cwd`、`--keep-open`、`--end-on-success` 三个（`cli.rs:306`），放在命令名与 `--` 之间：`tern new session t1 --cwd /tmp/work --keep-open -- bash -lc 'echo ok; sleep 60'`。`M2-TST-01` 会写测试核对 `--` 后 argv 解析与实际 block id 输出格式。
3. **`--until` 合法值**：`exit`、`prompt`、`idle=MS`（如 `idle=1500`），`--timeout` 单位是**秒**（支持小数秒，`Duration::from_secs_f64`）。
4. **解析 ID 一律用 `--json`**：不要解析人类可读表格的列宽或颜色字符来提取 block id；用 `tern ls --json` / `tern new ... --json`（若该命令支持 `--json`：`cli.rs` 常见行为注明 `every verb also takes [--json]`，测试里优先 `tern ls --json` 按名称过滤匹配刚创建的 session）。

### 2.3 无 GUI 窗口存活策略（如实说明待验证项）
- Tern daemon 设计上会在“没有任何窗口/客户端需要它且没有 keep-open 需求”时 idle 退出（`daemon/mod.rs:105-107` 注释说明 daemon 在 `Request::Stop` 或 idle timeout 后退出）。
- 因此隔离测试的标准做法（`M2-TST-01` 任务）：
  1. 所有常驻测试 pane 加 `--keep-open`（或事后 `tern keep-open BLOCK on`）；
  2. 测试进程自己维持一个活跃连接（例如长驻 `tern events --filter ...` 子进程并读取其 stdout，或测试脚本本身持有 daemon client socket）作为**显式活跃租约**，防止 daemon 空闲退出；
  3. `M2-TST-01` 必须实测“无任何 GUI 窗口连接时 daemon 是否因 keep-open 而不退出、持续超过测试窗口（如 30–60s）”，把结论写进测试 notes；若默认行为不满足，以第 2 点长驻订阅流兜底。
- **不要用 `tern serve` 替代上述隔离 daemon 测试**：`tern serve` 是 dev 用 headless session（`main.rs:22-24` 注释明确它是 dev tool，在终端上跑还会提示去看 `tern remote serve`），适合驱动 TSP/UI 控制端点场景，不等同于生产 session daemon 的进程存活/恢复语义。
- **不要裸 shell 跑 `tern acp` 期待原生聊天界面**：`tern acp` 需要在 Tern pane 环境中运行（pane 上下文 env 由 Tern 注入；脱离 pane 直接跑会报需要 Tern pane 上下文）。测试 ACP 原生界面时，在**隔离 daemon** 内用 `tern new session ... -- tern acp workstation-omp`（或 `lib/acp/src/catalog.rs` custom agent 配置）启动到真实 pane 里，再用 `tern capture` / `tern wait` 验证。精确的 pane env 变量名（如 `TERN_PANE` 等）在 `M2` Facade 测试任务里以 `app/tern/src/acp` 源码核对为准，不硬编码猜测。

---

## 3. Tern 插件类型检查与 Headless UI 测试（本机 1.0.6 已实测跑通）

完整原理见 [`../../architecture/ui-stack-and-tsp.md`](../../architecture/ui-stack-and-tsp.md) §5。以下是**已实测可运行**的命令配方。

### 3.1 生成 Luau 类型定义与 `luau-lsp`
- 生成类型文件（在临时目录执行，避免在 git 工作区留下未跟踪的 `tern.d.luau`）：
  ```bash
  TMPD="$(mktemp -d)"
  /Applications/Tern.app/Contents/MacOS/tern plugin types "$TMPD"
  # 产出 $TMPD/tern.d.luau
  ```
- 官方 `luau-lsp` settings（`docs/src/reference/api.md`）：
  ```json
  {
    "luau-lsp.platform.type": "standard",
    "luau-lsp.sourcemap.enabled": false,
    "luau-lsp.types.definitionFiles": { "@tern": "/abs/path/to/tern.d.luau" }
  }
  ```
  - 被检代码使用**全局 `tern`**，**不要写 `local tern = require("tern")`**（`luau-lsp` 报 unknown require，尽管运行时 `require("tern")` 存在）。
  - 类型注解用 `BlockDef<MyState>`、`BlockCx`、`UiEvent`、`LensDef<S>`。
  - 注意 `tern.d.luau` 不区分当前文件是 host 还是 window，类型检查不会阻止 window 文件调用 `tern.block.define`；所以必须遵守 host/window/ui 三层目录不交叉 `require` 的纪律（见 `interface-freeze.md` §7.2）。
  - `luau-lsp` CLI 具体参数（如 `--definitions` 或 `--settings` 文件传入方式）在 `M2-PLG-01` 安装定位 `luau-lsp` 后先跑 `luau-lsp analyze --help` 核实再写进 `verify.mjs`。

### 3.2 `tern plugin test` 标准离线验证流程
官方命令（`docs/src/reference/cli.md`）：
```bash
tern plugin test DIR [SCENARIO...] [--out DIR]
```
- 它在**无窗口、无 daemon、不加载用户已安装插件**的独立 headless Tern 中运行，自动加载 `DIR` 下的插件包，跑 `.txt` 场景并默认出 light + dark 两组结果。
- `TERN_CONFIG_DIR` 设临时目录做双保险。
- **`SCENARIO` 传绝对路径**（实测相对 `tests/x.txt` 在非对应 cwd 下报 `no scenario ... (not a file, directory or goldens name)`，退出码 2）。
- **何时需要 `STENCIL_FIXTURE_ROOT`**：
  - 只含 `shot <name>` 的简单场景：不设 `STENCIL_FIXTURE_ROOT` 也能跑（实测退出 0 并产出 PNG 与 layout JSON）；
  - 含 `palette`/`key`/`click`/`run` 等交互命令的场景：**必须设 `STENCIL_FIXTURE_ROOT=/Users/tbd/Git/Other/tern/app/tern`**（Tern 源码的 app crate 目录，内含 `goldens/`），否则退出码 2 报 `set STENCIL_FIXTURE_ROOT to the app crate directory containing goldens`。`verify.mjs` 通过参数 `--fixture-root` 或 env `WORKSTATION_TERN_FIXTURE_ROOT` 接收该路径（若用户机器没有 Tern 源码 checkout，`verify.mjs` 在 `--mode smoke` 中应允许回退到无需 `STENCIL_FIXTURE_ROOT` 的临时测试宿主 `init` 同步断言模式 + 纯 `shot`，保证干净环境离线可跑；CI 专用 Mac 配好 fixture root 后跑完整交互场景）。

### 3.3 三重防假绿判定（所有 `--unit`/`--mode smoke`/`--mode ui` 必须实现）
1. 子进程退出码 `=== 0`。
2. 捕获的全部 `stdout + stderr` **不包含**以下任一子串：
   - `plugin failed to load`（**实测插件运行期加载失败 `tern plugin test` 退出码仍是 0！只打 WARN 继续出图**）
   - `runtime error:`
   - `WARN tern_plugins`
3. `--out` 目录下生成的 `*.layout.json` 文件存在且 `JSON.parse` 成功，且元素数组 `elements` 非空。

### 3.4 已实测跑通的“打开 block → 点击按钮 → 断言 DOM 变化”完整模板
以下配方在本机 Tern 1.0.6 上实测 **1.3 秒内跑完、退出码 0、断言成功**（点击后 class 从 `workstation-mission-root` 变为 `workstation-mission-root workstation-state-clicked` 并出现在 layout JSON）：

场景文件 `scenario.txt`（传入绝对路径）：
```text
palette "New Mission Control"
wait 200
key Enter
wait 500
click "button.workstation-approve-btn"
wait 500
shot after-click
```

对应的插件侧最小契约形态（与 `longrun` 官方示例一致）：
```lua
-- host.luau
tern.block.define("mission", {
	init = function(cx: BlockCx, _args: { string }, _saved: any)
		return { clicked = false }
	end,
	model = function(state, _cx)
		return { clicked = state.clicked }
	end,
	event = function(state, ev: UiEvent, _cx)
		if ev.ev == "resolve" and ev.key == "gate:g1" and ev.value == "approve" then
			state.clicked = true
		end
	end,
})
```
```lua
-- ui.luau（`draw` 在 mount/update 中幂等调用，ui.el 是 keyed upsert）
local function draw(ui, model)
	ui.el("root", "", "section")
	ui.classes("root", if model.clicked then "workstation-mission-root workstation-state-clicked" else "workstation-mission-root")
	ui.el("approve", "root", "button")
	ui.classes("approve", "workstation-approve-btn")
	ui.text("approve", "Approve")
	ui.bind("approve", "click")
end
return {
	mount = function(ui, model) draw(ui, model) end,
	update = function(ui, model) draw(ui, model) end,
	event = function(ui, ev)
		if ev.key == "approve" and ev.ev == "click" then
			ui.send("gate:g1", "resolve", "approve")
		end
	end,
}
```

Node 侧断言（`.layout.json` 路径示例）：
```js
import fs from 'node:fs';
const layout = JSON.parse(fs.readFileSync(`${outDir}/<scenario名>/<shot名>.layout.json`, 'utf8'));
const ok = layout.elements.some((e) =>
  e.path.includes('div.plugin-mount') &&
  e.path.includes('workstation-mission-root') &&
  e.path.includes('workstation-state-clicked') &&
  e.visible === true &&
  e.rect[2] > 0 && e.rect[3] > 0
);
if (!ok) throw new Error('Expected clicked class in plugin-mount layout tree');
```

**已实测的禁忌**：
- **不要**在 scenario 里写 `dump`：`dump` 是 `tern ctl` 控制端点命令，scenario 里会报 ``dump: a control command (ctl), not a scenario one`` 并退出 1。
- **不要**用 `plugins expect "某段文字"` 断言 `ui.luau` bundle 的文本：`plugins expect` 只等聚焦 pane 的 terminal `main` surface 文本/dock/native lens（`debugging.md`），对 UI bundle 文本会等满 20s 超时失败（实测 light/dark 各超时一次）。断言 UI bundle 用上面的 `click` + `shot` + `layout.json` 选择器路径法；断言状态变化优先让 host `model` 映射成**可区分的 class 或可见节点增删**（因为 `layout.json` 元素只有 `path`/`rect`/`visible`/样式字段，**没有 `text` 字段**）。
- 纯 Luau reducer/view-model 单测（如 `--unit tests/model_spec.luau`）：在临时测试宿主 `host.luau` 的 `init` 中同步 `require` 被测模块（host 测试 VM 用相对路径 `require`）执行断言，断言失败直接 `error("SPEC_FAIL: ...")` 抛 Lua runtime error——配合 §3.3 的 stderr 扫描稳定判非零，且完全不依赖 `palette` 或虚拟时钟。

---

## 4. iOS / Android 模拟器验证与 TCC 权限注意

### 4.1 TCC 权限归属（为什么独立 `workstationd` 与 Tern pane 行为不同）
- Tern 源码 `daemon/mod.rs` 注释明确说明：Tern 的 session daemon（`so.stencil.tern.daemon`）作为 **Tern.app** 运行，**pane 里启动的程序会继承 Tern 的隐私权限**（Local Network、Full Disk Access 等）。同时该注释警告：**pane 内程序不要使用 AppKit**（否则 Launch Services 会把它登记成 Tern，导致再打开 Tern 时激活了错误的进程而不是开窗）。
- 而我们的工作台核心 `workstationd` 是**独立进程**（未来作为 launchd 用户服务或普通后台 Node 进程运行），它在 `child_process.spawn` 或 launchd 非 GUI 会话下运行 `baguette` / `xcrun simctl` 时：
  - TCC“辅助功能（Accessibility）”与“屏幕录制（Screen Recording）”的授权责任进程可能指向**发起它的宿主二进制（如 `node` 或终端 App 或 Tern）**，不同父进程表现不同；
  - 所以 `M0-MOB-01` 被刻意排在 **M0 Wave 1（与 `M0-CON-01` 同波次、写驱动之前）** 提前验证后台 spawn 与 `--test-launchd` 模式下的权限和真实点击。
- `M0-MOB-01` 安全执行方式：
  - 离线默认 `verify`：`node scripts/spikes/probe-mobile-sim.mjs --self-test` 与 `--dry-run`（零模拟器副作用）。
  - 真实验证（`steps` 必做项，需 Mac 图形会话且用户知情）：`WORKSTATION_RUN_SIM_TESTS=1 node scripts/spikes/probe-mobile-sim.mjs --execute`。
  - 脚本内硬安全断言：先快照全部 UDID 集合 `U0` 及各 UDID 开关机状态 → `simctl create` 新设备（名称 `Workstation-Spike-<rand>`）→ 断言新 UDID ∉ `U0` → 所有 tap/describe/启动设置 App 只允许对该 `newUdid` → `finally` 仅对该 `newUdid` shutdown/delete → 结束后重新读取设备列表断言 `U0` 每个 UDID 都存在且开关机状态与测试前一致（不触碰用户正在 boot 的设备）。

### 4.2 `baguette` 使用纪律
- 已在本机核实的命令形式：`baguette list --json`、`baguette describe-ui --udid <UDID>`（M3 提到 `--short` 精简输出）、持久会话 `baguette input --udid <UDID>`（stdin 写 JSON 行、stdout 收 JSON 行响应，stderr 是日志——`M3-UID-02` 实现行分隔与超时回收）。
- 点击后**绝不只看 `ok: true`**：点击断言要带后续 UI 状态核对（如 `--then-describe-ui` 或紧接着 `describe-ui` 断言目标页面元素/导航栈变化），防止点了没反应却报通过。
- **`baguette heal` 禁忌**：`heal` 会重启模拟器的 SpringBoard 并**杀掉正在运行的 App**——业务驱动 `BaguetteDriver` 代码里永不自动调用 `heal`；只允许 infra 恢复器在明确判定全局输入面失效时执行，且只允许作用在 `ownedByWorkstation` 的设备池内。
- Android 侧同理：只用本工作台创建且登记的 `ws_` 前缀 AVD / `emulator-<port>` 实例（`adb -s <serial>` 精确指定 serial，绝不裸跑无 `-s` 的 `adb` 命令打到用户真机或默认设备！）。

---

## 5. `glab api` 精确参数与重试速查（`glab 1.136.0 --help` 原文核实）

以下规则**全部逐字来自本机 `glab 1.136.0` 的 `glab api --help`**（这版 glab 的行为与老教程差异很大，务必遵守）：

1. **默认 method 陷阱**：不传 `--method`（`-X`）时，**没有参数默认 `GET`，一旦加了 `--field`(`-F`) 或 `--raw-field`(`-f`) 或 `--form` 就默认变成 `POST`**（FLAGS 表对 `-F` 与 `--form` 也明确标了 `Using this flag changes the default HTTP method to POST`）！→ 所有调用**强制显式传 `--method GET|POST|PUT|PATCH|DELETE`**（包括上传 `--form` 也显式写 `--method POST`）。
2. **数组与嵌套参数规则（1.136 明确行为）**（实现统一用长参数名 `--raw-field`/`--field`/`--form`/`--input`/`--method`，避免单字母 `-f` 与 `-F` 肉眼混淆）：
   - `--raw-field`（短别名 `-f`，只加字符串参数）：
     - `--raw-field 'scopes=[api,read_api]'` 在请求体里发的是**字面字符串 `"[api,read_api]"`**（帮助原文：`Earlier versions converted that shape into an array on request bodies, which --raw-field never documented`——早期版本曾非文档化地转成数组，1.136 起明确发字面字符串）；
     - 字段名里的方括号只在 **GET/DELETE 或带 `--input` 的请求（字段转 URL query）** 时按 query 嵌套名 percent-encode 发送；**JSON body 里带方括号的字段名会直接报错**（glab 1.136 新增保护，防止 API 忽略字段导致“成功但没生效”）。
     - `--field`（短别名 `-F`）才做类型转换：`true/false/null/整数` 转对应 JSON 类型；以 `[` 或 `{` **紧接开头（不能有空格）** 的值按 JSON 数组/对象解析（如 `--field 'topics=["my-topic","GitLab"]'`）；以 `@` 开头则读文件内容（`@-` 读 stdin）。
     - **数组 query 参数两种写法**：`--raw-field 'ids[]=1' --raw-field 'ids[]=2'`（同名 `[]` 结尾重复发送）**或** `--field 'ids=[1,2]'`（帮助原文说明 `-F 'ids=[1,2]'` 也会 emit 为 `ids[]`）。**切勿同时混写两种形式**（`ids[]=1` 与 `ids=[2,3]` 混用会被 glab 直接拒绝并报歧义错误）！
     - `GET` 带 `--field` 时字段同样进 query string（帮助示例 `-X GET -F <key>=...`），所以 **`GlabRunner` 的 query 参数规范**：简单字符串/数字/boolean 用 `--raw-field`（保持字符串精确、不做隐式类型变化），确需 JSON 数组编码时用重复 `key[]` 的 `--raw-field` 形式（最可控，不经 `-F` 的 JSON 解析歧义）——**这就是 `M4-GLB-01` `interfaces` 里“`query` 只经 `--raw-field` 且数组编码为 `key[]` 重复字段”规则的依据**，完全自洽。
3. **JSON body 只用 `--input -`**：
   - JSON POST 标准形态：`glab api <endpoint> --method POST --input -`（把完整 JSON body `JSON.stringify` 后写入 stdin）。注意帮助原文——**`--input` 模式下若再传 `--field`（`--raw-field` 也属于 field 参数家族）会被当作 URL query 参数而非 body**！所以 JSON POST 请求**禁止混传任何 `--field`/`--raw-field` 参数**；固定 query（若接口确实要求 query 与 body 并存）要么显式追加到 endpoint 路径 query string 上（正确 `encodeURIComponent`）并确认 glab 行为（`M4-GLB-01` fake-glab 测试覆盖），要么放进 JSON body。
4. **文件上传只用 `--form`（multipart）**：
   - `glab api projects/<urlencoded>/uploads --method POST --form file=@/abs/path.png`；
   - 帮助原文硬性要求：**`Do not combine --form with --field, --raw-field, or --input.`** → 上传截图时把需要附带的表单字段也用 `--form key=value`（而非 `--raw-field`）或按 API 只用 `--form file=@...`；上传返回 JSON 取 `markdown`（或 `url`）字段拼进 MR 报告。
5. **分页**：`--paginate --output ndjson` 按页顺序拉取直到没有下一页，NDJSON 逐行一个对象（大分页结果流式逐行读入，限制最大总行数与总字节防内存爆掉；`--output json` 默认把整个数组一次性 pretty print 出来，大列表内存不友好）。
6. **重试与超时（帮助原文明确）**：**`glab api` 自身不重试失败请求**。HTTP 429 时 glab 报错信息里带从 `Retry-After` 或 `RateLimit-Reset` 响应头算出的等待秒数。
   - 因此 `GlabRunner` 必须自己包一层错误解析：429 时优先从 stderr/stdout 提取等待秒数（或原始 header），**只对幂等 GET** 带 jitter 退避最多重试 3 次；
   - **POST/PUT/PATCH/DELETE 遇超时或 5xx 绝不盲重发**（服务端可能已执行成功！）：抛 `UnknownMutationOutcomeError`（`domainCode: 'UNKNOWN_OUTCOME'`），由上层用“先 GET 查状态/按幂等 marker 查重”决定是否补偿（如 `M4-GLB-04` 建 MR 前先查 `state=opened&source_branch=...`，评论先查隐藏 marker 再决定 POST 还是 PUT）。
   - 固定 env：`GIT_TERMINAL_PROMPT=0`、`GLAB_CHECK_UPDATE=0`、`NO_COLOR=1`；**绝不设置 `GLAB_DEBUG_HTTP`**（会把 Authorization header 打进日志）；所有错误输出先过 `redactSecrets`。

---

## 6. 已知未实测项与对应验证任务索引（不当作已验证事实使用）

| 项目 | 当前状态 | 由哪个任务实测核验并记录结论 |
| --- | --- | --- |
| omp RPC 8 个真实帧形（ask dialog method/type、`settled` 时机、host tools/URI、rpc_chunk 边界） | 有文档/schema，但真实帧字段需线上录制核对 | `M0-OMP-01`（`--check-fixtures` 离线验格式；`WORKSTATION_RUN_LIVE_MODEL_TESTS=1` + `--max-cost` 硬上限录制） |
| ACP v1 各 harness（Claude Code/Codex 等）具体 capability 与 `_meta` 扩展差异 | 需实测录制 | `M1-ACP-01` |
| `baguette` 在非交互 `child_process` 与 launchd 下的 TCC 权限归属与点击成功率 | 待后台实测 | `M0-MOB-01` |
| 隔离 Tern daemon 无窗口时 `--keep-open` 是否足以阻止 idle 退出、无窗口 ACP 聊天 pane 回放细节 | 已核实 `--keep-open`/`idle=MS` 语法，行为待隔离实测 | `M2-TST-01` |
| `luau-lsp` 安装来源与 `analyze` CLI 精确 flag | 本机 PATH 未安装 | `M2-PLG-01` |
| Xcode 27.3 `xcresulttool` 导出附件/测试结果 JSON 的具体子命令参数（`get test-results` vs `export` 等随 Xcode 版本变化大） | 已确认 `xcresulttool` 路径存在；参数必须现场 `--help` 读取 | `M3-IOS-02`（先只读 `xcrun xcresulttool --help` 并把精简输出存 fixture） |
| `maestro test` 的设备指定与 JUnit/JSON 输出 flag | `maestro` 二进制存在，flag 未展开核对 | `M3-UID-04`（先只读 `maestro test --help`） |
| 跨机 TSP 在 `tern remote` 远程 pane 下的实际延迟与重连行为 | TSP 协议明确支持 daemon/ssh 带内传输 | M5 跨机验收手册（`docs/qa/m5-acceptance.md`） |
