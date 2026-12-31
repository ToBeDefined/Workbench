# omp 19.8.15 RPC 线级实测 Spike（M0-OMP-01）

- **任务**：`M0-OMP-01`（高风险 Spike，先于 `OmpRpcClient` / `OmpRpcDriver` 实现落地真实线级事实）。
- **被测二进制**：`<HOME>/Library/Application Support/Tern/omp/bin/omp`（symlink → `../versions/19.8.15`），`omp --version` = `omp/19.8.15`。
- **协议与 schema 双重核对**：除真实运行录制外，还逐字核对了二进制内嵌的 RPC wire schema 定义 `FFt`（`frameDefs`）与编码/解码实现 `RpcFrameEncoder`（`Urt`）/ `RpcFrameDecoder`（`H4`）/ `Btt`（backpressure writer）/ `RpcExtensionUIContext`。下文所有 JSON 示例均直接摘自本次实录的 fixture 或上述内嵌 schema，未做任何猜测。
- **主参考文档对应章节**：`docs/architecture/workstation-architecture.md` 中 omp RPC 适配章节（`AgentDriver` / `prompt_result` / `session_settled` / host tools / `workstation://` URI / `extension_ui_request` / `rpc_chunk`）。本文件 §11 给出与早期文档假设的差异对照表；按任务 `files` 白名单纪律不改动主架构文件，`M0-OMP-02/03` 实现一律以本文件和 fixture 为准。

## 1. 录制方法与成本核验

### 1.1 录制方式（`captureMethod: "local_mock_openai_server"`）

- 每个场景使用**独立新进程**：`mkdtemp` 临时根目录（`<TMP>`），内含独立 `HOME`（`<TMP>/home`）、独立 git 仓库 cwd（`<TMP>/repo`，`git init -b main` + 一次空配置隔离的初始 commit）、独立 `--session-dir`（`<TMP>/sessions`）、`--no-session`（不持久化会话到磁盘列表）。
- 在 `<TMP>/home/.omp/agent/models.yml` 写入本地 provider `demo`，`baseUrl: http://127.0.0.1:<随机端口>/v1`，`api: openai-completions`，`auth: none`，模型 `cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }`。模型输出通过本地 SSE `chat.completion.chunk` 脚本精确驱动**真实的 omp agent 循环、工具执行器、权限审批器、host tool/URI bridge、`rpc_chunk` 编码器**——唯一被脚本替代的只有远端 LLM 推理本身，omp 进程内部的协议、状态机、并发与工具代码 100% 是真实二进制代码路径。
- 子进程环境变量使用**白名单**（`PATH`、`HOME`、`TMPDIR`、`LANG`、`PI_CODING_AGENT_DIR`、`OMP_AGENT_DIR` 等），不透传任何宿主 `*_API_KEY` / `*_TOKEN` / `PI_*` 覆盖变量；同时设 `GIT_CONFIG_NOSYSTEM=1`、`GIT_CONFIG_GLOBAL=<TMP>/gitconfig` 隔离用户 git 配置。**全程未读取或写入用户真实 `~/.omp`、`~/.workstation` 或真实 session 列表**。
- 固定硬 flags：`--max-cost 0.5 --max-time 10m`（外加 `--no-title --no-skills --no-lsp --no-context-files --offline`，防止标题生成/技能发现干扰脚本回合）。
- **外部付费模型调用**：无（`externalPaidModelCalls: false`）。每个场景结束后调用 `get_session_stats` 记录真实统计，`data.cost` 实测均为数值 `0`，总成本 **$0.00 USD**。
- 关进程顺序：`stdin.end()` → 最多等 3s `'exit'` → 该子进程独立进程组 `SIGTERM`（`process.kill(-pgid, ...)`，子进程以 `detached: true` spawn）→ 再等 1.5s → 必要时 `SIGKILL`。脚本注册 `process.on('exit' | 'SIGINT' | 'SIGTERM')` 兜底，只对 `activePgids` 中本脚本自己创建的 pgid 发信号，绝不按进程名 `pkill`。所有临时目录在验证后删除。

### 1.2 预算与门禁保护

| 模式 | 行为 | 模型请求保护 |
| --- | --- | --- |
| 默认 / `--dry-run` | 仅打印 8 场景计划、硬 flags 与目录，退出码 0 | 不 spawn 任何子进程、不开 socket |
| `--check-fixtures`（默认 `verify`） | 离线校验 `meta.json` 与 8 个 `.jsonl`：存在性、逐行 JSON.parse、`seq` 连续、`dir` 合法、各场景关键帧与字段断言、`rpc_chunk` 严格状态机重组、脱敏（禁 `sk-…`/`glpat-…`/JWT、`/Users/`、真实 home） | 纯离线，不 spawn omp、不联网 |
| `--execute-local-mock` | 真实 omp + 127.0.0.1 mock OpenAI server 实录 8 场景，先写临时 staging 目录，**全量校验通过后才写入目标 fixtures 目录** | 只允许 `127.0.0.1` mock provider，成本 $0 |
| `--execute` | 真实模型补录模式 | **强制 `WORKSTATION_RUN_LIVE_MODEL_TESTS=1`**，并额外要求 `WORKSTATION_LIVE_MODEL_BASE_URL`、`WORKSTATION_LIVE_MODEL_ID`（可选 `WORKSTATION_LIVE_MODEL_API_KEY`），在 spawn 之前校验失败立即以退出码 2 拒绝。每子进程硬传 `--max-cost 0.5 --max-time 10m`，每场景后读取 `get_session_stats.data.cost` 累加，累计 > **$2** 立即停止后续场景 |
| `--self-test` | 离线单测：无 env `--execute` 非零拒绝、有 env 无 endpoint 也非零拒绝、`--dry-run` 成功、`rpc_chunk` 跳号/穿插帧抛错、脱敏拦截 | 纯离线 |

本次实测执行的是 `--execute-local-mock`，随后运行 `--check-fixtures` 与 `--self-test` 全部通过。

## 2. Fixture 格式与场景总览

目录：`packages/testkit/fixtures/omp-19.8.15/`。

- `meta.json`：`formatVersion: 1`、`ompVersion: "19.8.15"`（另存 `ompVersionRaw: "omp/19.8.15"`）、脱敏后的 `ompPath`（`<HOME>/...`）、`captureMethod`、`externalPaidModelCalls`、`totalCostUsd`、协议常量（`maxFrameBytes=1048576`、`maxReassembledFrameBytes=67108864`、`chunkBytes=262144`）、`scenarios[]`（每场景 `durationMs`、`exitCode`（全部 `0`，优雅关闭）、`chatRequestCount`、`costUsd`（全部 `0`）、`stats`（`get_session_stats` 的 `data`）、`stderrTail`）。
- 8 个 `.jsonl` 文件：每行一个记录 `{ "seq": <1起始连续整数>, "t": <相对子进程启动的毫秒数>, "dir": "in" | "out", "frame": <原始JSON帧> }`。
  - `dir: "in"`：**omp stdout → host** 的帧（回放给 `OmpRpcClient` 输入流的就是 `dir === 'in'` 的 `frame`）。
  - `dir: "out"`：**host → omp stdin** 的帧（host 发出的命令、`negotiate_protocol`、`host_tool_result`、`extension_ui_response` 等，含 host 自填的 `id`）。
  - 所有临时路径前缀替换为 `<TMP>`，真实用户目录替换为 `<HOME>`；已用脚本断言 0 处 `/Users/`、`sk-…`、`glpat-…` 残留。

| 场景文件 | 录制耗时 | 模型请求次数 | 记录条数（in 帧数） | 成本 | 关键验证结论 |
| --- | ---: | ---: | ---: | ---: | --- |
| `01-ready-handshake.jsonl` | 1069ms | 0 | 5（4） | $0 | `ready` 首发、`protocolVersion:1` 起步、`negotiate_protocol` v2 成功 |
| `02-prompt-settled.jsonl` | 1275ms | 1 | 21（19） | $0 | `response:prompt` 仅受理回执；`prompt_result` 与 `session_settled` 间隔实测 `0ms` |
| `03-background-wake.jsonl` | 4809ms | 3 | 48（46） | $0 | `sessionSettled=false` → 1440ms 后后台唤醒 `agent_start`（`role:"custom"` 通知）→ 1458ms 后 `session_settled` |
| `04-host-tools.jsonl` | 1496ms | 3 | 66（59） | $0 | `host_tool_update`/`result` 完成回合；`abort` 触发 `host_tool_cancel` 与 `prompt_result status:"aborted"` |
| `05-host-uri.jsonl` | 1304ms | 2 | 36（32） | $0 | scheme `workstation` 非保留可直接用；`host_uri_request` `operation:"read"` + `contentType:"text/markdown"` |
| `06-ask-dialog.jsonl` | 1848ms | 2 | 42（36） | $0 | 同文件含真实 `method:"ask"`（扩展 `ui.askDialog`）与真实 `method:"form"`（内置 `ask` 工具）两种完整闭环 |
| `07-approval-select.jsonl` | 1590ms | 4 | 66（61） | $0 | `approval:true` 的 `select`，`options:["Approve","Approve bash for this session","Deny"]`；Approve 执行成功，Deny 产生 `isError:true` 工具结果后模型继续 |
| `08-large-frame-chunk.jsonl` | 1519ms | 1 | 18（15） | $0 | 1 组 `count=5` 的 `rpc_chunk`（`byteLength=1060506`）紧接普通 `prompt_result`/`session_settled`，重组字节与 UTF-8 完全一致 |

## 3. 场景①：启动握手与协议 v1/v2 的本质区别

### 3.1 真实首帧 `ready`（stdout 第 1 行）

```json
{"type":"ready","protocolVersion":1,"supportedProtocolVersions":[1,2],"maxFrameBytes":1048576,"maxReassembledFrameBytes":67108864,"supportsBashExcludeFromContext":true}
```

- 常量精确值：`maxFrameBytes`（`eT`）= **1,048,576**（1 MiB）；`maxReassembledFrameBytes`（`Z_`）= **67,108,864**（64 MiB）；每块原始字节上限（`d`）= **262,144**（256 KiB）。
- 启动期还会紧接着推**无需回复**的帧：`extension_ui_request`（`method:"setWidget"`, `widgetKey:"autoresearch"`, 无 `widgetLines`）与 `available_commands_update`（含完整 slash 命令目录，约 20KB）。driver 的启动握手只等待 `type:"ready"` 与 `negotiate_protocol` 的 `response`，不要把夹在中间的这些帧当成命令响应。
- `ready.protocolVersion` 默认是 **1**；只有 host 发送 `{"type":"negotiate_protocol","id":"...","protocolVersion":2}` 且收到：

```json
{"id":"workstation_neg_1","type":"response","command":"negotiate_protocol","success":true,"data":{"protocolVersion":2}}
```

之后，omp 端 `RpcFrameEncoder` 才切到协议版本 2。**这是最关键的分水岭**：
- **v1（未协商成功前）**：`maxIntactFrameBytes = eT - 1`，序列化行超过 1 MiB 时**绝不发 `rpc_chunk`**，而是走字段截断阶梯 `E()`（`stringCap` 从 256 KiB 一路压到 64，字符串尾部加 `…[N chars elided for RPC frame]`），仍超限则发 `rpc_frame_error`（对 `response` 则改发 `success:false, error:"RPC response exceeded the transport limit"`）。也就是说在 v1 下大输出会**被静默截断内容**！
- **v2（协商成功后）**：行字节数（含换行符 `+1`）`> 1 MiB` 的非超限帧走 **`rpc_chunk` 分块**（详见 §9）。`maxIntactFrameBytes` 变为 **64 MiB**（这也是 `formDialog` HTML 大小的上限检查基准）。
- `OmpRpcDriver` 启动顺序必须是：等 `ready` → 立刻 `negotiate_protocol(2)` 并等 `success:true, data.protocolVersion===2` → **之后才发送任何其它配置命令或 prompt**。

### 3.2 支持的 CLI 启动参数核验（`omp --help` 实测）

- 存在且实测可用：`--mode rpc` / `--mode rpc-ui`、`--cwd=<value>`、`--config=<path>`（可重复，overlay YAML）、`--session-dir=<dir>`、`--session-id=<uuid>`（“Open the session with this ID (a lowercase UUID), or start one under it”）、`--resume=<id|path>` / `--session=<id|path>`（resume 用，不是 `--session-id`）、`--append-system-prompt=<text|file>`、`--max-cost=<usd>`、`--max-time=<dur>`（支持 `10m`）、`--approval-mode=<always-ask|always-ask-cached|write|yolo>`、`--auto-approve`、`--no-session`（临时不落盘会话文件；若 Workstation 需要崩溃后 `--resume` 原会话文件，**不要传 `--no-session`**，改用 `--session-dir <workstation管理目录> --session-id <uuid>`，这样恢复与隔离兼得！）。
- `--mode` 值域为 `text | json | rpc | acp | rpc-ui`。
- 成本熔断 flag `--max-cost` 触发时 `prompt_result` 为 `status:"error"`，`error.code === "cost_cap"`（schema `PromptError` 定义，仅 `cost_cap` 枚举）。

## 4. 命令信封、响应信封与 prompt 生命周期（场景②）

### 4.1 命令与响应关联

- host → omp 命令：`{"type":"<commandName>","id":"<host生成唯一id>", ...params}`。命令不套 JSON-RPC `method/params` 外壳（omp 私有 RPC 帧协议）。
- omp → host 命令响应固定为：
  `{ "id": "<与请求id相同>", "type": "response", "command": "<commandName>", "success": true|false, "data"?: any, "error"?: "<string>", "code"?: "<string>" }`。
  - `success:true` 且命令无返回值（如 `prompt` 的 `PromptAck`）时 **没有 `data` 字段**（`success()` helper 在 `i === undefined` 时不写 `data`）。
  - `negotiate_protocol` 的 `response` 设置协议版本是在 `output()` 里检测到 `n.command === "negotiate_protocol" && n.success` 后执行的。
  - `RpcInbound`（omp 端 `isRpcExtensionUIResponse` 等 inbound 识别器识别的非命令帧）包括：`extension_ui_response`、`host_tool_update`、`host_tool_result`、`host_uri_result`。这些帧**没有 `type:"response"`**，不要给它们期待 `response` 回包。

### 4.2 `prompt` 与 `steer` 参数

- `prompt` params（schema `NFt` 定义）：`{ message: "string", "images"?: ImageContent[], "streamingBehavior"?: "steer" | "followUp" }`。
  - **文本字段名是 `message` 字符串**，不是 `prompt` 或 content blocks 数组；图片走单独的 `images` 数组（元素 `{type:"image", data:<base64>, mimeType:"..."}`）。
  - `streamingBehavior` 枚举是 **`'steer' | 'followUp'`**（大小写敏感，不是 `follow_up`）。
- `steer`：`{ message: "string", "images"?: ... }`；`follow_up`：`{ message: "string", "images"?: ... }`（排队 follow-up）。
- `abort`：`{ type: "abort", id }`，无参数；其 `response` 在 run 完全 unwind 后才发出（场景④中 `response:abort` 排在 `agent_end` 之后、`prompt_result` 之前）。

### 4.3 普通 prompt 的完整真实帧序列（`02-prompt-settled.jsonl`）

实测 `t`（相对子进程启动 ms）与关键帧：

1. `t=1061ms` `out` `{"type":"prompt","id":"p_text_1","message":"Say hello to the host."}`
2. `t=1063ms` `in` `{"id":"p_text_1","type":"response","command":"prompt","success":true}` —— **仅是“已受理”回执**，此时模型还没回完！
3. `agent_start` → `turn_start` → `message_start`（`message.role:"user"`）→ `message_end`（`role:"user"`，`messageId:"msg-1"`）→ `message_start`（`role:"assistant"`）→ `message_update`×N → `message_end`（`role:"assistant"`，`stopReason:"stop"`，`content:[{type:"text",text:"..."}]`，含 `usage`、`duration`、`ttft`、`completedAt`）→ `turn_end`（`{message, toolResults:[]}`）→ `agent_end`（`{"isTerminal":true,"yielded":true,"messages":[...2条...]}`）
4. 穿插一帧 `extension_ui_request` `method:"setWidget"`（无需回复）
5. `t=1086ms` `in` `{"type":"prompt_result","id":"p_text_1","agentInvoked":true,"status":"completed","sessionSettled":true}`
6. `t=1086ms` `in` `{"type":"session_settled"}` —— 与 `prompt_result` 同一毫秒（实测 Δ=`0ms`，`prompt_result` 先，`session_settled` 紧接其后）。

### 4.4 `prompt_result` / `session_settled` / `agent_end` 三者的精确语义（极易踩坑）

- **`prompt_result` 不是 `type:"response"`**，它是独立的 notification 事件（`PromptResultEvent`）：
  - 字段：`type:"prompt_result"`, `id`（= prompt 请求的 `id`）, `agentInvoked`（boolean）, `status`（`'completed' | 'aborted' | 'error'`）, `sessionSettled`（boolean）, `error?`（`{message, provider?, model?, httpStatus?, retryable:boolean, code?:'cost_cap'}`）。
  - 每次被接受的 `prompt` / `abort_and_prompt` 对应**恰好一次** `prompt_result`（内部类 `RpcPromptResults` 通过 `setImmediate` 发出，跟踪的条目从 map 中 `delete`，不会重复发同一 `id` 的第二次 `prompt_result`）。
  - `status` 判定：看最后一条 assistant message 的 `stopReason`——`'aborted'` → `status:'aborted'`；`'error'` → `status:'error'`（带 `error` 详情）；其余 → `'completed'`。工具被用户拒绝（Deny）后模型仍正常回复文本，因此 `prompt_result.status` 仍是 **`'completed'`**（不是 `'error'`），只有工具结果 `isError:true`。
- **`session_settled`**：帧体**只有 `{type:"session_settled"}`，没有 `id`**（`SessionSettledEvent`）。文档定义：“The session went quiet: the last run yielded and no background work can wake it.” 它是**整个 session 级别**的静默信号，不属于某一个具体 prompt `id`。
- **`prompt_result.sessionSettled === true` 时不保证有 `session_settled` 帧**（场景⑥ Part A 实证）：
  - 扩展 slash command `/workstation-ask-probe` 在本地执行完，发出 `{"type":"prompt_result","id":"p_ask_ext","agentInvoked":false,"status":"completed","sessionSettled":true}`（seq 13，`t=1247ms`），**随后没有任何 `session_settled`**——因为 session 本来就处于 settled 状态，没有发生“从非 settled 到 settled”的跃迁！
  - 结论（给 `settle.ts` / `driver.ts` 硬约束）：
    1. **绝不能用 `agent_end` 当 prompt 完成**：`agent_end` 在一次 prompt 内可能出现多次（多 turn 工具循环、后台任务唤醒），且后台等待时 `agent_end` 是 `isTerminal:false, yielded:true, awaitingAsyncWork:true`。
    2. 对单次 `send` 的完成判定应满足：收到对应 `id` 的 `prompt_result` 且 `status` 记录终态，且（`prompt_result.sessionSettled === true` **或** 收到了其后的 `session_settled`）。收到 `session_settled` 时还需注意它可能属于 session 中**多个并发/排队 prompt** 的共同静默（恢复核对可用 `get_state` 的 `isSettled` 复核，`get_state.data.isSettled` 与 `session_settled` 使用同一谓词）。
    3. `message_update` 帧的 `message` 字段是**累积快照**（含完整 `partial` assistant message，`assistantMessageEvent.partial` 也是累积消息），且 `Btt.writeDelta` 在管道反压（`stdout.write()` 返回 false 或队列积压）时会**合并连续同 `contentIndex` 的 delta 字符串**——所以 `message_update` 的数量**不固定**（本次 1 次回复只有 3 条 `message_update`），UI/事件映射绝不可按 delta 条数做假设，应以 `message_end` 为完整消息权威；`agent_end.messages` 在超大帧时会被裁掉已发过的前缀（带 `messageCount` 原长度），同样不能当全量 transcript。

## 5. 场景③：后台任务 `sessionSettled=false` 与唤醒时序

### 5.1 触发条件（bash 自动转后台的真实机制）

- omp 的 `bash` 工具参数 schema：`{command: string (required), timeout?: number (秒, 1-3600), pty?: boolean, notify?: string, name?: string (1-48 字符长驻服务名), ready?: object}`，**没有 `yield` / `run_in_background` 参数**。
- 自动转后台窗口（`resolveAutoBackgroundWaitMs`）：传了 `timeout`（秒）时窗口为 `max(0, min(60000, timeout*1000 - 1000))` 毫秒；未传 `timeout` 时默认 `60000ms`（60s）。窗口耗尽而命令未结束时，bash 工具提前返回“已后台化”的工具结果，原 shell 命令继续跑并成为 AsyncJobManager 中的受管 job。
- 只用 shell 符号 `&`（如 `sleep 3 && echo x > bg.txt &`）在 `--mode rpc`（`backgroundLifecycle: 'externalHost'`）下**不会**保持 session unsettled：实测命令转入 `proc://` 后模型立刻收尾，`prompt_result` 在 `+60ms` 就以 `sessionSettled:true` 完成并发出 `session_settled`，**不会产生后续唤醒**。因此测后台唤醒必须用 **bash 自动转后台（`timeout` 窗口）**。

### 5.2 实测时间线（`03-background-wake.jsonl`，模型调 `bash {command:"sleep 2.4 && echo bgdone", timeout:3}`）

| `seq` | 相对 `t` | 事件 | 关键内容 |
| ---: | ---: | --- | --- |
| 7 | ~1080ms | `response` `command:"prompt"` | 受理回执 |
| 8 | 1081ms | `agent_start` | 第一轮 run 开始 |
| 19 | 3095ms | `tool_execution_end` | 前台窗口 ~2.0s 耗尽（`timeout:3` → 2000ms 窗口），bash 自动后台化。返回文本：`"[backgrounded as sleep-1, deadline 3s total; result arrives as follow-up; never poll]"`，`details.async: {state:"running", jobId:"sleep-1", type:"bash"}` |
| 30 | 3126ms | `agent_end` | `isTerminal:false, yielded:true, awaitingAsyncWork:true` |
| 32 | **3126ms** | **`prompt_result`** | `{type:"prompt_result", id:"p_bg_1", agentInvoked:true, status:"completed", sessionSettled:false}` |
| 36 | **4566ms** | `agent_start` | **后台完成唤醒**（比 `prompt_result(sessionSettled=false)` 晚 **1440ms**）。注：job 在 ~2.4s 完成，omp 的异步结果投递/静默检测窗口使其在 ~3.5s 相对偏移投递 |
| 39 | 4571ms | `message_end` | **`message.role === "custom"`**（不是 `"user"`！也不是 `"tool"`！），`content` 是字符串或文本块含：`<system-notice>\nBackground job sleep-1 (sleep 2.4 && echo bgdone) has completed.\nResume your work using the result below.\nbgdone\n\n\n[took 2.47s]\n</system-notice>` |
| 40+ | ~4571-4584ms | `turn_start` / `message_start` / `message_update` / `message_end`（assistant）/ `turn_end` | 模型收到后台结果的第二轮 turn（本例 mock 回复 `Background completion received with bgdone.`） |
| 46 | 4584ms | `agent_end` | `isTerminal:true, yielded:true` |
| 48 | **4584ms** | **`session_settled`** | 真正 session 静默。距 `prompt_result(sessionSettled=false)` **1458ms**，期间无任何第二次 `prompt_result` |

**对 `settle.ts` 的直接结论**：
- `prompt_result(sessionSettled=false)` 后必须继续保持 run/session 活跃状态（logical streaming / awaiting async work），持续发出后续 `agent_start`/`turn_*`/`message_*`/`subagent_*` 事件，**直到收到 `session_settled`**（或 `get_state` 复核 `isSettled === true` 且无 `hasPendingAsyncWork`）才向上层报 `logical_idle`。
- 唤醒消息以 `message_end` 中 `message.role === 'custom'` 的形式出现（`<system-notice>`），事件映射需为 `role:'custom'` 提供不崩溃的归一化分支（归类为系统/后台投递通知，不要强转 user prompt）。

## 6. 场景④：Host Tools（`set_host_tools` / `host_tool_call` / `update` / `result` / `cancel`）

### 6.1 注册与工具可见性

- 发送：`{"type":"set_host_tools","id":"sht_1","tools":[HostToolDefinition]}`。
- `HostToolDefinition` 精确字段：`{name: string, label?: string, description: string, parameters: <JSON Schema object>, hidden?: boolean, loadMode?: "essential"|"discoverable", readsSkillUris?: boolean}`。
  - 参数 schema 字段名是 **`parameters`**（不是 `inputSchema`）。
  - **`loadMode` 强烈建议显式传 `"essential"`**：默认 `loadMode` 若非 essential 会走 omp 的 discoverable 挂载机制（`dM()` → 挂载到工具命令桥而非顶层工具列表）；本次录制显式 `loadMode:"essential"` 后，`host_probe_echo` 立即出现在发给 LLM 的 `tools` 数组中（`toolsCount` 从 11 变为 12），模型可直接以顶层 tool name 调用。
- 响应：`{"id":"sht_1","type":"response","command":"set_host_tools","success":true,"data":{"toolNames":["host_probe_echo"]}}`。注意 `set_host_tools` 是**整体替换**语义（“Replace the host-owned tools the server may call back into”），每次配置变更要传完整列表；传 `[]` 即清空 host tools。

### 6.2 调用与流式回包（真实帧原文）

```json
{"type":"host_tool_call","id":"16066121434a49b1","toolCallId":"call_mock_5_0","toolName":"host_probe_echo","arguments":{"text":"ping-123"}}
```

- `id` 是 **omp 内部 bridge 调用 id**（16 位 hex 风格字符串），`toolCallId` 才是**模型 toolCall id**（`"call_mock_5_0"`）。**两个 id 不同**！
- **到达顺序实测：`host_tool_call`（seq 19）先于 `tool_execution_start`（seq 20）**——omp 在调用 host bridge 回调后才进入 `tool_execution_start` 包装器。因此 driver 在收到 `host_tool_call` 时**不能依赖已收到 `tool_execution_start`** 来定位 tool 执行上下文；必须按 `host_tool_call.id` 建 pending map，并用 `toolCallId` 与随后到达的 `tool_execution_start/end` 做事件关联。
- Host 流式进度回包（host → omp）：
  `{"type":"host_tool_update","id":"<host_tool_call.id>","partialResult":{"content":[{"type":"text","text":"partial: processing ping-123"}]}}`
  → omp 随即发出 `tool_execution_update`（`toolCallId` 对应，`partialResult` 字段）。
- Host 完成回包（host → omp）：
  `{"type":"host_tool_result","id":"<host_tool_call.id>","result":{"content":[{"type":"text","text":"pong:ping-123"}],"details":{"echoedBy":"workstation-spike"}}}`
  - 顶层可选 `isError?: boolean`（同时 `result` 内层 schema `HostToolResultPayload` 也有 `isError?` / `details?` / `useless?` / `noop?` / `providerMetadata?`——按外层 `host_tool_result.isError` 和 `result.content` 传最稳妥）。
  - `result.content` 元素类型 `UserContent[]`（`TextContent {type:"text",text}` | `ImageContent` | `AudioContent`）。
  - omp 收到后发出的 `tool_execution_end` 实测为：
    `{"type":"tool_execution_end","toolCallId":"call_mock_5_0","toolName":"host_probe_echo","result":{"content":[{"type":"text","text":"pong:ping-123"}],"details":{"echoedBy":"workstation-spike"}},"isError":false}`，随后进入下一个模型 turn（`message_end` toolResult → `turn_end` → `turn_start` → 下一次 LLM 请求）。
  - **回包的 `id` 必须填 `host_tool_call.id`（bridge id），不是 `toolCallId`**！host tool 失败时 host 侧桥抛错要转成 `host_tool_result`（`isError:true` 且 `result.content` 带错误文本），不要让异常把连接打死。

### 6.3 取消（`abort` → `host_tool_cancel`）

场景④第二段（prompt `p_ht_2` 触发第二次 `host_tool_call` 后 host 不回复，直接发 `{"type":"abort","id":"abort_ht_1"}`）实测：

```json
{"type":"host_tool_cancel","id":"160661217f0a49b4","targetId":"1606612179ca49b3"}
```

- `targetId` 指向**被撤销的 `host_tool_call.id`**（`"1606612179ca49b3"`），而 `host_tool_cancel.id` 是这条取消通知自己的新 id（不是结果回包要用的 id）。
- 紧接着 omp **自己合成**了该工具的错误结束，host 不需要再补发结果也不会卡住：
  - `tool_execution_end`：`isError:true`，`result.content[0].text = "Host tool \"host_probe_echo\" was aborted"`；
  - assistant 消息 `stopReason:"aborted"` → `turn_end` → `agent_end` → `response`（`command:"abort"`, `id:"abort_ht_1"`, `success:true`）→ **`prompt_result` `{id:"p_ht_2", agentInvoked:true, status:"aborted", sessionSettled:true}`** → `session_settled`（`t` 从 `host_tool_call` 1301ms 到 `session_settled` 约 1325ms，仅 ~24ms 完成取消闭环）。
- Host URI 同样有对称取消帧 `HostUriCancelRequest`：`{"type":"host_uri_cancel","id":"<newId>","targetId":"<host_uri_request.id>"}`。
- driver 收到 `host_tool_cancel` / `host_uri_cancel` 时的行为：立即通过 `targetId` 找到本地 `bridge` 调用并触发其 `AbortSignal` / 调用 `HostToolBridge.cancel?.(targetId)`、清理本地 pending 表项；omp 已自行结束工具调用，无需阻塞等待本地工作线程退出后才处理后续帧。

## 7. 场景⑤：Host URI（`set_host_uri_schemes` 与 `workstation://`）

- `workstation` scheme **不是保留名**：注册 `{"scheme":"workstation","description":"Workstation host context scheme","writable":false,"immutable":true}` 成功返回：
  `{"id":"suri_1","type":"response","command":"set_host_uri_schemes","success":true,"data":{"schemes":["wb"]}}`。
  保留名（如内置 `skill`、`local`、`proc` 等 omp 内建 scheme）才会报 `Host URI scheme is reserved by OMP`。
- `HostUriSchemeDefinition` 字段：`{scheme: string, description?: string, writable?: boolean, immutable?: boolean}`。同样 `set_host_uri_schemes` 是整体替换语义。
- `read` 工具参数 schema（`get_state` 的 `dumpTools` 实测）：
  `{"type":"object","properties":{"path":{"type":"string","description":"Local path, internal URI, or URL; selectors inline."}},"required":["path"],"additionalProperties":false}`。
  **参数名是 `path`**，行范围选择器内联在 `path` 字符串里（如 `path: "file.ts:50-80"` / `:raw`），没有独立 `offset`/`limit` 参数。
- 模型调用 `read` `{path:"workstation://probe/doc"}` 时帧序列（`05-host-uri.jsonl`）：
  1. `tool_execution_start`（seq 19，`toolCallId:"call_mock_8_0"`, `toolName:"read"`, `args:{path:"workstation://probe/doc"}`）
  2. **`host_uri_request`**（seq 20，紧随 `tool_execution_start`）：
     `{"type":"host_uri_request","id":"16066122d2c94434","operation":"read","url":"workstation://probe/doc"}`
     - 注意：**`host_uri_request` 没有 `toolCallId` 字段**！只有 bridge 级 `id`，host 侧只能按 `id` 关联（不像 `host_tool_call` 同时有 `id` 和 `toolCallId`）。
     - `operation` 枚举 `'read' | 'write'`；`operation === 'write'` 时携带 `content: string` 字段（host 可据此把 `write` 工具写到 `workstation://...` 也路由给 `readUri`/bridge 写接口或拒绝，注意当前 `HostToolBridge` 接口定义只有 `readUri(url, ctx)`——只读 scheme 配 `writable:false` 时模型对 `workstation://` 调写工具应由 host 回 `isError:true` 错误结果兜底）。
  3. Host 回复（host → omp）：
     `{"type":"host_uri_result","id":"16066122d2c94434","content":"# WS Probe Doc\nContext supplied by workstation host URI bridge.","contentType":"text/markdown"}`
     - `HostUriResult` 完整字段：`type:'host_uri_result'`、`id`（= `host_uri_request.id`）、`content?`（成功 read 必填）、`contentType?`（**枚举仅限 `'text/markdown' | 'application/json' | 'text/plain'` 三个值**——不要传 `'text/html'`、`'text/plain; charset=utf-8'` 或其它 MIME，会被 omp arktype schema 拒绝！）、`notes?: string[]`、`immutable?: boolean`、`isError?: boolean`、`error?: string`（失败时 `{type:'host_uri_result', id, isError:true, error:'...'}`，`content` 可省略）。
  4. omp 发出 `tool_execution_end`：`isError:false`，`result.content[0].text` 即返回的 markdown 正文，`result.details` 含 `{contentType:"text/markdown", totalLines:2, ...}`（omp read 工具把 host 文本当作资源内容包装了一层 details），随后进入下一模型 turn 直至 `prompt_result(sessionSettled:true)` + `session_settled`。

## 8. 场景⑥：Ask / `set_ask_dialog` / `form` / 审批 / `extension_ui_request` 全景（本 Spike 最重要纠偏）

### 8.1 `set_ask_dialog` 与内置 `ask` 工具的真实关系（与初始直觉不符，务必注意）

二进制内嵌源码与真实运行双重证实：

1. **`set_ask_dialog {enabled:true}` 只开启扩展 API `ui.askDialog`（对应 `method:"ask"`）**：
   - `RpcExtensionUIContext` 的 getter `get askDialog()` 里写死了 `if (!this.askDialogEnabled) return;`——未开启时扩展调用 `ui.askDialog` 拿不到函数（fallback 到 `formDialog`）。
   - 它的 schema 注释原文：`'ask'`: “Every question of one extension `ui.askDialog` call; sent only after `set_ask_dialog` enables it.”
   - 命令响应：`{"id":"sad_1","type":"response","command":"set_ask_dialog","success":true,"data":{"enabled":true}}`。
2. **内置 `ask` 工具（模型可调用的 `name:"ask"`）走的是 `formDialog`（`method:"form"`，携带 HTML `<form>`），不需要 `set_ask_dialog`**：
   - 内嵌 schema 对 `'form'` 的说明原文：“The HTML `<form>` of one `ui.formDialog` call (the `ask` tool or an extension); no opt-in is required.”
   - 内置 `ask` 工具参数 schema 为 `{ html: string }`（`lenientArgValidation = true`：若传 `{questions:[...]}`，内部 `Doe()`/`fe()` 会自动转成 `<form><fieldset><legend>问题</legend><label><input type="radio" name="q1" value="A"> ...</label></fieldset></form>` 字符串）。
3. **内置 `ask` 工具在默认 `--mode rpc` 下根本不存在**：
   - `--mode rpc` 在启动建 session 时设 `hasUI: false`（`hasUI: p || s === "rpc-ui"`，`p` 是交互式 TUI），`AskTool.createIf` 要求 `(canPromptUser ?? hasUI) || advertiseHeadlessAsk`，三者皆假 → `ask` 工具不创建！
   - 实测 `--mode rpc --tools read,bash,edit,write,glob,grep,ask` **直接启动失败退出**，stderr 输出：`Error: Built-in tool unavailable in this session: ask.`（stdout 连 `ready` 都不发）——`OmpRpcClient` 的启动错误诊断必须把 stderr tail 抛给上层（`ModelRestore`/launch 错误），不能傻等 `ready` 超时。
   - 要让模型能直接调内置 `ask` 工具，必须 **`--mode rpc-ui`**（`hasUI:true`；且 `runRpcMode` 仍通过 `setToolUIContext(oe, true)` 把 session 的 tool UI context 设为 `RpcExtensionUIContext`，因此依然发 `extension_ui_request` 到 stdout，**不会弹 TUI**）并且 **`ask` 的 `loadMode` 是 `'discoverable'`**，默认不在顶层激活工具列表里（`get_state.dumpTools` 默认只有 `read,bash,edit,eval,glob,grep,task,wait,todo,web_search,write` 等），需 `--tools` 显式列入或经工具发现机制挂载。
   - **架构建议（给 `M0-OMP-03` 与 `AgentDriver`）**：Workstation 主力 `OmpRpcDriver` 按卡片要求**不传 `--tools`、保持 `--mode rpc`**。因此：
     - 模型向用户提问的 Workstation 原生路径**优先用 host tool**（通过 `set_host_tools` 注册 Workstation 自有 `ask_user`/交互工具，回调 `HostToolBridge.call` → 上层 `gate.resolve` / UI gate，零依赖 `ask` 内建工具是否存在）；
     - 同时 `driver` **必须通用处理** `extension_ui_request` 的 `method:'ask'`（扩展触发）、`method:'form'`（若有任何来源触发 form）和 `method:'select'`（审批/选择），按 `id` 回对应 envelope，未知需回包的方法回 `cancelled:true` 防挂死。这样无论 Workstation 是否启用 `rpc-ui` 或扩展，都不会卡死。

### 8.2 `method:"ask"` 真实帧与回复（场景⑥ Part A 实录，扩展 `ui.askDialog`）

omp → host：

```json
{"type":"extension_ui_request","id":"16066124368eb75f","method":"ask","questions":[{"id":"q1","question":"Pick flavor?","header":"Flavor","options":[{"label":"Vanilla","description":"plain"},{"label":"Chocolate"}],"multi":false}],"timeout":30000}
```

- `questions[]` 元素 `AskQuestion`：`{id: string, question: string, header?: string, options: [{label: string, description?: string, preview?: string}], multi: boolean (默认false), recommended?: number}`。
- host → omp 回复（`AnswersUiResponse`）：

```json
{"type":"extension_ui_response","id":"16066124368eb75f","answers":[{"id":"q1","selectedOptions":["Chocolate"]}]}
```

  - 严格校验（内嵌 `At`/`parseAskDialogResponse`）：
    - `answers` 必须是数组且 **长度严格等于 `questions.length`**，按问题顺序一一对应，`answers[i].id` 必须等于 `questions[i].id`；
    - `selectedOptions` 必须是字符串数组（**即使 `multi:false` 也是数组**），每个元素必须是该问题 `options` 中某个选项的**精确 `label`**（不是 index、不是 description）；
    - `customInput?: string` 可选自由文本补充。
  - 扩展侧拿到的解析结果是 `{kind:"submit", results:[{id, question, options:[...labels], multi, selectedOptions:[...], ...}]}`（若 dialog 超时 `timedOut` 则走推荐/默认选项结果）。本次扩展收到结果后发了 `notify` 帧（内容含 `askDialog result: {"kind":"submit","results":[...,"selectedOptions":["Chocolate"]}]}`），证明回包被精确消费。
- **回复超时与信封顺序**：`set_ask_dialog` 开启后 `method:"ask"` 请求的 `timeout` 字段是**毫秒**（原样回显扩展传入的 `timeout:30000`）；omp 内部计时器超时会向 host 发 `method:"cancel"`（`targetId` = 原请求 `id`）并按默认答案 resolve，同时清理 `pendingRequests`。
- **注意 `prompt` 的 `response` 与 slash command 内 UI 帧的相对顺序**：本次 `p_ask_ext`（`message:"/workstation-ask-probe"`）先收到了 `extension_ui_request` `method:"ask"`（seq 9，`t=1221ms`），**随后**才收到 `response:prompt`（seq 10，`t=1221ms`）——说明 omp 在 prompt 准入/分发 slash command 的过程中就可能先产生事件帧再 flush `prompt` 的 `response`！**driver 的 `client.request` 绝不能假设“先发出去的命令一定先收到它的 response，期间只会收到旧响应”，命令 `response` 匹配必须完全按 `id` 解耦（`client.ts` 的 pending map 用 `id` 索引，stdout 循环按 `type==='response'` + `id` 查表 resolve，其余帧一律走事件分发器，不能按到达顺序 FIFO 队列阻塞等待）**。

### 8.3 `method:"form"` 真实帧与回复（场景⑥ Part B 实录，内置 `ask` 工具在 `rpc-ui`）

omp → host：

```json
{"type":"extension_ui_request","id":"160661249c8eb762","method":"form","html":"<form><fieldset><legend>Pick one from built-in ask?</legend><label><input type=\"radio\" name=\"q1\" value=\"A\"> A — first option</label><label><input type=\"radio\" name=\"q1\" value=\"B\"> B — second option</label></fieldset></form>"}
```

- `FormUiRequest` 字段：`{type:"extension_ui_request", id, method:"form", html: string, timeout?: number}`。没有结构化的 `questions` 字段，结构化信息要**从 HTML `<form>` 的控件解析**（input `name`/`value`/`type`（`radio`/`checkbox`/text/`number`/`range`）、`select`、`textarea`、`fieldset/legend`、以及 omp 扩展属性如 `<booldeck>` 卡片——内嵌 `ek(l)` 解析器负责把 `html` 解析成 `{fields, hidden, cards}` 并严格校验 `data` 字段名集合与取值合法性）。
- host → omp 回复（`DataUiResponse`）：

```json
{"type":"extension_ui_response","id":"160661249c8eb762","data":{"q1":"A"}}
```

  - `Ft`/`V`/`ze` 校验规则：`data` 必须是对象；出现的每个 key 必须是表单中已知控件的 `name`（未知 key 会抛 `Form dialog data carries unexpected...` 错误导致 promise reject！所以 host **只提交表单里存在的字段 name，不要自创 key**）；
  - choice（`radio`/`select` 单选）：值为单个字符串且必须等于某个 `<input value="...">` 的 **`value` 属性原文**（注意：不是 label 显示文本！本例恰好 `label` 文本以 `A — ...` 开头而 `value` 是 `"A"`）；`checkbox` 或多选：`value` 字符串数组；`other` 自由文本输入框按 `other` 分支处理；text 控件传字符串（`number`/`range` 可传 string 或有限 number）。
  - 本次提交 `data:{q1:"A"}` 后 omp 发出 `tool_execution_start`（注意这里 `tool_execution_start` 在 form 关闭之后才到）→ `tool_execution_end` → 下一模型 turn → `prompt_result(status:"completed", sessionSettled:true)` + `session_settled`。

### 8.4 审批 `extension_ui_request`（场景⑦ `--config` overlay `tools.approvalMode: always-ask` 实录）

使用 `--config <overlayPath>`（内容 `tools:\n  approvalMode: always-ask\n`）实测与 `--approval-mode always-ask` 效果一致：

omp → host（bash 审批原文，seq 18）：

```json
{"type":"extension_ui_request","id":"160661260c83d394","method":"select","title":"Allow tool: bash\nCommand: echo hello-approval","options":["Approve","Approve bash for this session","Deny"],"approval":true,"toolCallId":"call_mock_12_0"}
```

- `SelectUiRequest` 完整字段：`{type, id, method:"select", title, options: string[], optionDetails?: {description?: string}[], initialIndex?, selectionMarker?, checkedIndices?, markableCount?, approval?: boolean, toolCallId?, parentToolCallId?, planFilePath?, timeout?}`。
  - 注意：`options` 是 **字符串数组**（不是对象数组），`optionDetails`（可选）才是按下标对齐的描述信息。
  - 审批特征是 `approval === true`（内嵌 `SelectUiRequest` 文档：“The select asks for a permission (such as a tool approval), not an answer. Omitted otherwise.”），并带 `toolCallId`（可关联到当前 `tool_execution_start` 的 `toolCallId`）与可选 `parentToolCallId`（若工具是从 `bash`/`eval` 命令桥里派发的，指向外层调用）。
  - **到达顺序**：`tool_execution_start` 先发出 → 审批 `extension_ui_request` 后发出（seq 17 `tool_execution_start` → seq 18 `select`）。`title` 对 bash 是 `"Allow tool: bash\nCommand: <cmd>"`（`R.title`），内嵌权限缓存键 `policyKey` 可能让已缓存 `"Approve ... for this session"` 的后续同类命令不再弹审批。
- host → omp 回复（`ValueUiResponse`）：

```json
{"type":"extension_ui_response","id":"160661260c83d394","value":"Approve"}
```

  - **`value` 必须等于 `options` 数组中某个字符串元素的原文**（`Ce`/`parseValueDialogResponse` 直接返回 `e.value`，内层调用再映射到 `optionId`：`"Approve"` → allow_once，`"Approve bash for this session"` → allow_always（写入内存缓存表），`"Deny"` → reject_once）。
  - 实测 `"Approve"` 后：bash 真实执行 `echo hello-approval`，`tool_execution_end` `isError:false`、`result.content[0].text === "hello-approval\n"`，随后模型收尾 `prompt_result(status:"completed", sessionSettled:true)` + `session_settled`。
  - 实测回 `"Deny"` 后：`tool_execution_end` `isError:true`、`result.content[0].text === "Tool call denied by user: bash"`，omp **不会终止整个 run**，而是把拒绝作为 tool result 交回模型，模型回复 `"Understood, the command was denied."` 后正常 `prompt_result(status:"completed", sessionSettled:true)` + `session_settled`。
- 与 Workstation `PolicyEngine` 的协同建议（供 `M0-OMP-03` / `policy-hook-server` 参考）：
  - 若 overlay 保持 `approvalMode: 'yolo'` 而只靠 Workstation PolicyEngine 在 host tool 层拦截，内建 `bash`/`edit` 不会弹 select；若要统一用 omp 的权限确认通道把内建工具也收口到 Workstation `PolicyEngine`/`gate`，可设 `tools.approvalMode: 'always-ask'`，由 driver 把 `approval:true` 的 `select` 转成 canonical 权限请求交给 Workstation `PolicyEngine`（低风险直接回 `value:"Approve"` 或按用户 gate 决定回 `"Approve"` / `"Deny"`），避免双重人审弹窗。若直接把 `approvalMode` 设成非 `always-ask` 又没人回 select，工具会一直挂起到 `abort`。

### 8.5 其它 `extension_ui_request` method 的回复契约与“哪些必须回包”（防内存/协程泄漏的关键）

内嵌 `RpcExtensionUIContext` 与 `pendingRequests` map（`Y()` / `Ot()` / `Mt()` / `Dt()`）源码逐一核实：

| `method` | 请求关键字段 | host 回复 `type:"extension_ui_response"` 载荷 | 是否必须回复 |
| --- | --- | --- | --- |
| `select` | `title`, `options:string[]`, `approval?`, `toolCallId?` | `{value: "<options中的原文>"}` | **必须**（等待 promise） |
| `confirm` | `title`, `message` | `{confirmed: true\|false}`（布尔字段，不是 `value`！） | **必须** |
| `input` | `title`, `placeholder?`, `secret?` | `{value: "<string>"}` | **必须** |
| `editor` | `title`, `prefill?` | `{value: "<string>"}` | **必须** |
| `ask` | `questions: AskQuestion[]`（需 `set_ask_dialog`） | `{answers: [{id, selectedOptions: string[], customInput?}]}` | **必须** |
| `form` | `html: string` | `{data: { <控件name>: 值 }}` | **必须** |
| `cancel` | `targetId: string`（被关闭的原请求 id） | **不要回复！** | **单向通知**（omp 已 `cleanup()` 删掉 `pendingRequests` 项；driver 应立即撤销本地 pending UI 请求并标记已取消，丢弃迟到回复） |
| `notify` | `message`, `notifyType?`（`'info'\|'warning'\|'error'`） | **不要回复**（直接 `output` 发出，未写入 `pendingRequests`） | 单向通知（driver 可作 notice/log 事件上报） |
| `setStatus` | `statusKey`, `statusText?` | **不要回复** | 单向通知 |
| `setWidget` | `widgetKey`, `widgetLines?`, `widgetPlacement?` | **不要回复**（启动时就会发 `autoresearch` widget） | 单向通知 |
| `setTitle` | `title` | **不要回复** | 单向通知 |
| `set_editor_text` | `text` | **不要回复** | 单向通知 |
| `open_url` | `url`, `launchUrl?`, `instructions?` | **不要回复** | 单向通知（桌面 UI 可展示为可点链接，不要静默弹浏览器） |

- 通用 dismiss 回复 `CancelUiResponse`：`{"type":"extension_ui_response","id":"<请求id>","cancelled":true}`（可选 `timedOut:true`）——对 `select`/`confirm`/`input`/`editor`/`ask`/`form` **六种需要回包的方法全部适用**，omp 的 `Y` resolve 分支见到 `'cancelled' in E && E.cancelled` 统一按 `undefined`（取消）完成 promise。
- 对未知的新 `method`（不在上表 13 种内）：遵循 Paseo 防挂死原则——保守回 `{"type":"extension_ui_response","id":req.id,"cancelled":true}`（若对方其实是单向通知，omp 端 `pendingRequests.get(id)` 为 undefined，`j.get(n.id)?.resolve(n)` 可选链静默忽略，**无副作用**！实测源码 `receiveFrame`/`et` 分支对未知 `extension_ui_response` 就是安全 no-op）。反过来，如果漏回真正需要回复的 `method`，omp 的 `pendingRequests` 会一直挂到 `timeout` 或 `abort`——因此**“需要回包方法必回，取消/超时/关闭时清理本地 pending map，未知 method 默认回 `cancelled:true`”**是零风险策略。
- 超时字段 `timeout`（毫秒）在 `Mt`/`Ut`/`Ot`/`Y` 里通过 `setTimeout` 计时，超时自动发 `{type:"extension_ui_request", method:"cancel", targetId:<原请求id>}` 并按各 dialog 默认策略收尾（`select`/`input`/`confirm` resolve `undefined`/`false`，`ask` 取推荐项，`form` 取默认 `data`）。另外 omp 端收到非预期格式的 `extension_ui_response`（如 `form` 的 `data` 含未知字段或非法 option）时，`Y` 的 `resolve` 内 `try { _(p(v)) } catch (E) { f(E) }` 会 **reject 该 UI promise**，可能导致对应工具报错或整个 prompt 失败——所以按 schema 精确构造回包很重要。

## 9. 场景⑧：`rpc_chunk` 分块边界、v2 前置条件与重组状态机

### 9.1 实测触发数据（`08-large-frame-chunk.jsonl`）

本次模型在一条 content delta 中输出 `1,060,018` 字符文本（`maxTokens` 配置 `131072`、`contextWindow` 配置 `2000000` 避免自动压缩噪音），并先发送 `set_event_filter {events:["message_end"], messageUpdates:"delta"}` 过滤 `RpcAgentEvent` 转发。实测：

- `set_event_filter` 只过滤 `sessionEvent`（经 `Me.forward` 转发的 agent session 事件），**不会**过滤非 session 通知 `prompt_result` 与 `session_settled`（二者仍正常到达，见 seq 17、18），也不会影响 `ready` / `response`。
- 录到的 `in` 帧序列（seq 10–18）：
  - seq 10：`message_end`（`role:"user"`，小帧，普通 NDJSON 一行）
  - seq 11–15：**5 条 `rpc_chunk`**，`chunkId` 全部为 **`"rpc-1"`**，`index` 按流顺序严格为 **`0, 1, 2, 3, 4`**，`count` 全为 **`5`**，`byteLength` 全为 **`1,060,506`**：
    - 前 4 条（`index` 0–3）原始切片各为 `262,144` 字节，base64 编码后 `data` 字符串各长 **349,528** 字符（`ceil(262144/3)*4 = 349528`），单条 `rpc_chunk` JSON 行约 349.7KB，远小于 1 MiB 传输上限；
    - 第 5 条（`index:4`）剩余原始字节 `1,060,506 - 4×262,144 = 11,930` 字节（≤ 262,144 上限），base64 长度 **15,908** 字符（`ceil(11930/3)*4 = 15908`）；`count = ceil(1,060,506 / 262,144) = 5` 精确吻合。
  - seq 16：`extension_ui_request`（`setWidget`，普通行）
  - seq 17：`prompt_result` `{id:"p_big_1", agentInvoked:true, status:"completed", sessionSettled:true}`（普通行）
  - seq 18：`session_settled`（普通行）
- **5 片 `data` 按顺序 `Buffer.from(data,'base64')` 拼接后总字节 = `1,060,506` = 声明的 `byteLength`，UTF-8 严格解码后 `JSON.parse` 成功**，得到 `{type:"message_end", message:{role:"assistant", content:[{type:"text", text:<1,060,018字符>}], ...}}`——**字节数、UTF-8 边界、JSON 结构完全一致，无任何重叠或缺块**。
- 若未开 `set_event_filter`（probe6 对照实验，1.3MB 文本），超过 1 MiB 的 `message_update`（因为带完整累积 `partial` 快照，文本过 1MiB 后每条 `message_update` 都 >1MiB）、`message_end`、`turn_end`、`agent_end` 会各自产生一个独立 `rpc_chunk` 组（当时一次录到 `rpc-29..33` 五个连续组共 45 个 chunk 帧，每组各自 `count`/`byteLength` 精确匹配）。**因此重组器必须支持连续处理多个不同 `chunkId` 组（前一组 `count` 个收齐后立刻进入下一组，中间可能穿插普通非 chunk 帧——只在两组之间的边界处允许普通帧穿插，单组内部绝不允许穿插任何非 chunk 帧）**。

### 9.2 `rpc_chunk` 精确帧格式与 `RpcFrameDecoder`（`H4`）严格规则

帧格式：

```json
{"type":"rpc_chunk","chunkId":"rpc-1","index":0,"count":5,"byteLength":1060506,"data":"<base64>"}
```

内嵌 `RpcFrameDecoder.push(e)` 逐字规则（`M0-OMP-02` 的 `ChunkReassembler` 直接对齐此实现，并额外加 60s 未完成超时）：

1. 非 `rpc_chunk` 帧到达时：若当前有未完成分块状态 `this.#e`，抛 `"rpc chunk sequence interrupted"`；否则要求 `e` 为对象并原样返回（普通帧直接放行）。
2. `rpc_chunk` 元数据校验（任一不满足即抛错）：
   - `chunkId`：`typeof === 'string'`，长度 `1..128`；
   - `index`、`count`、`byteLength`：`Number.isSafeInteger`；
   - `index >= 0`，`count >= 2` 且 `count <= ceil(Z_ / d)`（`Z_/d = 256`，即 `count ∈ [2, 256]`），且 `index < count`；
   - **`byteLength` 必须 `>= eT`（1,048,576）且 `<= Z_`（67,108,864）**——低于 1 MiB 声称是 chunk 的帧直接判非法；
   - `data` 必须非空字符串且匹配严格 canonical base64 正则 `/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/`，解码后 `buf.toString('base64') === data`（拒绝非规范 padding/字符），且 `buf.byteLength <= d`（≤ 262,144）。
3. 组状态推进：
   - 无活动组时：要求 `index === 0`，初始化 `{chunkId, count, byteLength, nextIndex:0, chunks:[], receivedBytes:0}`。
   - 已有活动组时：必须 `chunkId` 相同、`count` 相同、`byteLength` 相同、且 **`o.nextIndex === index`（严格连续，跳号/重号立即抛 `"rpc chunk sequence mismatch"`）**。
   - 累加 `receivedBytes += buf.byteLength`，若 `receivedBytes > byteLength` 抛错；`nextIndex++`。
   - 当 `nextIndex < count` 返回 `undefined`（继续等下一片）；当 `nextIndex === count`：要求 `receivedBytes === byteLength`，用 `new TextDecoder('utf-8', {fatal:true}).decode(Buffer.concat(chunks))` 严格 UTF-8 解码后 `JSON.parse`，结果必须是对象，清空 `this.#e` 并返回重组后的完整帧。
4. 错误恢复策略：重组器一旦抛错进入错误态后，应立即 reset 当前分块缓存并终止该绑定/连接读取（或按 `client-recovery` 设计把连接标记 broken 并拒绝后续流——因为无法安全重新对齐字节流边界）。同时加 **60s 未完成 chunk 超时清理**（`CHUNK_SEQUENCE_TIMEOUT_MS = 60_000`，防对端发半组后静默挂死造成内存驻留）。
5. **发送方向（host → omp）**：`OmpRpcClient` 按 `M0-OMP-02` 契约**不主动发 `rpc_chunk`**——发送前检查 `Buffer.byteLength(serializedLine, 'utf8') < maxFrameBytes`（严格 `<`），超过直接抛 `FRAME_TOO_LARGE`，提示调用方改走 artifact 引用或 `workstation://` URI 分页/分段读取，**绝不把超大文件 base64 塞进单条 prompt 或 tool result**。（即使 v2 下 omp 入站解码器 `WWt` 理论上支持收 `rpc_chunk`，单帧 `< 1 MiB` 的纪律更简单、更稳，也避免超大 tool result 撑爆模型上下文。）

## 10. 其他对 `OmpRpcDriver` / `OmpRpcClient` 直接有用的实测细节

1. **`get_state` 返回 `data` 字段实测**：`model`（`{id, name, api, provider, baseUrl, reasoning, input, inputConfig, ...}`）、`thinkingLevels`、`isStreaming`、`isCompacting`、`steeringMode`、`followUpMode`、`interruptMode`、`sessionId`、`sessionFile`（`--no-session` 时为 undefined/空）、`autoCompactionEnabled`、`queuedMessageCount`、`hasPendingAsyncWork`（= `session.wakeSources !== undefined`，布尔值，反映是否有后台 job/子 agent/排队消息还能唤醒 session）、**`isSettled`**（与 `session_settled` 同一谓词）、`queuedMessages`（`{steering:[], followUp:[], liveSteered:0}`）、`messageCount`、`systemPrompt`（string[]）、`dumpTools`（**数组** `ToolDescriptor[]`，每项 `{name, description, parameters}`——probe 早期打印空是脚本少写了 `.data` 层，实际就是数组）、`contextUsage` 等。崩溃恢复核对 pending 异步与 idle 状态可直接用 `get_state` 的 `isSettled` 与 `hasPendingAsyncWork`。
2. **`get_session_stats` 返回 `data`**：`{sessionId, userMessages, assistantMessages, toolCalls, toolResults, totalMessages, tokens:{input, output, reasoning, cacheRead, cacheWrite, total}, cost: <number, USD>, premiumRequests, contextUsage}`。成本读取用数值 **`data.cost`**（本机 mock `cost` 全 0 时实测 `data.cost === 0`，`tokens.input/output` 也因 `costZero` 模型配置全 0 或按 token 计数——tokens 字段在 `models.yml` 配 `cost` 为 0 时 token 计数为 0 是 omp 行为，记录成本以 `data.cost` 为准）。
3. **`set_host_tools` / `set_host_uri_schemes` 均为替换式命令**：每次增量增删工具/ scheme 要传全量列表；`OmpRpcDriver.configure` 串行队列里应重算全量再发。
4. **`--no-session` vs `--session-id` 选择**：本 spike 用 `--no-session` 隔离沙箱；Workstation 生产 driver 若需崩溃恢复（`M0-OMP-03` 提到 `--session-id` 与 `--resume`），应省略 `--no-session`，使用 `--session-dir <workstation state 下的会话目录> --session-id <小写UUID>`（`sessionId` 在 omp 内部是小写 UUID 字符串，schema `open_session` 明确“a lowercase UUID”）。`--resume <file>` 与 `--session-id` 二选一由 `launch.ts` 保证。
5. **环境变量清理**：`PI_CODING_AGENT_DIR` / `OMP_AGENT_DIR` 会改变 agent 目录解析，`PI_*` 变量可能覆盖 overlay 设置；`launch.ts` 构造子进程 env 时应以干净白名单为基础（或剔除 `PI_` 前缀中属于设置覆盖的键），只显式注入需要的 `HOME`/`PI_CODING_AGENT_DIR` 与 `GIT_TERMINAL_PROMPT=0`。

## 11. 与早期方案/直觉假设的差异对照表（主方案偏差记录）

> 按 `M0-OMP-01` 文件所有权白名单，本表落在本 spike 文档中作为后续 driver 的权威依据，不越界修改 `docs/architecture/workstation-architecture.md`。对应主架构 omp 适配小节落地实现时请以下表“实测结论”为准。

| 主题 | 早期直觉 / 文档易误解点 | 19.8.15 实测与内嵌 schema 事实 | 影响的代码位置 |
| --- | --- | --- | --- |
| `prompt` 提交文本字段 | 可能以为是 `prompt` 或 content blocks 数组 | 是 **`message: string`**，图片单独放 `images`；`streamingBehavior` 为 `'steer' \| 'followUp'` | `transport.ts` / `driver.ts` `send` |
| `prompt` 命令回包 | 以为 `type:"prompt_result"` 就是 `prompt` 命令的响应 | `prompt` 的响应是 `type:"response", command:"prompt", success:true`（仅受理回执，无 `data`）；`prompt_result` 是独立的 notification 事件（带原 prompt `id`、`status`、`sessionSettled`） | `client.ts`（按 `id` 配 `response`）、`settle.ts`（听 `prompt_result`） |
| `prompt_result` 与 `session_settled` 关系 | 以为 `session_settled` 必有且带 `id`，或只等 `agent_end` | `session_settled` 无 `id`；`prompt_result.sessionSettled:true` 时**不一定**发 `session_settled`（如 `agentInvoked:false` 的 slash command，实测只发 `prompt_result`）；普通文本回合二者实测间隔 `0ms`（`prompt_result` 在前） | `settle.ts` 双条件收尾 |
| 后台任务 `sessionSettled=false` | 以为 shell `cmd &` 就会等后台 | shell `&` 在 `--mode rpc`（`externalHost`）下立刻 `sessionSettled:true` 且不唤醒；必须用 **bash 自动转后台**（`timeout` 触发 `timeout*1000-1000ms` 窗口，或 AsyncJobManager 受管 job）才有 `sessionSettled:false` → `role:'custom'` `<system-notice>` 唤醒 turn → `session_settled`（实测间隔 1458ms） | `settle.ts`、`event-map.ts`（处理 `role:'custom'`） |
| `rpc_chunk` 触发条件 | 以为任何模式 >1MiB 都发 chunk | **仅 v2**！未 `negotiate_protocol(2)` 前 >1MiB 走字段截断（内容被省略号截掉）或 `rpc_frame_error`；v2 后行字节数+1 > `1048576` 才分块，`byteLength` 合法域 `[1048576, 67108864]`，每片原始字节 ≤ `262144`，`count ∈ [2,256]` | `client.ts` 必须先握手 v2；`chunks.ts` 严格校验 `byteLength >= eT` |
| `host_tool_call` 的 id | 容易把 `id` 与 `toolCallId` 混用或只记一个 | 同时有 `id`（bridge 调用 id）与 `toolCallId`（模型工具调用 id）；`host_tool_result`/`host_tool_update` 的 `id` 对应 **`host_tool_call.id`**；`host_tool_cancel.targetId` 也对应 **`host_tool_call.id`**；且 `host_tool_call` 先于 `tool_execution_start` 到达 | `host-calls.ts`、`event-map.ts` |
| `host_tool_cancel` 后续 | 以为 host 必须回一个 result 才结束 | omp 收到 abort 发出 `host_tool_cancel` 后**自己合成** `tool_execution_end`（`isError:true`）并在 ~24ms 内走完 `prompt_result(status:"aborted", sessionSettled:true)` + `session_settled` | `host-calls.ts`（取消即清理本地 pending，无需补 result） |
| `host_uri_request` 字段 | 以为带 `toolCallId`、`contentType` 枚举任意 | **无 `toolCallId`**（只有 `id`, `operation:'read'\|'write'`, `url`, `content?`）；回包 `contentType` **仅限 `'text/markdown' \| 'application/json' \| 'text/plain'`**；`workstation` scheme 非保留可直接注册 | `host-calls.ts`、`overlay.ts` / 静态配置 |
| `set_ask_dialog` 与 `ask` | 以为 `set_ask_dialog` 后模型可调用 `ask` 工具并发 `method:"ask"` | **`set_ask_dialog` 只控制扩展 `ui.askDialog`（`method:'ask'`）**；内置 `ask` 工具走 **`method:'form'`（`html`）** 且不需 `set_ask_dialog`，但在 `--mode rpc` 下因 `hasUI:false` **根本不创建**（`--tools` 强加会直接退出报错）；`method:'ask'` 回复 `{answers:[{id, selectedOptions:[label...]}]}`，`method:'form'` 回复 `{data:{[name]: value}}` | `launch.ts`、`host-calls.ts` / `driver.ts`（优先用 host tool 承载 `ask_user`，同时兼容 `ask`/`form`/`select`） |
| 权限审批请求与选项 | 以为 `confirm` 布尔值回 `value` 或审批选项是对象 | 审批是 **`method:'select'`, `approval:true`, `options:string[]`**（`["Approve","Approve bash for this session","Deny"]`），回 **`{value: "<option原文>"}`**（`confirm` method 才回 `{confirmed:boolean}`）；Deny 后工具 `isError:true` 但 `prompt_result.status` 仍为 `'completed'` | `policy` 桥接 / `event-map.ts` |
| UI method 回包范围 | 容易对所有 `extension_ui_request` 都回 `response` | 只有 `select`/`confirm`/`input`/`editor`/`ask`/`form` 六种需要回包；`notify`/`setStatus`/`setWidget`/`setTitle`/`set_editor_text`/`open_url`/`cancel` 是单向通知（对它们回包虽被安全忽略但属噪声；对 `cancel` 必须清理本地 pending `targetId`）。未知 method 回 `cancelled:true` 零副作用且防挂死 | `host-calls.ts` / `session.ts` |
| 命令响应与事件交错 | 以为发 `prompt` 后先收到 `response:prompt` 才会收到本回合其它事件 | slash command 内的 `extension_ui_request` 实测**先于** `response:prompt` 到达；所有命令响应一律按 `id` 在 pending map 匹配，其它帧随时并行分发 | `client.ts` |
| `--session-id` 与 `--no-session` | 计划 `--session-id` 同时 `--no-session` | 两者语义互斥（一个建持久 session 一个临时会话）；Workstation 生产 driver 应用 `--session-id <uuid>` + `--session-dir <state目录>`（去掉 `--no-session`）以支持恢复；本 spike 为沙箱隔离才用 `--no-session` | `launch.ts` |

## 12. 复现命令

```bash
# 离线验收（CI / 默认 verify 使用，纯离线、不启动模型）
node scripts/spikes/capture-omp-rpc.mjs --check-fixtures

# 查看录制计划与硬成本保护（不 spawn 任何进程）
node scripts/spikes/capture-omp-rpc.mjs --dry-run

# 离线守卫自测
node scripts/spikes/capture-omp-rpc.mjs --self-test

# 重新用真实 omp 二进制 + 127.0.0.1 本地 mock 模型录制（成本 $0，重写 fixtures 前先经临时目录全量校验）
node scripts/spikes/capture-omp-rpc.mjs --execute-local-mock

# 真实付费模型补录（默认拒绝；需显式 env 与便宜模型 endpoint，硬 --max-cost 0.5 / 累计 $2 熔断）
# WORKSTATION_RUN_LIVE_MODEL_TESTS=1 WORKSTATION_LIVE_MODEL_BASE_URL=... WORKSTATION_LIVE_MODEL_ID=... WORKSTATION_LIVE_MODEL_API_KEY=... \
#   node scripts/spikes/capture-omp-rpc.mjs --execute
```
