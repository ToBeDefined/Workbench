# ACP v1 多 Harness 适配器真实线协议 Spike 报告（M1-ACP-01）

- 生成时间：2026-12-28T14:17:00.687Z（由 `scripts/spikes/capture-acp.mjs --execute --local-mock` 自动生成实测数据）
- 录制方式：在临时 git 仓库与隔离 `HOME` / `PI_CODING_AGENT_DIR` / `CLAUDE_CONFIG_DIR` / `CODEX_HOME` 中启动**真实 ACP 适配器进程**，所有模型 HTTP 请求均指向 `127.0.0.1` 本地 OpenAI/Anthropic 兼容 mock server。
- **付费模型调用：0 次；总成本：$0.00**（`externalPaidModelCalls=false, totalCostUsd=0`）；子进程环境设置 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY=http://127.0.0.1:9` + `NO_PROXY=127.0.0.1` 阻断一切意外外网请求，未开启 `--execute` 时脚本绝不 spawn 任何 agent 或发起模型请求。
- 录制到的异构 agent 数量：**3**（阈值要求 ≥2）：`omp@19.8.15`、`@zed-industries/claude-code-acp@0.16.2`、`codex-acp@0.16.0`。
- 所有 fixture NDJSON 行格式为 `{"dir":"in"|"out","t":<ms>,"frame":{...JSON-RPC...}}`，且路径已脱敏为 `$WORKDIR` / `$TMPDIR` / `$USER_HOME` / `$ADAPTER_CACHE` 占位符。

## 1. 被测 Agent 总览与能力快照

| Agent slug | agentInfo.name / version | ACP SDK / 版本来源 | initialize 命令 | loadSession | sessionCapabilities | `_meta.steering` |
| --- | --- | --- | --- | --- | --- | --- |
| `omp-acp` | `omp` @ `19.8.15` | omp-embedded-acp-v1/19.8.15 (adapter 19.8.15) | `omp acp --model demo/demo` | true | list, fork, resume, close | {"supported":true} |
| `claude-code-acp` | `@zed-industries/claude-code-acp` @ `0.16.2` | 0.14.1 (adapter 0.16.2) | `node node_modules/@zed-industries/claude-code-acp/dist/index.js` | true | fork, list, resume | 未声明（_meta.steering 不存在） |
| `codex-acp` | `codex-acp` @ `0.16.0` | native-rust-codex-acp/0.16.0 (adapter 0.16.0) | `codex-acp ` | true | list, resume, close | 未声明（_meta.steering 不存在） |

## 2. `session/new` configOptions / modes / models 实测结构差异

### omp-acp（omp）
- 返回字段：configOptions=true（数量 3），modes=true，models=false
- configOptions 列表：`category=mode, id=mode, type=select, current="default"`；`category=model, id=model, type=select, current="demo/demo"`；`category=thought_level, id=thinking, type=select, current="high"`

### claude-code-acp（@zed-industries/claude-code-acp）
- 返回字段：configOptions=false（数量 0），modes=true，models=true
- 注意：旧版 `models.availableModels` 的模型 key 名是 `modelId` / `currentModelId`（与 `configOptions` 的 `value` / `currentValue` 不同），driver 映射须分别处理。

### codex-acp（codex-acp）
- 返回字段：configOptions=true（数量 3），modes=true，models=false
- configOptions 列表：`category=mode, id=mode, type=select, current="auto"`；`category=model, id=model, type=select, current="gpt-5.3-codex"`；`category=thought_level, id=reasoning_effort, type=select, current="medium"`

**跨 agent 共性结论与实现落点（`M1-ACP-02` `config-options.ts`）：**
- `omp acp` 的 thinking 配置项 **`category` 是 `thought_level`，但 `id` 是 `thinking`**；Codex 在已知模型元数据下 **`category=thought_level` 对应 `id=reasoning_effort`**。因此查找 thinking 配置必须**优先按 `category === "thought_level"` 匹配，不能硬编码按 `id`**。
- `claude-code-acp` **完全不返回 `configOptions`**，只返回 legacy `modes`（`default/acceptEdits/plan/dontAsk/bypassPermissions`）与 `models`（`default/opus/...`）。`session/set_mode` / `session/set_config_option` 分支必须按实际返回字段分流，不能盲发 `session/set_config_option`。
- `session/set_config_option` 实测请求参数名为 **`configId`**（不是 `optionId`：`{sessionId, configId, value}`），`omp acp` 与 `codex-acp` 均成功返回 `{configOptions: [...]}` 全量最新配置快照；legacy 模式切换 `session/set_mode` 参数为 `{sessionId, modeId}`（`claude-code-acp` 实测成功）。
- Codex 同时返回 `modes` 与 `configOptions`（字段有重叠但独立存在）；且 **`configOptions` 是否包含 `mode` / `thought_level` 依赖所选模型的元数据与 config.toml 预设**（fallback model `demo` 时只剩 `model` 一项）。

## 3. Prompt、工具调用、diff、usage 与权限请求差异

### omp-acp
- `session/prompt` 响应 stopReason 列表：["end_turn","end_turn"]；响应内是否带 `usage` 字段：**true**；场景 3 中是否收到 `usage_update` 通知：**true**。
- 是否观察到 ACP `content: [{"type":"diff", ...}]` 内容块：**false**。
- 权限请求 `options` 实测（optionId 与 kind 对照）：[[{"optionId":"allow_once","kind":"allow_once","name":"Allow once"},{"optionId":"allow_always","kind":"allow_always","name":"Always allow"},{"optionId":"reject_once","kind":"reject_once","name":"Reject"},{"optionId":"reject_always","kind":"reject_always","name":"Always reject"}]]

### claude-code-acp
- `session/prompt` 响应 stopReason 列表：["end_turn","end_turn"]；响应内是否带 `usage` 字段：**false**；场景 3 中是否收到 `usage_update` 通知：**false**。
- 是否观察到 ACP `content: [{"type":"diff", ...}]` 内容块：**true**。
- 权限请求 `options` 实测（optionId 与 kind 对照）：[[{"optionId":"allow_always","kind":"allow_always","name":"Always Allow"},{"optionId":"allow","kind":"allow_once","name":"Allow"},{"optionId":"reject","kind":"reject_once","name":"Reject"}]]

### codex-acp
- `session/prompt` 响应 stopReason 列表：["end_turn","end_turn"]；响应内是否带 `usage` 字段：**false**；场景 3 中是否收到 `usage_update` 通知：**true**。
- 是否观察到 ACP `content: [{"type":"diff", ...}]` 内容块：**false**。
- 权限请求 `options` 实测（optionId 与 kind 对照）：[[{"optionId":"approved","kind":"allow_once","name":"Yes, proceed"},{"optionId":"approved-execpolicy-amendment","kind":"allow_always","name":"Yes, and don't ask again for commands that start with `echo workstation-codex-escalated`"},{"optionId":"abort","kind":"reject_once","name":"No, and tell Codex what to do differently"}]]

**关键兼容性差异（直接影响 `M1-ACP-03` / `M1-ACP-04`）：**
- **`optionId` 绝不等于 `kind`**：`omp acp` 的 `allow_once` 选项 `optionId="allow_once"`；而 `claude-code-acp` 是 `optionId="allow"`、`codex-acp` 是 `optionId="approved"`（`allow_always` 为 `"approved-execpolicy-amendment"` 等）。因此自动裁决必须**按 `option.kind === "allow_once"` 找选项、回传其原始 `optionId`**，绝不能伪造 `optionId: "allow_once"` 发给所有 adapter（与 `M1-ACP-04` 约束一致，实测证实其必要性）。
- `claude-code-acp` 的 `session/request_permission` 在部分工具路径下字段布局与其它 adapter 存在细节差异；`tool_call` 初始 `rawInput` 可能先为空 `{}` 再在后续 `tool_call_update` 补齐，工具卡标题早期可能是泛化文案（如 `Terminal`），真实工具名在 `_meta.claudeCode.toolName` 或后续 update 中给出。
- `omp acp` 与 `codex-acp` 发送 `usage_update`（`{used, size}`），`omp acp` 还在 `session/prompt` result 带 `usage`；`claude-code-acp` 本次实测既无 prompt result `usage` 也无 `usage_update`（`usageTokensReporting` 能力应按 adapter 实测降级，不能假设 ACP v1 一定有 usage）。
- Codex `tool_call` 的 `rawInput` / `rawOutput` 是厂商 rich 对象（含 `process_id`、`turn_id`、`parsed_cmd`、`formatted_output` 等），而非 Claude/omp 的简单文本；解析输出时须支持 `content` 文本块优先、`rawOutput` 对象兜底摘要。

## 4. `session/load`、`session/resume`、`session/fork`、`session/close` 实测

- **omp-acp**（独立冷启动进程测量回放）：
  - `session/load`：response 前收到回放/加载通知 **22 条**（kinds: {"user_message_chunk":7,"tool_call":4,"tool_call_update":4,"agent_message_chunk":7}），响应 keys = ["configOptions","modes"]。
  - `session/resume`：response 前收到通知 **0 条**（kinds: {}），响应 keys = ["configOptions","modes"]（是否含 sessionId：false）。
  - `session/fork`：支持（返回新 sessionId）；`session/close`：支持（返回空对象 `{}`）。
- **claude-code-acp**（独立冷启动进程测量回放）：
  - `session/load`：response 前收到回放/加载通知 **16 条**（kinds: {"user_message_chunk":4,"tool_call":4,"tool_call_update":4,"agent_message_chunk":4}），响应 keys = ["modes","models"]。
  - `session/resume`：response 前收到通知 **0 条**（kinds: {}），响应 keys = ["sessionId","models","modes"]（是否含 sessionId：true）。
  - `session/fork`：支持（返回新 sessionId）；`session/close`：不支持 / Method not found（见 fixture 07 错误对象）。
- **codex-acp**（独立冷启动进程测量回放）：
  - `session/load`：response 前收到回放/加载通知 **14 条**（kinds: {"user_message_chunk":4,"tool_call":3,"tool_call_update":3,"agent_message_chunk":4}），响应 keys = ["modes","configOptions"]。
  - `session/resume`：response 前收到通知 **0 条**（kinds: {}），响应 keys = ["modes","configOptions"]（是否含 sessionId：false）。
  - `session/fork`：不支持（返回 JSON-RPC 错误，详见 fixture 07）；`session/close`：支持（返回空对象 `{}`）。

**结论：**
- 三家都声明 `loadSession: true`，冷启动 `session/load` 均在 response **之前**回放 `user_message_chunk` / `tool_call` / `tool_call_update` / `agent_message_chunk`（回放边界以 `session/load` 响应到达为准，回放帧含完整历史而非增量）。
- 冷启动 `session/resume` 三家实测 response 前均为 **0 条历史回放通知**；且 **`session/resume` 响应在 `omp acp` 与 `codex-acp` 上省略 `sessionId` 字段**（仅返回 `configOptions`/`modes`，`claude-code-acp` 返回 `sessionId`）——因此 `M1-ACP-02` 在 `session/resume` 后必须使用**请求时传入的 sessionId**，不能依赖 response.sessionId 存在。
- `fork` / `close` 与 `sessionCapabilities` 完全一致：`omp acp` 支持 `fork` 与 `close`；`claude-code-acp` 支持 `fork` 但不支持 `close`（返回 `-32601`）；`codex-acp` 支持 `close` 但不支持 `fork`（返回 `-32601`）。`fork` 响应格式亦不同（`omp` 返回 `{sessionId, configOptions, modes}`，`claude` 返回 `{sessionId, models, modes}`）。
- 错误响应 `error.data` 类型不固定：`claude-code-acp` 是 `{method: "..."}` 对象，而 `codex-acp` 是字符串 `"session/fork"`（`error.message` 一个是 `"Method not found": ...` 一个是纯 `"Method not found"`）——错误分类必须优先看 `error.code === -32601`，不能解析 `message` 或假设 `data` 类型。

## 5. Steering（`_session/steering`）实测差异

- **omp-acp**：idle 时响应 = `{"outcome":"promptRequired","queue":"steering"}`；活跃 turn 时响应 = `{"outcome":"injected","queue":"steering"}`
- **claude-code-acp**：idle 时响应 = `{"error":{"code":-32601,"message":"\"Method not found\": _session/steering","data":{"method":"_session/steering"}}}`；活跃 turn 时响应 = `未测/不支持（无 _meta.steering 声明）`
- **codex-acp**：idle 时响应 = `{"error":{"code":-32601,"message":"Method not found","data":"_session/steering"}}`；活跃 turn 时响应 = `未测/不支持（无 _meta.steering 声明）`

**结论（供 `M1-ACP-03` `steering.ts` 直接落地）：**
- 只有 `omp acp` 在 `initialize` 返回 `_meta: { steering: { supported: true } }`；`claude-code-acp` 与 `codex-acp` 均无 `_meta.steering`，调用 `_session/steering` 返回 `-32601 Method not found`。因此 `activeSteering: "extension_prompt"` 只能在 `_meta.steering.supported === true` 时暴露。
- **omp 19.8.15 的 `_meta.steering` 实际读取字段是 `queue`（`"steering"` | `"followUp"`，缺省 `"steering"`），不是 `idleBehavior`**（源码内嵌 JS 实测确认：`steeringQueueFromMeta` 检查 `e.steering.queue === "followUp"`）。带 `idleBehavior:"promptRequired"` 不会报错（未知键被忽略），omp 空闲时天然返回 `{outcome:"promptRequired", queue:"steering"}`、活跃 turn 内返回 `{outcome:"injected", queue:"steering"}`，异常时返回 `{outcome:"failed", reason}`。driver 解析须同时兼容 `injected` / `promptRequired` / `failed`（及卡面提到的 `startedNewTurn`）。

## 6. Subagent 事件形态（`subagent_update` vs 工具卡/厂商 tag）

- **omp-acp**：场景 ⑦ update kinds = `{"tool_call":1,"tool_call_update":7,"agent_message_chunk":2,"user_message_chunk":1,"usage_update":1,"session_info_update":1}`
  - 结构化证据：`{"carrier":"task tool_call/tool_call_update rawOutput.details","taskToolKind":"other","rawInputShape":["context","tasks"],"progressIds":["EnchantingAlligator"],"progressStatusesObserved":["pending","running","completed"],"asyncJobId":"EnchantingAlligator"}`
- **claude-code-acp**：场景 ⑦ update kinds = `{"available_commands_update":1,"tool_call":2,"tool_call_update":2,"agent_message_chunk":2}`
  - 结构化证据：`{"carrier":"_meta.claudeCode on Task tool_call / tool_call_update","toolNameMeta":"Task","toolCallKind":"think","hasToolResponse":true,"agentId":"aa53977","toolResponseKeys":["status","prompt","agentId","content","totalDurationMs","totalTokens","totalToolUseCount","usage"]}`
- **codex-acp**：场景 ⑦ update kinds = `{"agent_message_chunk":1,"usage_update":1}`
  - 结构化证据：`{"carrier":"none observed in this probe run","toolCalls":0}`

**结论（全部基于本次录制帧实测）：**
- 三家在 `session/update.sessionUpdate` 上均未发出新草案的 `"subagent_update"` 标签，子代理事件载体是**工具卡 + 厂商私有字段**：
  1. `omp acp`：`task` 工具卡（`kind: "other"`，批量入参 `rawInput: {context, tasks[]}`）的 **`tool_call_update.rawOutput.details.progress[]`** 暴露每个子代理的 `id`（子代理 ID）、`status`（实测观察到 `pending → running → completed` 状态迁移）、`recentTools` / `recentOutput` / `toolCount` / `requests` / `tokens` / `cost` / `resolvedModel` / `contextTokens`，以及 `details.async.jobId`（与 progress id 相同）。映射 child session id 时应取 `progress[i].id` / `details.async.jobId`。
  2. `claude-code-acp`：`Task` 工具卡（`kind: "think"`）的 **`_meta.claudeCode.toolName === "Task"`** 标识子代理工具，`tool_call_update._meta.claudeCode.toolResponse` 中携带 **`agentId`**（如录制中的子代理 id）、`prompt`、`content`、`totalDurationMs`、`usage`。
  3. `codex-acp`：本次 `WORKSTATION_ACP_SUBAGENT_MARKER` 探测回合只返回文本与 `usage_update`（未观察到子代理 `tool_call` 帧；工具列表里有 `multi_agent_v1` 工具/命名空间但未在本次参数下触发）——因此 `codex-acp` 的 `subagentObservation` 能力初始应保守标为 `'summary_only'` 或按后续专门多智能体 Spike 再收紧，不可凭工具名存在就声明完整 child session 观测。
- `M1-ACP-03` 的 `SubagentTable` 与事件映射必须处理 announce-before-traffic，并把上述 `task`/`Task` 工具卡桥接成内部 `subagent_announced` / `subagent_state_changed` / `subagent_message`（同时保留未来标准 `subagent_update` 分支兼容）。

## 7. MCP stdio 注入与厂商行为备注

- `session/new` 携带本地 stdio MCP server（`{name, command, args, env:[{name,value}]}`）在三个 adapter 上均被接受并成功返回 `sessionId`（见各 agent `02-session-new-config.jsonl`）；stdio MCP 是 ACP 强制支持传输。Codex `mcpCapabilities` 实测 `{http: true, sse: false, acp: false}`（不支持 sse），omp 与 Claude `{http: true, sse: true}`。
- Codex 新版已移除 `wire_api = "chat"`（实测报错 `` `wire_api = "chat"` is no longer supported ``），本地 mock 必须使用 `wire_api = "responses"`（Responses API SSE），`config.toml` 必须位于存在的 `CODEX_HOME` 下（不存在会直接退出并报错）。
- Codex 使用自定义 provider 且模型名不在内置元数据表（如 `demo`）时会向 `agent_message_chunk` 注入一条 fallback metadata 警告文本；使用真实存在的内置模型 id（如 `gpt-5.3-codex`）配合本地 `base_url` 可避免该警告并完整拿到 `thought_level` 等 `configOptions`。

## 附：Fixture 离线校验

```bash
node scripts/spikes/capture-acp.mjs --check-fixtures
```
