--!nonstrict
-- Host-side block store for Mission Control.
-- Maintains per-pane block instances (deduping re-init after plugin reload), reference-counted
-- bridge subscriptions, 50ms coalesced renders for network pushes and offline/reconnect handling.
-- Zero module requires: dependencies (decodeIntent, applyEvent, bridge, timers) are injected.

local M = {}

local DEFAULT_THROTTLE_MS = 50
local DEFAULT_REQUEST_TIMEOUT_MS = 10_000

local MODEL_FIELDS = {
	"activeTab",
	"selectedTab",
	"selectedTaskId",
	"selectedGateId",
	"lastSeq",
	"viewMode",
	"snapshotVersion",
	"tasks",
	"gates",
	"evidence",
	"failures",
	"plan",
	"timeline",
	"cost",
	"treeHash",
	"treeHashStatus",
	"mobile",
	"filter",
	"offline",
	"bridgeConnected",
	"pendingGateIds",
	"gateNotes",
	"loading",
	"lastError",
	"launchForm",
	"launchResult",
	"launchBusy",
	"taskActivity",
}

local function shallowCopy(t)
	local out = {}
	if type(t) == "table" then
		for k, v in t do
			out[k] = v
		end
	end
	return out
end

local function copyModelFields(target, source)
	for _, k in MODEL_FIELDS do
		if source[k] ~= nil then
			target[k] = source[k]
		end
	end
end

local function asArray(v)
	if type(v) ~= "table" then
		return {}
	end
	if #v > 0 or next(v) == nil then
		return v
	end
	local out = {}
	for _, item in v do
		table.insert(out, item)
	end
	return out
end

local function channelForScope(taskId, threadId)
	if taskId ~= nil and tostring(taskId) ~= "" then
		return "mission:task=" .. tostring(taskId)
	end
	if threadId ~= nil and tostring(threadId) ~= "" then
		return "mission:thread=" .. tostring(threadId)
	end
	return "mission"
end

local function buildRpcForIntent(intent, sequence, nowMs)
	if intent.kind == "resolve_gate" then
		local req = {
			gateId = tostring(intent.gateId),
			choice = tostring(intent.choice),
			idempotencyKey = "wb-gate-" .. tostring(intent.gateId) .. "-" .. tostring(sequence) .. "-" .. tostring(math.floor(nowMs or 0)),
		}
		if type(intent.note) == "string" and intent.note ~= "" then
			req.note = string.sub(intent.note, 1, 4096)
		end
		if type(intent.expectedRevision) == "number" and intent.expectedRevision >= 0 then
			req.expectedRevision = math.floor(intent.expectedRevision)
		end
		if type(intent.actionDigest) == "string" and #intent.actionDigest >= 8 then
			req.actionDigest = intent.actionDigest
		end
		return "gate.resolve", req
	end
	if intent.kind == "pause_run" and intent.runId ~= nil then
		return "run.cancel", { runId = tostring(intent.runId), reason = "Paused from Mission Control" }
	end
	if intent.kind == "cancel_task" and intent.taskId ~= nil then
		return "task.cancel", { taskId = tostring(intent.taskId), reason = "Cancelled from Mission Control" }
	end
	if intent.kind == "start_task" and type(intent.params) == "table" then
		return "task.create", intent.params
	end
	return nil, nil
end

function M.create(opts)
	local o = type(opts) == "table" and opts or {}
	local setTimer = o.setTimer or function(ms, fn)
		return tern.timer(ms, function(_cx)
			fn()
		end)
	end
	local cancelTimer = o.cancelTimer or function(h)
		if type(h) == "function" then
			h()
		elseif h then
			pcall(function()
				h:cancel()
			end)
		end
	end
	local throttleMs = tonumber(o.throttleMs or DEFAULT_THROTTLE_MS) or DEFAULT_THROTTLE_MS
	local requestTimeoutMs = tonumber(o.requestTimeoutMs or DEFAULT_REQUEST_TIMEOUT_MS) or DEFAULT_REQUEST_TIMEOUT_MS
	local decodeIntent = o.decodeIntent
	local applyEventFn = o.applyEvent
	local nowFn = o.now or function()
		return tern.now()
	end
	local bridge = o.bridge

	local store = {
		bridge = bridge,
		instances = {},
		byState = {},
		channelRefs = {},
		channelSubscribed = {},
		channelParams = {},
		channelFilter = {},
		rpcSeq = 0,
		bridgeConnected = true,
		closed = false,
	}

	local function safeToast(inst, level, title, sub)
		local cx = inst and inst.cx
		if cx and type(cx.toast) == "function" then
			pcall(function()
				cx:toast(level, title, sub)
			end)
		end
	end

	local function renderNow(inst)
		if inst.closed or store.closed then
			return
		end
		inst.dirty = false
		local cx = inst.cx
		if cx and type(cx.render) == "function" then
			inst.renderCount = inst.renderCount + 1
			pcall(function()
				cx:render()
			end)
		end
	end

	local function scheduleRender(inst)
		if inst.closed or store.closed then
			return
		end
		inst.dirty = true
		if inst.renderTimer ~= nil then
			return
		end
		inst.renderTimer = setTimer(throttleMs, function()
			inst.renderTimer = nil
			if inst.closed or not inst.dirty or store.closed then
				return
			end
			renderNow(inst)
		end)
	end

	local function bridgeRequest(method, params, cb)
		local b = store.bridge
		if not b or type(b.request) ~= "function" then
			if cb then
				pcall(cb, nil, { message = "bridge is not connected to Core", code = "BRIDGE_UNAVAILABLE" })
			end
			return false
		end
		local ok, err = pcall(function()
			b:request(method, params or {}, cb, requestTimeoutMs)
		end)
		if not ok then
			if cb then
				pcall(cb, nil, { message = tostring(err), code = "BRIDGE_CALL_FAILED" })
			end
			return false
		end
		return true
	end

	local function applyReducerToState(state, action)
		if type(applyEventFn) ~= "function" then
			return
		end
		local nextVm = applyEventFn(shallowCopy(state), action)
		if type(nextVm) == "table" then
			copyModelFields(state, nextVm)
		end
	end

	local function sendBridgeSubscribe(channel)
		local spec = store.channelParams[channel] or {}
		local innerParams = shallowCopy(spec.params or {})
		store.channelSubscribed[channel] = true
		bridgeRequest("bridge.subscribe", {
			channel = channel,
			method = spec.method or "events.subscribe",
			params = innerParams,
			snapshotMethod = spec.snapshotMethod or "task.list",
			snapshotParams = spec.snapshotParams or { limit = 50 },
		}, function(_r, err)
			if err then
				store.channelSubscribed[channel] = nil
			end
		end)
	end

	local function ensureChannel(channel, coreParams, taskFilter)
		if coreParams ~= nil then
			store.channelParams[channel] = coreParams
		elseif store.channelParams[channel] == nil then
			store.channelParams[channel] = {}
		end
		if taskFilter ~= nil then
			store.channelFilter[channel] = taskFilter
		elseif store.channelFilter[channel] == nil then
			store.channelFilter[channel] = {}
		end
		if store.channelSubscribed[channel] then
			return
		end
		sendBridgeSubscribe(channel)
	end

	local function releaseChannel(channel)
		local count = math.max(0, (store.channelRefs[channel] or 0) - 1)
		if count == 0 then
			store.channelRefs[channel] = nil
			store.channelFilter[channel] = nil
			if store.channelSubscribed[channel] then
				store.channelSubscribed[channel] = nil
				bridgeRequest("bridge.unsubscribe", { channel = channel }, nil)
			end
		else
			store.channelRefs[channel] = count
		end
	end

	local function subscribeInstanceToChannel(inst, channel, coreParams, taskFilter)
		if inst.channels[channel] then
			return false
		end
		inst.channels[channel] = true
		store.channelRefs[channel] = (store.channelRefs[channel] or 0) + 1
		ensureChannel(channel, coreParams, taskFilter)
		return true
	end

	function store:requestSnapshot(state, cb)
		local inst = store.byState[state]
		if (inst and inst.closed) or store.closed then
			return
		end
		bridgeRequest(o.snapshotMethod or "task.list", o.snapshotParams or { limit = 50 }, function(result, err)
			if (inst and inst.closed) or store.closed then
				return
			end
			if err or result == nil then
				if err and err.message then
					state.lastError = tostring(err.message)
				end
				if store.bridgeConnected == false or (err and (err.code == "BRIDGE_UNAVAILABLE" or err.code == "BRIDGE_EXIT")) then
					state.offline = true
					state.bridgeConnected = false
				end
				if inst then
					scheduleRender(inst)
				end
				if cb then
					pcall(cb, false, err)
				end
				return
			end

			local snapPayload = type(result.snapshot) == "table" and result.snapshot or result
			if type(applyEventFn) == "function" then
				local cur = shallowCopy(state)
				local nextVm = applyEventFn(cur, {
					type = "server_snapshot",
					snapshot = {
						version = tonumber(snapPayload.version or snapPayload.seq) or (tonumber(cur.snapshotVersion) or 0) + 1,
						tasks = snapPayload.tasks or state.tasks,
						gates = snapPayload.gates or state.gates,
						bridgeConnected = true,
						offline = false,
					},
				})
				if type(nextVm) == "table" then
					copyModelFields(state, nextVm)
				end
			elseif type(snapPayload.tasks) == "table" then
				state.tasks = asArray(snapPayload.tasks)
			end
			if type(snapPayload.gates) == "table" then
				state.gates = asArray(snapPayload.gates)
			end
			if type(snapPayload.plan) == "table" then
				state.plan = snapPayload.plan
			end
			if type(snapPayload.cost) == "table" then
				state.cost = snapPayload.cost
			end
			state.offline = false
			state.bridgeConnected = true
			state.lastError = nil
			state.loading = false
			if inst then
				scheduleRender(inst)
			end
			if cb then
				pcall(cb, true, result)
			end
		end)
	end

	local function initScopeChannels(inst, state, saved)
		local lastSeq = tonumber(state.lastSeq) or tonumber(type(saved) == "table" and saved.lastSeq) or 0
		state.lastSeq = lastSeq
		local selectedTaskId = state.selectedTaskId
		local scopeChannel = channelForScope(selectedTaskId, state.threadId)
		local baseParams = { afterSeq = lastSeq }
		subscribeInstanceToChannel(inst, scopeChannel, {
			method = "events.subscribe",
			params = shallowCopy(baseParams),
			snapshotMethod = "task.list",
			snapshotParams = { limit = 50 },
		}, { taskId = selectedTaskId })
		if scopeChannel ~= "mission" then
			subscribeInstanceToChannel(inst, "mission", {
				method = "events.subscribe",
				params = { afterSeq = lastSeq },
				snapshotMethod = "task.list",
				snapshotParams = { limit = 50 },
			}, {})
		end
	end

	function store:initBlock(state, cx, args, saved)
		args = type(args) == "table" and args or {}
		local paneId = cx and cx.pane
		local instKey = (paneId ~= nil) and ("pane-" .. tostring(paneId)) or ("anon-" .. tostring(state))

		local existing = store.instances[instKey]
		if existing and not existing.closed then
			local priorModel = shallowCopy(existing.state)
			store.byState[existing.state] = nil
			store.byState[state] = existing
			existing.state = state
			existing.cx = cx
			existing.closed = false

			copyModelFields(state, priorModel)
			local tab = (type(saved) == "table" and saved.selectedTab) or priorModel.activeTab or priorModel.selectedTab or "overview"
			local selectedTaskId = (type(saved) == "table" and saved.selectedTaskId) or priorModel.selectedTaskId
			if args[1] ~= nil and args[1] ~= "" and type(saved) ~= "table" then
				selectedTaskId = args[1]
			end
			state.activeTab = tab
			state.selectedTab = tab
			state.selectedTaskId = selectedTaskId
			state.viewMode = (type(saved) == "table" and saved.viewMode) or priorModel.viewMode or "default"
			state.lastSeq = tonumber(type(saved) == "table" and saved.lastSeq) or tonumber(priorModel.lastSeq) or 0
			state.offline = not store.bridgeConnected
			state.bridgeConnected = store.bridgeConnected
			state.loading = false
			existing.lastActiveTab = tab
			existing.lastSelectedTaskId = selectedTaskId

			store:requestSnapshot(state, nil)
			return state
		end

		local tab = state.selectedTab or state.activeTab or (type(saved) == "table" and saved.selectedTab) or "overview"
		local selectedTaskId = state.selectedTaskId
		if selectedTaskId == nil and type(saved) == "table" then
			selectedTaskId = saved.selectedTaskId
		end
		if (selectedTaskId == nil or selectedTaskId == "") and args[1] ~= nil and args[1] ~= "" then
			selectedTaskId = args[1]
		end

		local lastSeq = tonumber(state.lastSeq) or tonumber(type(saved) == "table" and saved.lastSeq) or 0
		local inst = {
			key = instKey,
			state = state,
			cx = cx,
			channels = {},
			renderTimer = nil,
			dirty = false,
			renderCount = 0,
			closed = false,
			lastActiveTab = tab,
			lastSelectedTaskId = selectedTaskId,
		}
		store.instances[instKey] = inst
		store.byState[state] = inst

		state.activeTab = tab
		state.selectedTab = tab
		state.selectedTaskId = selectedTaskId
		state.lastSeq = lastSeq
		state.viewMode = state.viewMode or (type(saved) == "table" and saved.viewMode) or "default"
		state.bridgeConnected = store.bridgeConnected and state.offline ~= true
		state.offline = state.bridgeConnected == false

		initScopeChannels(inst, state, saved)
		store:requestSnapshot(state, nil)
		return state
	end

	function store:setBridgeConnected(connected, _info)
		local wasConnected = store.bridgeConnected
		store.bridgeConnected = connected == true
		for _, inst in store.instances do
			if not inst.closed then
				inst.state.bridgeConnected = store.bridgeConnected
				inst.state.offline = not store.bridgeConnected
				if connected then
					inst.state.lastError = nil
				end
				scheduleRender(inst)
			end
		end
		if connected and not wasConnected and not store.closed then
			for channel, _ in store.channelRefs do
				local spec = store.channelParams[channel] or {}
				local innerParams = shallowCopy(spec.params or {})
				local maxSeq = 0
				for _, inst in store.instances do
					if inst.channels[channel] and (tonumber(inst.state.lastSeq) or 0) > maxSeq then
						maxSeq = tonumber(inst.state.lastSeq) or 0
					end
				end
				if spec.method == "events.subscribe" or innerParams.afterSeq ~= nil then
					innerParams.afterSeq = maxSeq
				end
				store.channelParams[channel] = shallowCopy(spec)
				store.channelParams[channel].params = innerParams
				sendBridgeSubscribe(channel)
			end
			for _, inst in store.instances do
				if not inst.closed then
					store:requestSnapshot(inst.state, nil)
				end
			end
		end
	end

	function store:handlePush(channel, data)
		if type(data) ~= "table" or store.closed then
			return
		end

		if data.kind == "status" and (data.state == "disconnected" or data.state == "connected" or data.state == "reconnected") then
			store:setBridgeConnected(data.state ~= "disconnected", data)
			return
		end

		for _, inst in store.instances do
			if not inst.closed and inst.channels[channel] then
				if data.kind == "snapshot" then
					inst.state.loading = false
					inst.state.offline = false
					inst.state.bridgeConnected = true
					local snap = data.snapshot
					if type(snap) == "table" and type(applyEventFn) == "function" then
						local cur = shallowCopy(inst.state)
						local nextVm = applyEventFn(cur, {
							type = "server_snapshot",
							snapshot = {
								version = tonumber(snap.version or snap.seq) or (tonumber(cur.snapshotVersion) or 0) + 1,
								tasks = snap.tasks or cur.tasks,
								gates = snap.gates or cur.gates,
								plan = snap.plan,
								timeline = snap.timeline,
								evidence = snap.evidence,
								cost = snap.cost,
								mobile = snap.mobile,
							},
						})
						if type(nextVm) == "table" then
							copyModelFields(inst.state, nextVm)
						end
					elseif type(snap) == "table" and type(snap.tasks) == "table" then
						inst.state.tasks = asArray(snap.tasks)
					end
					if type(data.afterSeq) == "number" and data.afterSeq > (tonumber(inst.state.lastSeq) or 0) then
						inst.state.lastSeq = data.afterSeq
					end
					scheduleRender(inst)
				elseif data.kind == "subscription_error" or data.kind == "truncated" then
					if data.kind == "subscription_error" then
						inst.state.lastError = tostring(type(data.error) == "table" and data.error.message or data.error or "subscription error")
					end
					scheduleRender(inst)
				else
					local filter = store.channelFilter[channel]
					local evTaskId = data.taskId or (type(data.payload) == "table" and data.payload.taskId) or nil
					local matchFilter = true
					if filter and filter.taskId ~= nil and evTaskId ~= nil and tostring(filter.taskId) ~= tostring(evTaskId) then
						matchFilter = false
					end
					if matchFilter then
						local action = shallowCopy(data)
						if type(data.payload) == "table" then
							for k, v in data.payload do
								if action[k] == nil then
									action[k] = v
								end
							end
						end
						action.type = tostring(data.type or data.kind or data.eventType or "event")
						applyReducerToState(inst.state, action)
						if type(data.seq) == "number" and data.seq > (tonumber(inst.state.lastSeq) or 0) then
							inst.state.lastSeq = data.seq
						end
						inst.state.offline = false
						inst.state.bridgeConnected = true
						scheduleRender(inst)
					end
				end
			end
		end
	end

	local function findTaskCwdLocal(state, taskId)
		for _, t in state.tasks or {} do
			if type(t) == "table" and tostring(t.id) == tostring(taskId) then
				if type(t.cwd) == "string" and t.cwd ~= "" then
					return t.cwd
				end
				if type(t.spec) == "table" and type(t.spec.cwd) == "string" and t.spec.cwd ~= "" then
					return t.spec.cwd
				end
			end
		end
		return nil
	end

	local function summarizeActivityEvent(ev)
		if type(ev) ~= "table" then
			return tostring(ev)
		end
		local evType = tostring(ev.type or "event")
		local p = if type(ev.payload) == "table" then ev.payload else {}
		local prefixMap = {
			message_completed = "",
			message_delta = "",
			plan_updated = "计划 · ",
			tool_started = "工具 · ",
			tool_completed = "结果 · ",
			tool_progress = "进度 · ",
			gate_opened = "审批 · ",
			gate_resolved = "裁决 · ",
			prompt_sent = "指令 · ",
			turn_started = "回合 · ",
			turn_completed = "回合 · ",
		}
		local prefix = prefixMap[evType]
		if prefix == nil then
			prefix = tostring(evType) .. " · "
		end
		local text = nil
		if type(p.text) == "string" and p.text ~= "" then
			text = p.text
		elseif type(p.summary) == "string" and p.summary ~= "" then
			text = p.summary
		elseif type(p.toolName) == "string" then
			text = p.toolName
		elseif type(p.title) == "string" and p.title ~= "" then
			text = p.title
		else
			text = ""
		end
		text = string.gsub(text, "\n", " ")
		if text == "" then
			return string.sub(prefix:gsub("%s*·%s*$", ""), 1, 40)
		end
		return prefix .. string.sub(text, 1, 200)
	end

	local function scheduleStateRender(state, inst)
		local targetInst = inst or store.byState[state]
		if targetInst and not targetInst.closed then
			scheduleRender(targetInst)
		end
	end

	local function fetchTaskActivity(state, taskId, threadId, inst)
		local function loadThreadEvents(tid)
			bridgeRequest("context.events", { threadId = tid, afterSeq = 0, limit = 200 }, function(res, _err)
				local list = (type(res) == "table" and type(res.events) == "table") and res.events or {}
				local out = {}
				local startIdx = math.max(1, #list - 19)
				for i = startIdx, #list do
					local ev = list[i]
					table.insert(out, { id = tostring(i), text = summarizeActivityEvent(ev) })
				end
				state.taskActivity = { taskId = tostring(taskId), threadId = tostring(tid), events = out }
				scheduleStateRender(state, inst)
			end)
		end

		if type(threadId) == "string" and threadId ~= "" then
			loadThreadEvents(threadId)
			return
		end

		bridgeRequest("thread.list", { taskId = tostring(taskId), limit = 5 }, function(res, _err)
			local threads = (type(res) == "table" and type(res.threads) == "table") and res.threads or {}
			local first = threads[1]
			local tid = type(first) == "table" and (first.id or first.threadId) or nil
			if tid ~= nil and tostring(tid) ~= "" then
				loadThreadEvents(tostring(tid))
			else
				state.taskActivity = { taskId = tostring(taskId), events = {} }
				scheduleStateRender(state, inst)
			end
		end)
	end

	local function spawnTernChatTab(cwd, threadId, onDone)
		local ternExe = tern.getenv("WB_TERN_BIN") or "/Applications/Tern.app/Contents/MacOS/tern"
		local agentId = tern.getenv("WB_FACADE_AGENT_ID") or "wb-omp"
		local argv = { ternExe, "new", "tab", "--cwd", cwd, "--keep-open", "--", ternExe, "acp", agentId }
		if type(threadId) == "string" and threadId ~= "" then
			table.insert(argv, "--resume")
			table.insert(argv, threadId)
		end
		tern.process.run(argv, { timeout_ms = 15000 }, function(r)
			local ok = r ~= nil and r.status == 0
			if onDone then
				onDone(ok, r and r.stderr or "")
			end
		end)
	end

	local function openChatForTask(state, taskId, inst)
		local cwd = findTaskCwdLocal(state, taskId)
		if cwd == nil or cwd == "" then
			local f = type(state.launchForm) == "table" and state.launchForm.cwd or nil
			cwd = (type(f) == "string" and f ~= "") and f or (tern.getenv("PWD") or "/tmp")
		end
		local tid = nil
		local act = state.taskActivity
		if type(act) == "table" and tostring(act.taskId or "") == tostring(taskId) and type(act.threadId) == "string" then
			tid = act.threadId
		end
		local lr = state.launchResult
		if (tid == nil or tid == "") and type(lr) == "table" and tostring(lr.taskId or "") == tostring(taskId) and type(lr.threadId) == "string" then
			tid = lr.threadId
		end
		local function done(ok, stderrText)
			if not ok then
				safeToast(inst, "error", "Open chat failed", tostring(stderrText or ""))
			end
		end
		if tid ~= nil and tid ~= "" then
			spawnTernChatTab(cwd, tid, done)
			return
		end
		bridgeRequest("thread.list", { taskId = tostring(taskId), limit = 5 }, function(res, _err)
			local threads = (type(res) == "table" and type(res.threads) == "table") and res.threads or {}
			local first = threads[1]
			local found = type(first) == "table" and (first.id or first.threadId) or nil
			spawnTernChatTab(cwd, found ~= nil and tostring(found) or nil, done)
		end)
	end

	function store:event(state, ev, cx)
		if cx ~= nil then
			local inst0 = store.byState[state]
			if inst0 then
				inst0.cx = cx
			end
		end
		local inst = store.byState[state]
		if type(decodeIntent) ~= "function" or inst == nil then
			return
		end
		local key = tostring(ev and ev.key or "")
		local name = tostring(ev and ev.ev or ev and ev.name or "")
		local value = ev and ev.value
		local intent = decodeIntent(key, name, value)
		if type(intent) ~= "table" then
			return
		end

		if intent.kind == "select_tab" then
			state.activeTab = intent.tab
			state.selectedTab = intent.tab
			inst.lastActiveTab = intent.tab
			renderNow(inst)
			return
		end

		if intent.kind == "select_task" then
			state.selectedTaskId = intent.taskId
			state.activeTab = "detail"
			state.selectedTab = "detail"
			inst.lastSelectedTaskId = intent.taskId
			inst.lastActiveTab = "detail"
			scheduleRender(inst)
			store:requestSnapshot(state, nil)
			fetchTaskActivity(state, intent.taskId, nil, inst)
			return
		end

		if intent.kind == "launch_field" then
			local form = type(state.launchForm) == "table" and state.launchForm or { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" }
			form[intent.field] = intent.value
			state.launchForm = form
			scheduleRender(inst)
			return
		end

		if intent.kind == "launch_choice" then
			local form = type(state.launchForm) == "table" and state.launchForm or { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" }
			form[intent.field] = intent.value
			state.launchForm = form
			scheduleRender(inst)
			return
		end

		if intent.kind == "launch_reset" then
			state.launchForm = { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" }
			state.launchResult = nil
			state.lastError = nil
			scheduleRender(inst)
			return
		end

		if intent.kind == "launch_submit" then
			if state.launchBusy == true then
				return
			end
			local form = type(state.launchForm) == "table" and state.launchForm or {}
			local goal = tostring(form.goal or ""):gsub("^%s+", ""):gsub("%s+$", "")
			if goal == "" then
				state.lastError = "请先输入任务目标 (Goal)"
				safeToast(inst, "error", "无法发起任务", "请先在任务目标输入框填写目标")
				scheduleRender(inst)
				return
			end
			state.launchBusy = true
			state.lastError = nil
			store.rpcSeq = store.rpcSeq + 1
			local idem = "wb-luau-" .. tostring(store.rpcSeq) .. "-" .. tostring(math.floor(nowFn()))
			local params = {
				goal = goal,
				title = string.sub(goal, 1, 60),
				mode = form.mode == "session" and "session" or "workflow",
				driverKind = (type(form.driverKind) == "string" and form.driverKind ~= "") and form.driverKind or "omp-rpc",
				isolationMode = type(form.isolationMode) == "string" and form.isolationMode or "auto",
				autonomyProfile = type(form.autonomyProfile) == "string" and form.autonomyProfile or "A2",
				idempotencyKey = idem,
			}
			if type(form.cwd) == "string" and form.cwd ~= "" then
				params.cwd = form.cwd
			end
			renderNow(inst)
			bridgeRequest("workbench.launch", params, function(res, err)
				state.launchBusy = false
				if err ~= nil then
					state.lastError = tostring(type(err) == "table" and (err.message or err.code) or err)
					safeToast(inst, "error", "Launch failed", state.lastError)
					scheduleRender(inst)
					return
				end
				state.launchResult = type(res) == "table" and res or nil
				if type(res) == "table" and res.taskId ~= nil then
					state.selectedTaskId = res.taskId
					state.activeTab = "detail"
					state.selectedTab = "detail"
					inst.lastActiveTab = "detail"
					store:requestSnapshot(state, nil)
					fetchTaskActivity(state, res.taskId, type(res.threadId) == "string" and res.threadId or nil, inst)
				end
				scheduleRender(inst)
			end)
			return
		end

		if intent.kind == "open_chat" then
			openChatForTask(state, intent.taskId, inst)
			return
		end

		if intent.kind == "set_filter" then
			state.filter = intent.value
			scheduleRender(inst)
			return
		end

		if intent.kind == "set_gate_note" then
			local notes = shallowCopy(state.gateNotes)
			notes[intent.gateId] = intent.note
			state.gateNotes = notes
			scheduleRender(inst)
			return
		end

		if intent.kind == "refresh" then
			store:requestSnapshot(state, nil)
			return
		end

		if intent.kind == "resolve_gate" then
			store.rpcSeq = store.rpcSeq + 1
			local expectedRev = nil
			for _, g in state.gates or {} do
				if type(g) == "table" and tostring(g.id or g.gateId) == tostring(intent.gateId) then
					if type(g.revision) == "number" then
						expectedRev = g.revision
					end
					if type(g.actionDigest) == "string" and #g.actionDigest >= 8 then
						intent.actionDigest = g.actionDigest
					end
					break
				end
			end
			local note = type(state.gateNotes) == "table" and state.gateNotes[intent.gateId] or nil
			if expectedRev ~= nil then
				intent.expectedRevision = expectedRev
			end
			if note ~= nil then
				intent.note = note
			end

			applyReducerToState(state, {
				type = "gate_resolved_locally",
				gateId = intent.gateId,
				choice = intent.choice,
			})
			renderNow(inst)

			local method, params = buildRpcForIntent(intent, store.rpcSeq, nowFn())
			if not method then
				return
			end
			bridgeRequest(method, params, function(result, err)
				if inst.closed or store.closed then
					return
				end
				local pending = shallowCopy(state.pendingGateIds)
				pending[tostring(intent.gateId)] = nil
				state.pendingGateIds = pending

				if err then
					for _, g in state.gates or {} do
						if type(g) == "table" and tostring(g.id) == tostring(intent.gateId) then
							g.pending = false
						end
					end
					state.lastError = tostring(err.message or "gate resolve failed")
					if err.code == "BRIDGE_UNAVAILABLE" or err.code == "BRIDGE_EXIT" then
						state.offline = true
						state.bridgeConnected = false
					end
					safeToast(inst, "error", "Gate resolve failed", state.lastError)
					scheduleRender(inst)
					return
				end

				for _, g in state.gates or {} do
					if type(g) == "table" and tostring(g.id) == tostring(intent.gateId) then
						g.pending = false
						if type(result) == "table" and result.status then
							g.status = result.status
						end
					end
				end
				state.lastError = nil
				scheduleRender(inst)
				store:requestSnapshot(state, nil)
			end)
			return
		end

		local method, params = buildRpcForIntent(intent, store.rpcSeq + 1, nowFn())
		if method then
			store.rpcSeq = store.rpcSeq + 1
			bridgeRequest(method, params, function(_r, err)
				if err and inst and not inst.closed then
					state.lastError = tostring(err.message or "request failed")
					scheduleRender(inst)
				end
			end)
		end
	end

	function store:unmountBlock(state, _cx)
		local inst = store.byState[state]
		if not inst then
			return
		end
		store.byState[state] = nil
		if inst.closed then
			return
		end
		inst.closed = true
		if inst.renderTimer ~= nil then
			cancelTimer(inst.renderTimer)
			inst.renderTimer = nil
		end
		for channel in inst.channels do
			releaseChannel(channel)
			inst.channels[channel] = nil
		end
		inst.lastActiveTab = state.activeTab or state.selectedTab
		inst.lastSelectedTaskId = state.selectedTaskId
		if store.instances[inst.key] == inst then
			store.instances[inst.key] = nil
		end
	end

	function store:getInstance(state)
		return store.byState[state]
	end

	function store:closeAll()
		local states = {}
		for st in store.byState do
			table.insert(states, st)
		end
		for _, st in states do
			store:unmountBlock(st, nil)
		end
		store.closed = true
	end

	return store
end

return M
