--!nonstrict
-- Unit spec for host-store lifecycle, throttling, offline banner and RPC error handling.
-- Run via: node clients/tern-plugin/scripts/verify.mjs --unit tests/host_store_spec.luau

local hostStore = require("../src/host-store")
local vm = require("../src/view-model")
local shared = require("../views/shared")
local overview = require("../views/overview")

local function eq(a, b, msg)
	if a ~= b then
		error("HOST_STORE_EQ [" .. tostring(msg) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local function truthy(v, msg)
	if not v then
		error("HOST_STORE_TRUTHY [" .. tostring(msg) .. "] got falsy", 2)
	end
end

local function makeFakeTimers()
	local t = {
		now = 0,
		items = {},
	}
	function t.setTimer(ms, fn)
		local handle = { at = t.now + ms, fn = fn, cancelled = false, done = false }
		table.insert(t.items, handle)
		return handle
	end
	function t.cancelTimer(h)
		if h then
			h.cancelled = true
		end
	end
	function t.advance(ms)
		local target = t.now + ms
		while true do
			local best = nil
			for _, item in t.items do
				if not item.cancelled and not item.done and item.at <= target then
					if best == nil or item.at < best.at then
						best = item
					end
				end
			end
			if best == nil then
				break
			end
			best.done = true
			t.now = math.max(t.now, best.at)
			best.fn()
		end
		t.now = target
	end
	return t
end

local function makeMockBridge()
	local b = {
		calls = {},
		methodCounts = {},
		responder = nil,
	}
	function b:request(method, params, cb, _timeoutMs)
		table.insert(self.calls, { method = method, params = params })
		self.methodCounts[method] = (self.methodCounts[method] or 0) + 1
		if self.responder then
			local custom = self.responder(method, params, cb)
			if custom == true then
				return
			end
		end
		if method == "task.list" then
			cb({ tasks = { { id = "t1", title = "Task one", status = "running" } } }, nil)
		elseif method == "gate.resolve" then
			local p = params or {}
			cb({ gateId = p.gateId, status = "resolved" }, nil)
		else
			cb({ ok = true, subscribed = true }, nil)
		end
	end
	return b
end

local function makeCx(pane)
	return {
		pane = pane,
		renderCalls = 0,
		toasts = {},
		render = function(self)
			self.renderCalls += 1
		end,
		toast = function(self, level, title, sub)
			table.insert(self.toasts, { level = level, title = title, sub = sub })
		end,
	}
end

local function freshState()
	return {
		activeTab = "overview",
		selectedTab = "overview",
		selectedTaskId = nil,
		lastSeq = 0,
		viewMode = "default",
		snapshotVersion = 0,
		tasks = {},
		gates = { { id = "g1", status = "open", question = "Ship?", revision = 2 } },
		plan = {},
		timeline = {},
		evidence = {},
		failures = {},
		cost = {},
		treeHash = "",
		treeHashStatus = "",
		mobile = { ios = {}, android = {} },
		filter = "",
		offline = false,
		bridgeConnected = true,
		pendingGateIds = {},
		gateNotes = {},
		loading = true,
	}
end

-- 1. Reload via init(saved) preserves selected tab & task and does NOT duplicate subscriptions.
do
	local timers = makeFakeTimers()
	local bridge = makeMockBridge()
	local store = hostStore.create({
		bridge = bridge,
		setTimer = timers.setTimer,
		cancelTimer = timers.cancelTimer,
		now = function() return timers.now end,
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		throttleMs = 50,
	})
	local cx1 = makeCx(501)
	local s1 = store:initBlock(freshState(), cx1, { "t7" }, nil)
	eq(s1.selectedTaskId, "t7", "args[1] seeds initial task selection")

	store:event(s1, { key = "tab", ev = "change", value = "gates" }, cx1)
	eq(s1.selectedTab, "gates", "tab event updates selectedTab")
	local saved = {
		selectedTab = s1.selectedTab,
		selectedTaskId = s1.selectedTaskId,
		lastSeq = s1.lastSeq,
		viewMode = "compact",
	}
	timers.advance(50)

	local subscribeCallsBefore = bridge.methodCounts["bridge.subscribe"] or 0
	local s2 = store:initBlock(freshState(), makeCx(501), {}, saved)
	eq(s2.selectedTab, "gates", "reload preserved selectedTab from saved")
	eq(s2.activeTab, "gates", "reload preserved activeTab")
	eq(s2.selectedTaskId, "t7", "reload preserved selectedTaskId")
	eq(s2.viewMode, "compact", "reload preserved viewMode")
	eq(bridge.methodCounts["bridge.subscribe"], subscribeCallsBefore, "reload did not send duplicate bridge.subscribe")

	-- Direct re-init without unmount on the same pane also rebinds instead of duplicating.
	local s3 = store:initBlock(freshState(), makeCx(501), {}, saved)
	eq(bridge.methodCounts["bridge.subscribe"], subscribeCallsBefore, "in-place rebind still zero duplicate subscribe")
	eq(s3.selectedTab, "gates", "rebound state keeps tab")

	-- Unmount cleans up subscriptions when last block closes.
	local unsubBefore = bridge.methodCounts["bridge.unsubscribe"] or 0
	store:unmountBlock(s3, cx1)
	truthy((bridge.methodCounts["bridge.unsubscribe"] or 0) > unsubBefore, "last unmount releases bridge channel subscription")
	eq(store:getInstance(s3), nil, "unmounted instance removed from store")
end

-- 2. High-frequency deltas within 100ms trigger only a bounded number of renders.
do
	local timers = makeFakeTimers()
	local bridge = makeMockBridge()
	local store = hostStore.create({
		bridge = bridge,
		setTimer = timers.setTimer,
		cancelTimer = timers.cancelTimer,
		now = function() return timers.now end,
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		throttleMs = 50,
	})
	local cx = makeCx(601)
	local state = store:initBlock(freshState(), cx, {}, nil)
	timers.advance(50)
	cx.renderCalls = 0

	for i = 1, 500 do
		store:handlePush("mission", {
			seq = i,
			type = "task.upsert",
			task = { id = "t-batch-" .. tostring(i), title = "delta " .. tostring(i), status = "running" },
		})
	end
	eq(cx.renderCalls, 0, "no synchronous render storm before throttle window fires")

	timers.advance(50)
	eq(cx.renderCalls, 1, "500 deltas coalesced into exactly 1 render in first 50ms batch")

	for i = 501, 1000 do
		store:handlePush("mission", {
			seq = i,
			type = "task.upsert",
			task = { id = "t-batch-" .. tostring(i), title = "delta " .. tostring(i), status = "running" },
		})
	end
	eq(cx.renderCalls, 1, "still 1 render just before next 50ms boundary")
	timers.advance(50)
	eq(cx.renderCalls, 2, "at most 2 renders across 100ms window")
	truthy(state.lastSeq >= 1000, "cursor lastSeq advanced to latest delivered seq")
	store:unmountBlock(state, cx)
end

-- 3. Core disconnect renders offline banner without Lua error; RPC failure rolls back optimistic state.
do
	local timers = makeFakeTimers()
	local bridge = makeMockBridge()
	local store = hostStore.create({
		bridge = bridge,
		setTimer = timers.setTimer,
		cancelTimer = timers.cancelTimer,
		now = function() return timers.now end,
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		throttleMs = 50,
	})
	local cx = makeCx(701)
	local state = store:initBlock(freshState(), cx, {}, nil)
	timers.advance(50)

	local okDisconnect = pcall(function()
		store:setBridgeConnected(false)
	end)
	truthy(okDisconnect, "bridge disconnect handling raises no Lua error")
	eq(state.offline, true, "offline flag set on disconnect")
	eq(state.bridgeConnected, false, "bridgeConnected false on disconnect")

	local modelOffline = {
		activeTab = state.activeTab,
		tasks = state.tasks,
		gates = state.gates,
		offline = state.offline,
		bridgeConnected = state.bridgeConnected,
	}
	local rec = shared.createFakeUi()
	overview.render(rec.ui, modelOffline, { shared = shared })
	truthy(rec.nodes["ov-offline"] ~= nil, "offline banner rendered in ui view on Core disconnect")
	rec.ui.assertUniqueKeys()

	-- Gate resolve failure rolls back pending even on a bare cx without toast method.
	local bareCx = { pane = 702 }
	local inst = store:getInstance(state)
	inst.cx = bareCx
	state.offline = false
	state.bridgeConnected = true
	store:setBridgeConnected(true)
	bridge.responder = function(method, _params, cb)
		if method == "gate.resolve" then
			cb(nil, { message = "gate already resolved by someone else", code = "GATE_ALREADY_RESOLVED" })
			return true
		end
		return false
	end

	local okResolve = pcall(function()
		store:event(state, { key = "gate:g1", ev = "resolve", value = "approve" }, bareCx)
	end)
	truthy(okResolve, "failed gate.resolve RPC never throws Lua error")
	eq(state.pendingGateIds.g1, nil, "optimistic pending cleared after failure")
	eq(state.gates[1].pending, false, "gate pending flag rolled back")
	eq(state.lastError, "gate already resolved by someone else", "error message surfaced on state")

	-- Success path sends strict-schema gate.resolve params and clears pending.
	local capturedParams = nil
	bridge.responder = function(method, params, cb)
		if method == "gate.resolve" then
			capturedParams = params
			cb({ gateId = params.gateId, status = "resolved" }, nil)
			return true
		end
		return false
	end
	store:event(state, { key = "gate:g1", ev = "resolve", value = "approve" }, bareCx)
	truthy(capturedParams ~= nil, "gate.resolve RPC issued")
	eq(capturedParams.gateId, "g1", "gate.resolve gateId param")
	eq(capturedParams.choice, "approve", "gate.resolve choice param")
	eq(capturedParams.expectedRevision, 2, "gate.resolve expectedRevision forwarded")
	eq(capturedParams.note, nil, "empty note omitted from strict params")
	truthy(type(capturedParams.idempotencyKey) == "string" and #capturedParams.idempotencyKey >= 1, "idempotencyKey present")
	eq(state.pendingGateIds.g1, nil, "pending cleared after successful resolve")

	-- Model fields are JSON serializable in Tern host VM.
	local modelSample = {
		activeTab = state.activeTab,
		selectedTab = state.selectedTab,
		selectedTaskId = state.selectedTaskId or "t1",
		lastSeq = state.lastSeq,
		viewMode = state.viewMode,
		tasks = state.tasks,
		gates = state.gates,
		plan = state.plan,
		timeline = state.timeline,
		evidence = state.evidence,
		failures = state.failures,
		cost = state.cost,
		treeHash = state.treeHash,
		mobile = state.mobile,
		offline = state.offline,
		bridgeConnected = state.bridgeConnected,
		pendingGateIds = state.pendingGateIds,
		gateNotes = state.gateNotes,
		nativeLeaves = {},
	}
	local encoded = tern.json.encode(modelSample)
	truthy(type(encoded) == "string" and #encoded > 2, "model encodes to JSON")
	local decoded = tern.json.decode(encoded)
	truthy(type(decoded) == "table", "model JSON decodes back to table")

	store:unmountBlock(state, bareCx)
end

return { ok = true }
