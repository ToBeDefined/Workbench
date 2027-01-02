--!nonstrict
-- Host-side block store facade for Mission Control.
-- Composes cohesive domain store slices under ./store/ while preserving the exact
-- backwards-compatible store contract for host.luau and unit specs.

local helpers = require("./store/helpers")
local channelSliceMod = require("./store/channel-slice")
local taskSliceMod = require("./store/task-slice")
local gateSliceMod = require("./store/gate-slice")
local evidenceSliceMod = require("./store/evidence-slice")
local capabilitiesSliceMod = require("./store/capabilities-slice")

local M = {}

local DEFAULT_THROTTLE_MS = 50
local DEFAULT_REQUEST_TIMEOUT_MS = 10_000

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
	local getenvFn = o.getenv or function(name)
		if tern ~= nil and type(tern.getenv) == "function" then
			return tern.getenv(name)
		end
		return nil
	end
	local processRunFn = o.processRun
		or (type(o.process) == "table" and type(o.process.run) == "function" and o.process.run)
		or function(argv, runOpts, cb)
			return tern.process.run(argv, runOpts, cb)
		end

	local store = {
		bridge = o.bridge,
		instances = {},
		byState = {},
		channelRefs = {},
		channelSubscribed = {},
		channelParams = {},
		channelFilter = {},
		rpcSeq = 0,
		bridgeConnected = false,
		closed = false,
		capabilities = {},
		availableDrivers = {},
		capabilitiesLoaded = false,
		capabilityManifest = nil,
		capabilitiesError = nil,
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

	local function scheduleStateRender(state, inst)
		local targetInst = inst or store.byState[state]
		if targetInst and not targetInst.closed then
			scheduleRender(targetInst)
		end
	end

	local function applyReducerToState(state, action)
		if type(applyEventFn) ~= "function" then
			return
		end
		local nextVm = applyEventFn(helpers.shallowCopy(state), action)
		if type(nextVm) == "table" then
			helpers.copyModelFields(state, nextVm)
		end
	end

	local ctx = {
		store = store,
		requestTimeoutMs = requestTimeoutMs,
		snapshotMethod = o.snapshotMethod,
		snapshotParams = o.snapshotParams,
		buildRouteUrl = o.buildRouteUrl,
		applyEventFn = applyEventFn,
		nowFn = nowFn,
		getenv = getenvFn,
		processRun = processRunFn,
		safeToast = safeToast,
		renderNow = renderNow,
		scheduleRender = scheduleRender,
		scheduleStateRender = scheduleStateRender,
		applyReducerToState = applyReducerToState,
	}

	local channelSlice = channelSliceMod.create(ctx)
	ctx.bridgeRequest = channelSlice.bridgeRequest

	local evidenceSlice = evidenceSliceMod.create(ctx)
	ctx.refreshEvidenceData = evidenceSlice.refreshEvidenceData

	local capabilitiesSlice = capabilitiesSliceMod.create(ctx)
	ctx.refreshCapabilities = capabilitiesSlice.refreshCapabilities

	local taskSlice = taskSliceMod.create(ctx)
	ctx.onReconnectRefresh = function(st, inst)
		taskSlice.refreshOverviewAggregate(st, inst, true)
		capabilitiesSlice.refreshCapabilities(st, inst, true)
	end

	local gateSlice = gateSliceMod.create(ctx)

	function store:requestSnapshot(state, cb)
		channelSlice.requestSnapshot(state, cb)
	end

	function store:refreshCapabilities(state, force)
		capabilitiesSlice.refreshCapabilities(state, store.byState[state], force ~= false)
	end

	function store:refreshOverviewAggregate(state, force)
		taskSlice.refreshOverviewAggregate(state, store.byState[state], force == true)
	end

	function store:refreshMissionLedger(state, force)
		taskSlice.refreshMissionLedger(state, store.byState[state], force == true)
	end

	function store:refreshEvidenceData(state, force)
		evidenceSlice.refreshEvidenceData(state, store.byState[state], force == true)
	end

	function store:initBlock(state, cx, args, saved)
		args = type(args) == "table" and args or {}
		local paneId = cx and cx.pane
		local instKey = (paneId ~= nil) and ("pane-" .. tostring(paneId)) or ("anon-" .. tostring(state))

		local existing = store.instances[instKey]
		if existing and not existing.closed then
			local priorModel = helpers.shallowCopy(existing.state)
			store.byState[existing.state] = nil
			store.byState[state] = existing
			existing.state = state
			existing.cx = cx
			existing.closed = false

			helpers.copyModelFields(state, priorModel)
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

			capabilitiesSlice.syncToState(state)
			store:requestSnapshot(state, nil)
			capabilitiesSlice.refreshCapabilities(state, existing, not store.capabilitiesLoaded)
			if state.selectedTaskId ~= nil then
				taskSlice.refreshMissionLedger(state, existing, true)
			end
			if state.activeTab == "evidence" then
				evidenceSlice.refreshEvidenceData(state, existing, true)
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

		local existingOpenInst = nil
		for _, other in store.instances do
			if not other.closed then
				existingOpenInst = other
				break
			end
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

		if existingOpenInst ~= nil and type(existingOpenInst.state) == "table" then
			if type(state.attentionItems) ~= "table" or #state.attentionItems == 0 then
				if type(existingOpenInst.state.attentionItems) == "table" and #existingOpenInst.state.attentionItems > 0 then
					state.attentionItems = existingOpenInst.state.attentionItems
				end
			end
			if type(state.overviewMissions) ~= "table" or #state.overviewMissions == 0 then
				if type(existingOpenInst.state.overviewMissions) == "table" and #existingOpenInst.state.overviewMissions > 0 then
					state.overviewMissions = existingOpenInst.state.overviewMissions
				end
			end
		end

		local forceCaps = (existingOpenInst == nil) and (store.capabilitiesLoaded ~= true)
		local forceOverview = existingOpenInst == nil

		capabilitiesSlice.syncToState(state)
		channelSlice.initScopeChannels(inst, state, saved)
		store:requestSnapshot(state, nil)
		capabilitiesSlice.refreshCapabilities(state, existingOpenInst or inst, forceCaps)
		taskSlice.refreshOverviewAggregate(state, existingOpenInst or inst, forceOverview)
		if state.selectedTaskId ~= nil then
			taskSlice.refreshMissionLedger(state, inst, true)
		end
		if state.activeTab == "pool" then
			taskSlice.refreshResourcesData(state, inst)
		elseif state.activeTab == "evidence" then
			evidenceSlice.refreshEvidenceData(state, inst, true)
		end
		return state
	end

	function store:setBridgeConnected(connected, info)
		channelSlice.setBridgeConnected(connected, info)
	end

	function store:handlePush(channel, data)
		channelSlice.handlePush(channel, data)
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

		if taskSlice.handleIntent(state, inst, intent, cx) then
			return
		end
		if gateSlice.handleIntent(state, inst, intent) then
			return
		end
		if evidenceSlice.handleIntent(state, inst, intent) then
			return
		end

		local method, params = helpers.buildRpcForIntent(intent, store.rpcSeq + 1, nowFn())
		if method then
			store.rpcSeq = store.rpcSeq + 1
			channelSlice.bridgeRequest(method, params, function(_r, err)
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
			channelSlice.releaseChannel(channel)
			inst.channels[channel] = nil
		end
		inst.lastActiveTab = state.activeTab or state.selectedTab
		inst.lastSelectedTaskId = state.selectedTaskId
		if store.instances[inst.key] == inst then
			store.instances[inst.key] = nil
		end
		if type(taskSlice.clearInstance) == "function" then
			taskSlice.clearInstance(inst)
		end
		if type(evidenceSlice.clearInstance) == "function" then
			evidenceSlice.clearInstance(inst)
		end
		if type(capabilitiesSlice.clearInstance) == "function" then
			capabilitiesSlice.clearInstance(inst)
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
