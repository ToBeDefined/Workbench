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
	"missionLedger",
	"attentionItems",
	"overviewMissions",
	"resourcesData",
	"steerDraft",
	"steerMode",
	"steerNotice",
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
			idempotencyKey = "workstation-gate-" .. tostring(intent.gateId) .. "-" .. tostring(sequence) .. "-" .. tostring(math.floor(nowMs or 0)),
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
	local buildRouteUrl = o.buildRouteUrl
	local decodeIntent = o.decodeIntent
	local applyEventFn = o.applyEvent
	local nowFn = o.now or function()
		return tern.now()
	end
	local bridge = o.bridge
	local refreshOverviewAggregate, refreshMissionLedger, refreshResourcesData, refreshEvidenceData

	local store = {
		bridge = bridge,
		instances = {},
		byState = {},
		channelRefs = {},
		channelSubscribed = {},
		channelParams = {},
		channelFilter = {},
		rpcSeq = 0,
		bridgeConnected = false,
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
				if store.bridgeConnected == false or (err and (err.code == "BRIDGE_UNAVAILABLE" or err.code == "BRIDGE_EXIT" or err.code == "TIMEOUT" or err.code == "BRIDGE_DISCONNECTED")) then
					store.bridgeConnected = false
					state.offline = true
					state.bridgeConnected = false
					state.loading = false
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
			store.bridgeConnected = true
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
				tab = "detail"
			end
			if args[2] ~= nil and args[2] ~= "" then
				tab = tostring(args[2])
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
			if state.selectedTaskId ~= nil then
				refreshMissionLedger(state, existing, true)
			end
			if state.activeTab == "evidence" then
				refreshEvidenceData(state, existing, true)
			end
			return state
		end

		local tab = state.selectedTab or state.activeTab or (type(saved) == "table" and saved.selectedTab) or "overview"
		local selectedTaskId = state.selectedTaskId
		if selectedTaskId == nil and type(saved) == "table" then
			selectedTaskId = saved.selectedTaskId
		end
		if args[1] ~= nil and args[1] ~= "" and type(saved) ~= "table" then
			selectedTaskId = tostring(args[1])
			tab = "detail"
		end
		if args[2] ~= nil and args[2] ~= "" then
			tab = tostring(args[2])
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
		refreshOverviewAggregate(state, inst, true)
		if state.selectedTaskId ~= nil then
			refreshMissionLedger(state, inst, true)
		end
		if state.activeTab == "pool" then
			refreshResourcesData(state, inst)
		elseif state.activeTab == "evidence" then
			refreshEvidenceData(state, inst, true)
		end
		return state
	end

	function store:setBridgeConnected(connected, info)
		local wasConnected = store.bridgeConnected
		store.bridgeConnected = connected == true
		local infoErr = if type(info) == "table" and (info.error ~= nil or info.message ~= nil) then tostring(info.error or info.message) else nil
		for _, inst in store.instances do
			if not inst.closed then
				inst.state.bridgeConnected = store.bridgeConnected
				inst.state.offline = not store.bridgeConnected
				if connected then
					inst.state.lastError = nil
				else
					inst.state.loading = false
					if infoErr ~= nil and infoErr ~= "" then
						inst.state.lastError = infoErr
					end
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
					refreshOverviewAggregate(inst.state, inst, true)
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
					store.bridgeConnected = true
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
						store.bridgeConnected = true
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
		local ternExe = tern.getenv("WORKSTATION_TERN_BIN") or "/Applications/Tern.app/Contents/MacOS/tern"
		local agentId = tern.getenv("WORKSTATION_FACADE_AGENT_ID") or "workstation-omp"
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

	local lastOverviewFetchAt = -100000
	local lastLedgerFetchAt = -100000

	local function mergeActionDigestGates(state, newGates)
		if type(newGates) ~= "table" then
			return
		end
		local byId = {}
		local merged = {}
		for _, g in state.gates or {} do
			if type(g) == "table" then
				local id = tostring(g.id or g.gateId or "")
				if id ~= "" then
					byId[id] = true
					local copy = shallowCopy(g)
					for _, ng in newGates do
						if type(ng) == "table" and tostring(ng.id or ng.gateId or "") == id and type(ng.actionDigest) == "string" then
							copy.actionDigest = ng.actionDigest
						end
					end
					table.insert(merged, copy)
				else
					table.insert(merged, g)
				end
			end
		end
		for _, ng in newGates do
			if type(ng) == "table" then
				local id = tostring(ng.id or ng.gateId or "")
				if id ~= "" and not byId[id] then
					table.insert(merged, ng)
				end
			end
		end
		state.gates = merged
	end

	refreshOverviewAggregate = function(state, inst, force)
		local now = nowFn()
		if not force and now - lastOverviewFetchAt < 1500 then
			return
		end
		lastOverviewFetchAt = now
		bridgeRequest("workstation.overview", { limit = 100 }, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			if type(res.attention) == "table" and type(res.attention.items) == "table" then
				state.attentionItems = res.attention.items
				mergeActionDigestGates(state, state.attentionItems)
			end
			if type(res.missions) == "table" then
				state.overviewMissions = res.missions
			end
			for _, target in store.instances do
				if not target.closed then
					target.state.attentionItems = state.attentionItems
					target.state.overviewMissions = state.overviewMissions
					target.state.gates = state.gates
					scheduleRender(target)
				end
			end
		end)
	end

	refreshMissionLedger = function(state, inst, force)
		local tid = state.selectedTaskId
		if tid == nil or tostring(tid) == "" then
			return
		end
		local now = nowFn()
		if not force and now - lastLedgerFetchAt < 800 then
			return
		end
		lastLedgerFetchAt = now
		bridgeRequest("workstation.mission", { taskId = tostring(tid) }, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			state.missionLedger = res
			if type(res.openGates) == "table" then
				mergeActionDigestGates(state, res.openGates)
			end
			scheduleStateRender(state, inst)
		end)
	end

	refreshResourcesData = function(state, inst)
		bridgeRequest("workstation.resources", {}, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			state.resourcesData = res
			for _, target in store.instances do
				if not target.closed then
					target.state.resourcesData = res
					scheduleRender(target)
				end
			end
		end)
	end

	local lastEvidenceFetchAt = -100000
	local cachedMobileRuns = nil
	local cachedMobileDevices = nil

	local function buildEvidenceFromMobile(runs, devices)
		local ios = { status = "unverified", checks = {} }
		local android = { status = "unverified", checks = {} }
		local failures = {}
		local evidence = {}

		local iosHasRun = false
		local androidHasRun = false

		for i, run in runs or {} do
			if type(run) == "table" then
				local plat = tostring(run.platform or ""):lower()
				local runId = tostring(run.id or ("run-" .. tostring(i)))
				local status = tostring(run.status or (run.passed == true and "passed" or "failed"))
				local summary = tostring(run.summary or "")
				local platLabel = if plat == "ios" then "iOS" elseif plat == "android" then "Android" else tostring(run.platform or "Mobile")
				local steps = type(run.steps) == "table" and run.steps or {}

				local targetPlat = nil
				if plat == "ios" and not iosHasRun then
					iosHasRun = true
					targetPlat = ios
				elseif plat == "android" and not androidHasRun then
					androidHasRun = true
					targetPlat = android
				end
				if targetPlat ~= nil then
					targetPlat.status = status
					if summary ~= "" then
						targetPlat.summary = summary
					end
					if #steps > 0 then
						for sIdx, step in steps do
							if type(step) == "table" then
								table.insert(targetPlat.checks, {
									name = tostring(step.label or step.action or ("step-" .. tostring(sIdx))),
									status = tostring(step.status or "unknown"),
								})
							end
						end
					else
						table.insert(targetPlat.checks, {
							name = tostring(run.deviceId or platLabel),
							status = status,
						})
					end
				end

				local failedStatus = status:lower()
				if run.passed == false or failedStatus == "failed" or failedStatus == "error" or failedStatus == "infra_busy" then
					local failText = if summary ~= "" then ("[" .. platLabel .. "] " .. summary) else ("[" .. platLabel .. "] 验证失败（" .. status .. "）")
					table.insert(failures, { summary = failText, runId = runId, platform = plat })
				end
				for _, step in steps do
					if type(step) == "table" and tostring(step.status or ""):lower() == "failed" then
						local detail = tostring(step.detail or "")
						local label = tostring(step.label or step.action or "步骤")
						local msg = "[" .. platLabel .. "] " .. label .. (detail ~= "" and ("：" .. detail) or " 失败")
						table.insert(failures, { summary = msg, runId = runId, platform = plat })
					end
				end

				local seenShots = {}
				local shotIdx = 0
				local function addShot(shotPath, stepLabel)
					if type(shotPath) ~= "string" or shotPath == "" or seenShots[shotPath] then
						return
					end
					seenShots[shotPath] = true
					shotIdx += 1
					table.insert(evidence, {
						id = runId .. "-shot-" .. tostring(shotIdx),
						artifactId = shotPath,
						path = shotPath,
						kind = "screenshot",
						label = "[" .. platLabel .. "] " .. (stepLabel ~= nil and stepLabel ~= "" and stepLabel or ("截图 #" .. tostring(shotIdx))),
						status = status,
						summary = shotPath,
						runId = runId,
						taskId = run.taskId,
					})
				end

				if type(run.screenshots) == "table" then
					for _, sp in run.screenshots do
						addShot(sp, nil)
					end
				end
				for _, step in steps do
					if type(step) == "table" and type(step.screenshotPath) == "string" and step.screenshotPath ~= "" then
						addShot(step.screenshotPath, tostring(step.label or step.action or ""))
					end
				end

				table.insert(evidence, {
					id = runId,
					artifactId = runId,
					kind = "mobile_run",
					label = "[" .. platLabel .. "] " .. tostring(run.deviceId or "验证运行"),
					status = status,
					summary = summary ~= "" and summary or ("共 " .. tostring(#steps) .. " 个步骤"),
					runId = runId,
					taskId = run.taskId,
				})
			end
		end

		for _, dev in devices or {} do
			if type(dev) == "table" then
				local plat = tostring(dev.platform or ""):lower()
				local devName = tostring(dev.name or dev.id or "device")
				local devState = tostring(dev.state or "unknown")
				if plat == "ios" and not iosHasRun then
					table.insert(ios.checks, { name = devName, status = devState })
				elseif plat == "android" and not androidHasRun then
					table.insert(android.checks, { name = devName, status = devState })
				end
			end
		end

		return { ios = ios, android = android }, failures, evidence
	end

	local function applyMobileEvidenceToInstances(state)
		local mobileObj, failures, evidence = buildEvidenceFromMobile(cachedMobileRuns, cachedMobileDevices)
		state.mobile = mobileObj
		state.failures = failures
		state.evidence = evidence
		for _, target in store.instances do
			if not target.closed then
				target.state.mobile = mobileObj
				target.state.failures = failures
				target.state.evidence = evidence
				scheduleRender(target)
			end
		end
	end

	refreshEvidenceData = function(state, inst, force)
		local now = nowFn()
		if not force and now - lastEvidenceFetchAt < 1000 then
			return
		end
		lastEvidenceFetchAt = now

		bridgeRequest("mobile.runs", { limit = 20 }, function(res, err)
			if err ~= nil then
				state.lastError = "获取验证运行记录失败：" .. tostring(type(err) == "table" and (err.message or err.code) or err)
				scheduleStateRender(state, inst)
				return
			end
			if type(res) == "table" and type(res.runs) == "table" then
				cachedMobileRuns = res.runs
				state.lastError = nil
				applyMobileEvidenceToInstances(state)
			end
		end)

		bridgeRequest("mobile.devices", {}, function(res, _err)
			if type(res) == "table" and type(res.devices) == "table" then
				cachedMobileDevices = res.devices
				applyMobileEvidenceToInstances(state)
			end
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
			if intent.tab == "pool" then
				refreshResourcesData(state, inst)
			elseif intent.tab == "detail" then
				refreshMissionLedger(state, inst, true)
			elseif intent.tab == "evidence" then
				refreshEvidenceData(state, inst, true)
			elseif intent.tab == "attention" or intent.tab == "overview" then
				refreshOverviewAggregate(state, inst, true)
			end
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
			refreshMissionLedger(state, inst, true)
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
			local idem = "workstation-luau-" .. tostring(store.rpcSeq) .. "-" .. tostring(math.floor(nowFn()))
			local lmode = form.mode
			if lmode ~= "session" and lmode ~= "workflow" and lmode ~= "autonomy" then
				lmode = "autonomy"
			end
			local params = {
				goal = goal,
				title = string.sub(goal, 1, 60),
				mode = lmode,
				driverKind = (type(form.driverKind) == "string" and form.driverKind ~= "") and form.driverKind or "omp-rpc",
				isolationMode = type(form.isolationMode) == "string" and form.isolationMode or "auto",
				autonomyProfile = type(form.autonomyProfile) == "string" and form.autonomyProfile or "A2",
				idempotencyKey = idem,
			}
			if type(form.cwd) == "string" and form.cwd ~= "" then
				params.cwd = form.cwd
			end
			if type(form.verifyText) == "string" and form.verifyText ~= "" then
				local vcmds = {}
				for line in string.gmatch(form.verifyText, "[^\n;]+") do
					local t = line:gsub("^%s+", ""):gsub("%s+$", "")
					if t ~= "" then table.insert(vcmds, t) end
				end
				if #vcmds > 0 then
					params.verifyCommands = vcmds
				end
			end
			renderNow(inst)
			bridgeRequest("workstation.launch", params, function(res, err)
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
					refreshMissionLedger(state, inst, true)
				end
				refreshOverviewAggregate(state, inst, true)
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

		if intent.kind == "route_action" then
			if type(buildRouteUrl) == "function" then
				local p = {}
				local raw = type(intent.rawParams) == "table" and intent.rawParams or {}
				local idPart = raw.idPart and tostring(raw.idPart) or ""
				local subPart = raw.subPart and tostring(raw.subPart) or ""
				if intent.action == "switch_harness" then
					if idPart ~= "" then p.taskId = idPart end
					if subPart ~= "" then p.threadId = subPart end
				elseif intent.action == "open_chat" then
					if idPart ~= "" then p.taskId = idPart end
					if subPart ~= "" then p.threadId = subPart end
				else
					if idPart ~= "" then p.taskId = idPart end
					if subPart ~= "" then p.dir = subPart end
				end
				if state.selectedTaskId ~= nil and p.taskId == nil and intent.action ~= "switch_harness" and intent.action ~= "open_chat" then
					p.taskId = tostring(state.selectedTaskId)
				end
				local okUrl, routeUrl = pcall(buildRouteUrl, intent.action, p)
				if okUrl and type(routeUrl) == "string" and cx ~= nil and type(cx.open) == "function" then
					pcall(function()
						cx:open(routeUrl)
					end)
				end
			end
			return
		end

		if intent.kind == "steer_field" then
			state.steerDraft = intent.value
			scheduleRender(inst)
			return
		end

		if intent.kind == "steer_mode" then
			state.steerMode = intent.mode
			scheduleRender(inst)
			return
		end

		if intent.kind == "steer_send" then
			local draft = tostring(state.steerDraft or ""):gsub("^%s+", ""):gsub("%s+$", "")
			if draft == "" or state.selectedTaskId == nil then
				state.steerNotice = "请先输入插话内容或选择任务"
				scheduleRender(inst)
				return
			end
			local mode = state.steerMode or "auto"
			bridgeRequest("prompt.submit", { taskId = tostring(state.selectedTaskId), text = draft, mode = mode }, function(res, err)
				if err ~= nil then
					state.steerNotice = "插话失败：" .. tostring(type(err) == "table" and (err.message or err.code) or err)
				else
					state.steerDraft = ""
					local stTxt = type(res) == "table" and tostring(res.status or "accepted") or "accepted"
					state.steerNotice = "已送达 Core 插话仲裁（" .. stTxt .. "）"
					refreshMissionLedger(state, inst, true)
				end
				scheduleRender(inst)
			end)
			scheduleRender(inst)
			return
		end

		if intent.kind == "refresh_resources" then
			refreshResourcesData(state, inst)
			return
		end

		if intent.kind == "refresh_ledger" then
			refreshMissionLedger(state, inst, true)
			return
		end

		if intent.kind == "refresh_evidence" then
			refreshEvidenceData(state, inst, true)
			return
		end

		if intent.kind == "open_evidence_report" then
			local evId = tostring(intent.evidenceId or "")
			local found = nil
			for _, item in state.evidence or {} do
				if type(item) == "table" and tostring(item.id or item.artifactId or "") == evId then
					found = item
					break
				end
			end
			local path = type(found) == "table" and (found.reportPath or found.path or found.artifactPath or found.filePath) or nil
			local isPng = type(path) == "string" and string.match(path:lower(), "%.png$") ~= nil
			if isPng then
				bridgeRequest("mobile.artifact", { path = path }, function(res, err)
					if err ~= nil then
						local errMsg = tostring(type(err) == "table" and (err.message or err.code) or err)
						state.lastError = "读取截图产物失败：" .. errMsg
						safeToast(inst, "error", "无法打开截图产物", errMsg)
						scheduleStateRender(state, inst)
						return
					end
					local resolvedPath = tostring(type(res) == "table" and type(res.path) == "string" and res.path or path or "")
					local cxNow = inst.cx
					if cxNow ~= nil and type(cxNow.open) == "function" and string.sub(resolvedPath, 1, 1) == "/" and string.find(resolvedPath, "[%z\r\n]") == nil then
						pcall(function() cxNow:open(resolvedPath, "tab") end)
					end
					local sizeNote = type(res) == "table" and type(res.bytes) == "number" and (" (" .. tostring(res.bytes) .. " bytes)") or ""
					safeToast(inst, "info", "已打开截图产物", tostring(found.label or evId) .. sizeNote)
				end)
				return
			end
			if type(path) == "string" and string.sub(path, 1, 1) == "/" and string.find(path, "[%z\r\n]") == nil then
				local cxNow = inst.cx
				if cxNow ~= nil and type(cxNow.open) == "function" then
					pcall(function() cxNow:open(path, "tab") end)
					safeToast(inst, "info", "已打开验证报告", tostring(found.label or evId))
					return
				end
			end
			local msg = type(found) == "table" and tostring(found.summary or found.label or found.status or "已生成报告") or ("未找到证据记录 " .. evId)
			safeToast(inst, "info", "验证证据", msg)
			return
		end

		if intent.kind == "refresh" then
			store:requestSnapshot(state, nil)
			if state.activeTab == "evidence" then
				refreshEvidenceData(state, inst, true)
			elseif state.activeTab == "pool" then
				refreshResourcesData(state, inst)
			elseif state.activeTab == "detail" then
				refreshMissionLedger(state, inst, true)
			else
				refreshOverviewAggregate(state, inst, true)
			end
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
					local rawChoice = tostring(intent.choice or "")
					local choices = type(g.choices) == "table" and g.choices or {}
					local function optionIdOf(c)
						if type(c) == "table" then
							local v = c.id or c.optionId or c.value
							return v ~= nil and tostring(v) or nil
						end
						if type(c) == "string" then return c end
						return nil
					end
					local function isRejectOpt(id)
						local l = tostring(id or ""):lower()
						return string.find(l, "reject", 1, true) ~= nil or string.find(l, "deny", 1, true) ~= nil
					end
					local explicitMatch = false
					for _, c in choices do
						local cid = optionIdOf(c)
						if cid ~= nil and cid == rawChoice then
							intent.choice = cid
							explicitMatch = true
							break
						end
					end
					if not explicitMatch and (rawChoice == "approve" or rawChoice == "reject") then
						local picked = nil
						for _, c in choices do
							local cid = optionIdOf(c)
							if cid ~= nil then
								local rej = isRejectOpt(cid)
								if (rawChoice == "reject" and rej) or (rawChoice == "approve" and not rej) then
									picked = cid
									break
								end
							end
						end
						if picked ~= nil then
							intent.choice = picked
						elseif rawChoice == "approve" and type(g.recommended) == "string" and g.recommended ~= "" then
							intent.choice = g.recommended
						elseif rawChoice == "reject" then
							intent.choice = "reject_once"
						end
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
					if err.code == "BRIDGE_UNAVAILABLE" or err.code == "BRIDGE_EXIT" or err.code == "TIMEOUT" or err.code == "BRIDGE_DISCONNECTED" then
						store.bridgeConnected = false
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
