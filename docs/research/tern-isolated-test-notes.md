# Tern 1.0.6 隔离无窗口测试台源码与实测核查笔记（M2-TST-01）

> 目标：在**不弹 GUI 窗口、不写用户默认配置目录、不影响用户运行中 Tern daemon** 的前提下，驱动真实 `tern daemon` + 真实 PTY 子进程完成集成测试。
> 核查对象：`/Users/tbd/Git/Other/tern`（只读，commit `d6485d8`，本机二进制 `/Applications/Tern.app/Contents/MacOS/tern` 报 `tern 1.0.6 (d6485d8)`）。

## 1. 关键源码核实结论（精确到文件与行号）

1. **配置目录与 Socket 环境变量**
   - `TERN_CONFIG_DIR`：`app/tern/src/settings.rs:55` `CONFIG_DIR_ENV = "TERN_CONFIG_DIR"`；`config_dir_in`（`settings.rs:2437`）优先取 `$TERN_CONFIG_DIR`，否则平台 `config_dir("Tern")`（macOS 为 `~/Library/Application Support/Tern`）。
   - `TERN_DAEMON_SOCKET`：`app/tern/src/daemon/mod.rs:817` `SOCKET_ENV = "TERN_DAEMON_SOCKET"`。
   - 脚本客户端 socket 解析顺序（`daemon/script.rs:89` `socket()`）：`$TERN_DAEMON_SOCKET` → `$TERN_PANE_SOCKET` → 默认 `socket_path()`。因此 harness **除强制注入前两个变量外，还必须清除 `TERN_PANE` / `TERN_PANE_SOCKET` / `TERN_WINDOW_KEY` / `TMUX` / `TMUX_PANE`**，防止脚本把自己误判成另一 socket 上的某个 pane。

2. **CLI 参数解析与 `--` 分隔符（`daemon/cli.rs`）**
   - `Args::parse`（`cli.rs:392`）按 `--` 切分：`--` 之后全部进入 `args.command`，之前非 `--` 开头进入 `words`，`--` 开头进 `flags`（`VALUED` 如 `--cwd`、`--until`、`--timeout`、`--filter` 消耗下一个参数，支持 `--flag=value`）。
   - `--json` 与 `--window` 是全局隐含允许 flag（`Args::allow`，`cli.rs:416` 明确豁免 `--json`、`--window`），可放在 `--` 之前的任意位置；**绝不能放在 `--` 之后**（会被当作子进程 argv 传给被测命令）。
   - `tern new session NAME LAUNCH`（`cli.rs:569`）：
     - 精确语法：`tern new session NAME [--cwd DIR] [--keep-open] [--end-on-success] [--json] -- COMMAND...`。
     - 实测 JSON 输出（`print_created`，`cli.rs:1927` → `Created`，`script.rs:267`）为 `{"session": 1, "tab": 2, "block": 3}`；**无 `--json` 时只打印 block 整数**，但本 harness 一律传 `--json` 并用 `JSON.parse` 读 `session/tab/block` 数值字段，**绝不解析人类可读表格列宽**（测试专门验证了表格文本会被拒绝而非猜测列位）。
   - `tern run BLOCK COMMAND...`（`cli.rs:607`）：**向目标 block 的 PTY 程序“敲入命令并回车”**，不是 exec argv；因此目标 block 必须跑着交互 shell（如 `/bin/sh`），不能对 `sleep`/`cat` block 调 `run`。`args.text(1)` 在 `words[1..]` 为空时回退 `args.command.join(" ")`（`cli.rs:520`），所以 harness 用 `['run', blockId, '--', ...argv]` 确保 `argv` 中的 `--flag` 不会被 Tern CLI 吞成自己的 flag，同时保留词边界（空格参数由 Tern 以空格连接后送入 shell，含空格参数调用方自行加引号）。
   - `tern send BLOCK text TEXT` / `tern send BLOCK keys COMBO...`（`cli.rs:932/940`）：
     - `text` 参数取 `args.text(2)`，harness 把整段文本作为**单个 argv 元素**放在 `'text'` 后传入，词内空格原样保留。
     - `keys` 组合语法由 `wire::parse_combo`（`daemon/wire/types.rs:898`）解析：`+` 连接修饰键（`ctrl`/`control`、`alt`/`option`、`shift`、`meta`/`cmd`），如 `'enter'`、`'ctrl+u'`、`'Ctrl+C'`；`send_keys` 会等 `input_fence` 后返回。
   - `tern capture BLOCK [--json] [--surfaces]`（`cli.rs:1068`）：`--json` 输出 `{"block": id, "text": "..."}`；`--surfaces` 额外包含 surface main 区域文本。harness 的 `captureSurfaces(blockId)` 返回解析后的 `.text` 字符串（另提供 `captureBlock` 返回完整对象）。
   - `tern wait BLOCK [--until exit|prompt|idle=MS] [--timeout SECONDS] [--json]`（`cli.rs:783`）：
     - 超时退出码固定为 **`124`**（`cli.rs` usage 明确 `124: out of time`），正常超时到达输出 `{"block": id, "status": ...}`（程序未退出而因 idle/prompt 满足时 `status` 为 `null`）。
     - harness `waitBlock` 把 `code === 124` 映射为 `{ timedOut: true, ok: false }` 返回而不抛裸异常。
   - `tern ls --json` 输出 `Tree`（`script.rs:472`）：`{ sessions: SessionView[], detached: Block[] }`，`SessionView`（`script.rs:456`）含 `id/name/shown/tabs/parked`，`TabView`（`script.rs:436`）含 `blocks: Block[]`，`Block.id` 为数值 pane/block id。
   - `tern inspect --json` 输出 `Inspection`（`script.rs:481`）：扁平含 `sessions/detached` + `panes` + `clients`（`ClientInfo.kind` 实测无窗口时为 `"cli"`）。

3. **无 GUI 窗口下的存活策略（`daemon/server.rs` 源码实证）**
   - `IDLE_EXIT = Duration::from_secs(10)`（`server.rs:191`），`FIRST_CLIENT = Duration::from_secs(60)`（`server.rs:196`）。
   - `idled_out`（`server.rs:1697`）精确条件：**所有已连接 client 都是 `ClientKind::Tray`（或无 client）且所有 pane 的程序均已退出（`p.exited.is_some() && !p.keep_open`）**，持续 10s 后 daemon 自行 `End::Idle` 退出。
   - 推论与对策（已在源码与实测双重确认）：
     - 只要 pane 里有正在运行的程序（如 `sleep 30`）就不会 idle 退出；程序退出且未 keep-open 或全部 pane 退出后，若无任何非 Tray client 常驻连接，10s 后 daemon 会 idle 退出。
     - 常驻租约方案：`startIsolatedTern` 默认额外 spawn 一个 **`tern events`** 子进程（`cli.rs:1171` 使用 `args.script()` → `ClientKind::Cli` 连接并 `while let Some(event) = feed.recv()` 长期持有连接）作为**显式存活租约**。它不属于 `Tray`，使 `clients.values().all(kind == Tray)` 恒为 `false`，即使所有 pane 程序退出 daemon 也不会 idle 退出。
     - 租约 `stdio` 设为 `'ignore'` 避免管道缓冲写满阻塞，`events` 无 `--filter` 默认 `Events::ALL`（合法）。

4. **为什么不用 `tern serve`（nonGoal）与 `daemon stop` 安全边界**
   - `tern serve` 会强制 `STENCIL_PROCS_SOURCE=synthetic`（非真实子进程），harness 在 `TernCliRunner.assertArgsAllowed` 中**显式拒绝 `serve`、`restart`**，并拒绝 `cli()` 里除 `daemon stop` 外的 `daemon` 子命令。
   - `tern daemon stop --socket <隔离socket>`：实测只停对应 socket 的 daemon；若 `cli()` 传入 `--socket` 指向其他路径立即抛 `TernIsolationError`（`SOCKET_OVERRIDE_FORBIDDEN`）。
   - 超时兜底清理只向**本 harness spawn 出的精确 `daemonPid` / `leasePid`** 发信号（先 `SIGTERM`，超时 `SIGKILL`），绝不用 `pkill`/`killall` 按名字杀进程，绝不碰其他 Tern 实例。

## 2. 实测验证记录（2026-12-29，本机 Tern 1.0.6）

1. **手动临时目录探针实测**：`mkdtemp /tmp/workstation-tern-probe-*`，注入 `TERN_CONFIG_DIR=<tmp>/config`、`TERN_DAEMON_SOCKET=<tmp>/daemon.sock` 启动 `tern daemon --socket ...`：
   - 无任何窗口打开，socket 与 lock 落在临时根目录，配置/状态写入临时目录。
   - `tern ls --json` → `{"sessions":[],"detached":[]}`；`new session probe --keep-open --json -- /bin/cat` → `{"session":1,"tab":2,"block":3}`；`send text` + `send keys enter` 后 `capture --json --surfaces` 返回 `{"block":3,"text":"hello-from-pty-test\nhello-from-pty-test\n"}`（证明真实 PTY 输入回显而非 synthetic）。
   - `inspect --json` `clients` 仅含 `kind: "cli"`，无窗口。
   - `tern daemon stop --socket <隔离socket>` 干净停止精确 daemon。
   - 前后对比 `~/Library/Application Support/Tern/settings.json` SHA-256（`62c71cb8…638`）**完全不变**；临时目录测试后已清理。

2. **测试分层与开关**：
   - 默认 `pnpm exec vitest run packages/testkit/test/tern-harness.test.ts`（不带 flag）只跑**离线 argv/env/安全拒绝/JSON 解析测试**，不 spawn 任何 Tern 进程，绝不碰用户 Tern；真实 daemon 测试以 `describe.runIf(process.env.WORKSTATION_TEST_ISOLATED_TERN === '1')` 跳过。
   - 显式开启离线隔离集成实测命令：
     ```bash
     WORKSTATION_TEST_ISOLATED_TERN=1 pnpm exec vitest run packages/testkit/test/tern-harness.test.ts
     ```
   - 测试结束断言：隔离 socket 与临时根目录已删除；`settings.json` 的 `sha256` / `mtimeMs` 与测试前快照完全一致（`assertDefaultTernUnchanged`）。

3. **本轮实现后实测（`WORKSTATION_TEST_ISOLATED_TERN=1 pnpm exec vitest run packages/testkit/test/tern-harness.test.ts`）**：
   - 结果：**7 passed / 7**（含 2 个真实隔离 daemon 集成用例，总耗时约 6.2s，无 GUI 窗口）。
   - 实测覆盖：`sleep 30` `--keep-open` 无窗口存活、`ls --json` 按 JSON `id` 定位 block、`sendText` + `sendKeys('enter')`、真实 `/bin/sh` PTY 子进程执行 `printf` 捕获唯一输出标记 `WORKSTATION_OUT_987654`、`run` 的 `['run', block, '--', ...argv]` 分隔符形式捕获 `WORKSTATION_RUN_555111`、`inspect --json` 确认 `clients` 无窗口角色、`events` 租约连接建立、`stop()` 后 socket 与 `rootDir` 均删除、`settings.json` sha256/mtime 前后不变。
   - 默认（未设 flag）运行结果：`5 passed | 2 skipped`（真实 daemon 用例按 flag 显式跳过）。
