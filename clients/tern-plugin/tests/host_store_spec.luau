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

-- Declarative tree reconciler (shared.beginTree / shared.applyTree) regression coverage.
do
	local gatesView = require("../views/gates")
	local fake = shared.createFakeUi()
	local deps = { shared = shared }
	local prev = nil

	local function renderGates(gatesList)
		local rec, ctx = shared.beginTree()
		local model = {
			activeTab = "gates",
			selectedTab = "gates",
			gates = gatesList,
			bridgeConnected = true,
			nativeLeaves = {},
			loading = false,
			summary = "s",
		}
		truthy(shared.isBlockModel(model), "block model recognized")
		truthy(not shared.isStatusbarModel(model), "block model is not statusbar model")
		gatesView.render(rec, model, deps)
		prev = shared.applyTree(fake.ui, prev, ctx)
	end

	renderGates({})
	truthy(fake.nodes["gt-empty"] ~= nil and not fake.nodes["gt-empty"].removed, "empty placeholder mounted initially")
	truthy(fake.nodes["wb-test-root"] == nil, "unrelated key absent")

	renderGates({ { id = "g1", status = "open", title = "Gate one", summary = "Approve?", riskClass = "A2", recommended = "approve" } })
	eq(fake.nodes["gt-empty"].removed, true, "empty placeholder removed once gates arrive")
	truthy(fake.nodes["gate-row-g1"] ~= nil and not fake.nodes["gate-row-g1"].removed, "gate row mounted")
	truthy(fake.nodes["gate:g1-approve"] ~= nil and not fake.nodes["gate:g1-approve"].removed, "approve button mounted")

	-- Re-render identical frame must not re-create existing nodes via ui.el.
	local dupBefore = fake.duplicateEl
	renderGates({ { id = "g1", status = "open", title = "Gate one", summary = "Approve?", riskClass = "A2", recommended = "approve" } })
	eq(fake.duplicateEl, dupBefore, "steady-state update does not duplicate ui.el")

	renderGates({ { id = "g1", status = "resolved", resolution = { choice = "approve" }, title = "Gate one", summary = "Approve?" } })
	eq(fake.nodes["gate:g1-approve"].removed, true, "approve button removed after gate resolved")
	eq(fake.nodes["wb-mission-root"] == nil, true, "gate view alone does not emit chrome root")

	-- Switching away removes stale tab subtree root children.
	local rec2, ctx2 = shared.beginTree()
	overview.render(rec2, { activeTab = "overview", tasks = {}, bridgeConnected = true }, deps)
	prev = shared.applyTree(fake.ui, prev, ctx2)
	eq(fake.nodes["gate-row-g1"].removed, true, "stale gate row removed after switching to overview")
	truthy(fake.nodes["ov-root"] ~= nil and not fake.nodes["ov-root"].removed, "overview root active")
	fake.ui.assertUniqueKeys()

	truthy(shared.isStatusbarModel({ text = "WB 1 active", pendingGateCount = 0 }), "statusbar model detected")
end

-- Launch composer intents and host-store launch_submit integration (pure in-memory).
do
	local launchView = require("../views/launch")
	local dGoal = vm.decodeIntent("launch-goal", "input", "修复登录页崩溃")
	eq(dGoal.kind, "launch_field", "launch-goal maps to launch_field")
	eq(dGoal.field, "goal", "launch-goal field name")
	eq(dGoal.value, "修复登录页崩溃", "launch-goal preserves unicode text")
	eq(vm.decodeIntent("launch-iso:in-place", "click", "").value, "in-place", "launch-iso whitelist accepts in-place")
	eq(vm.decodeIntent("launch-mode:session", "click", "").value, "session", "launch-mode accepts session")
	eq(vm.decodeIntent("launch-submit", "click", "").kind, "launch_submit", "launch-submit click maps to launch_submit")
	eq(vm.decodeIntent("task-chat:task_9", "click", "").taskId, "task_9", "task-chat extracts taskId")
	eq(vm.decodeIntent("launch-iso:evil", "click", ""), nil, "launch-iso rejects unknown isolation mode")

	local rec, ctx = shared.beginTree()
	launchView.render(rec, { launchForm = { goal = "G1", mode = "workflow", isolationMode = "auto", autonomyProfile = "A2" }, launchBusy = false }, { shared = shared })
	truthy(ctx.nodes["ln-root"] ~= nil, "launch view root exists")
	eq(ctx.nodes["launch-goal"].attrs.value, "G1", "launch goal input value bound from model")
	truthy(ctx.nodes["launch-submit"] ~= nil, "launch submit button rendered")

	local timers = makeFakeTimers()
	local mb = makeMockBridge()
	mb.responder = function(method, params, cb)
		if method == "workbench.launch" then
			cb({ taskId = "task_l_1", mode = params.mode, threadId = "thr_l_1", status = "running", reused = false }, nil)
			return true
		end
		if method == "context.events" then
			cb({ events = { { type = "message_completed", payload = { text = "done-step" } } } }, nil)
			return true
		end
		return false
	end
	local st = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers.setTimer,
		cancelTimer = timers.cancelTimer,
		now = function() return timers.now end,
		bridge = mb,
	})
	st.bridge = mb
	local mcx = { render = function() end, toast = function() end }
	local lstate = {
		activeTab = "launch", selectedTab = "launch", selectedTaskId = nil,
		tasks = {}, gates = {}, gateNotes = {}, pendingGateIds = {}, lastSeq = 0, snapshotVersion = 0,
		launchForm = { goal = "  测试发起目标  ", cwd = "/tmp/proj", mode = "session", driverKind = "omp-rpc", isolationMode = "worktree", autonomyProfile = "A2" },
		launchBusy = false,
	}
	st:initBlock(lstate, mcx, {}, nil)
	st:event(lstate, { key = "launch-submit", ev = "click", value = "" }, mcx)
	eq(mb.methodCounts["workbench.launch"], 1, "launch_submit issued workbench.launch once")
	local foundReq = nil
	for _, c in mb.calls do if c.method == "workbench.launch" then foundReq = c.params end end
	eq(foundReq.goal, "测试发起目标", "launch goal trimmed before RPC")
	eq(foundReq.mode, "session", "launch mode forwarded to RPC")
	eq(foundReq.cwd, "/tmp/proj", "launch cwd forwarded to RPC")
	truthy(lstate.launchResult ~= nil and lstate.launchResult.taskId == "task_l_1", "launchResult stored from RPC response")
	eq(lstate.activeTab, "detail", "successful launch navigates to detail tab")
	eq(lstate.launchBusy, false, "launchBusy cleared after completion")
	truthy(lstate.taskActivity ~= nil and #lstate.taskActivity.events == 1, "taskActivity events loaded for launched thread")
	eq(lstate.taskActivity.events[1].text, "done-step", "activity event summarized")
	st:unmountBlock(lstate, mcx)
end


-- actionDigest is forwarded when resolving kernel/acceptance gates that carry a digest.
do
	local timers2 = makeFakeTimers()
	local mb2 = makeMockBridge()
	local st2 = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers2.setTimer,
		cancelTimer = timers2.cancelTimer,
		now = function() return timers2.now end,
		bridge = mb2,
	})
	st2.bridge = mb2
	local mcx2 = { render = function() end, toast = function() end }
	local gs = {
		activeTab = "gates", selectedTab = "gates", selectedTaskId = nil,
		tasks = {}, gateNotes = {}, pendingGateIds = {}, lastSeq = 0, snapshotVersion = 0,
		gates = { { id = "gd1", status = "open", title = "Confirm action", revision = 3, actionDigest = "abcdef1234567890", choices = { "Approve" } } },
	}
	st2:initBlock(gs, mcx2, {}, nil)
	st2:event(gs, { key = "gate:gd1", ev = "resolve", value = "Approve" }, mcx2)
	local resolveParams = nil
	for _, c in mb2.calls do if c.method == "gate.resolve" then resolveParams = c.params end end
	truthy(resolveParams ~= nil, "gate resolve RPC sent")
	eq(resolveParams.actionDigest, "abcdef1234567890", "actionDigest forwarded on gate.resolve")
	st2:unmountBlock(gs, mcx2)
end

return { ok = true }
