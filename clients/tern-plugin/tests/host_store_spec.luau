--!nonstrict
-- Unit spec for host-store lifecycle, throttling, offline banner and RPC error handling.
-- Run via: node clients/tern-plugin/scripts/verify.mjs --unit tests/host_store_spec.luau

local hostStore = require("../src/host-store")
local vm = require("../src/view-model")
local shared = require("../views/shared")
local fakeUi = require("./helpers/fake-ui")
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

local function jsonEncode(val)
	local t = type(val)
	if val == nil then
		return "null"
	end
	if t == "boolean" then
		return val and "true" or "false"
	end
	if t == "number" then
		return tostring(val)
	end
	if t == "string" then
		local s = val:gsub("\\", "\\\\"):gsub('"', '\\"'):gsub("\n", "\\n"):gsub("\r", "\\r"):gsub("\t", "\\t")
		return '"' .. s .. '"'
	end
	if t == "table" then
		local isArr = true
		local maxIdx = 0
		local count = 0
		for k in pairs(val) do
			count += 1
			if type(k) ~= "number" or k < 1 or math.floor(k) ~= k then
				isArr = false
				break
			end
			if k > maxIdx then
				maxIdx = k
			end
		end
		if isArr and count == maxIdx then
			local out = {}
			for i = 1, maxIdx do
				table.insert(out, jsonEncode(val[i]))
			end
			return "[" .. table.concat(out, ",") .. "]"
		end
		local out = {}
		for k, v in pairs(val) do
			if v ~= nil then
				table.insert(out, jsonEncode(tostring(k)) .. ":" .. jsonEncode(v))
			end
		end
		return "{" .. table.concat(out, ",") .. "}"
	end
	error("UNSERIALIZABLE_VALUE: " .. t, 2)
end

local function jsonDecode(str)
	local i = 1
	local n = #str
	local function skip()
		while i <= n and str:sub(i, i):match("%s") do
			i += 1
		end
	end
	local parseVal
	local function parseStr()
		i += 1
		local out = {}
		while i <= n do
			local c = str:sub(i, i)
			if c == '"' then
				i += 1
				return table.concat(out)
			end
			if c == "\\" then
				i += 1
				local esc = str:sub(i, i)
				if esc == "n" then
					table.insert(out, "\n")
				elseif esc == "r" then
					table.insert(out, "\r")
				elseif esc == "t" then
					table.insert(out, "\t")
				else
					table.insert(out, esc)
				end
			else
				table.insert(out, c)
			end
			i += 1
		end
		error("unterminated JSON string")
	end
	parseVal = function()
		skip()
		local c = str:sub(i, i)
		if c == '"' then
			return parseStr()
		elseif c == "{" then
			i += 1
			skip()
			local obj = {}
			if str:sub(i, i) == "}" then
				i += 1
				return obj
			end
			while i <= n do
				skip()
				local k = parseStr()
				skip()
				if str:sub(i, i) ~= ":" then
					error("expected ':' in JSON object")
				end
				i += 1
				obj[k] = parseVal()
				skip()
				local sep = str:sub(i, i)
				if sep == "}" then
					i += 1
					return obj
				end
				if sep ~= "," then
					error("expected ',' or '}' in JSON object")
				end
				i += 1
			end
			return obj
		elseif c == "[" then
			i += 1
			skip()
			local arr = {}
			if str:sub(i, i) == "]" then
				i += 1
				return arr
			end
			while i <= n do
				table.insert(arr, parseVal())
				skip()
				local sep = str:sub(i, i)
				if sep == "]" then
					i += 1
					return arr
				end
				if sep ~= "," then
					error("expected ',' or ']' in JSON array")
				end
				i += 1
			end
			return arr
		elseif str:sub(i, i + 3) == "true" then
			i += 4
			return true
		elseif str:sub(i, i + 4) == "false" then
			i += 5
			return false
		elseif str:sub(i, i + 3) == "null" then
			i += 4
			return nil
		else
			local numStr = str:match("^-?%d+%.?%d*[eE]?[+-]?%d*", i)
			if not numStr then
				error("invalid JSON token at " .. tostring(i))
			end
			i += #numStr
			return tonumber(numStr)
		end
	end
	return parseVal()
end

local fakeJson = { encode = jsonEncode, decode = jsonDecode }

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
	local rec = fakeUi.createFakeUi()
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
	local encoded = fakeJson.encode(modelSample)
	truthy(type(encoded) == "string" and #encoded > 2, "model encodes to JSON")
	local decoded = fakeJson.decode(encoded)
	truthy(type(decoded) == "table", "model JSON decodes back to table")

	store:unmountBlock(state, bareCx)
end

-- Declarative tree reconciler (shared.beginTree / shared.applyTree) regression coverage.
do
	local gatesView = require("../views/gates")
	local fake = fakeUi.createFakeUi()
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
	truthy(fake.nodes["workstation-test-root"] == nil, "unrelated key absent")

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
	eq(fake.nodes["workstation-mission-root"] == nil, true, "gate view alone does not emit chrome root")

	-- Switching away removes stale tab subtree root children.
	local rec2, ctx2 = shared.beginTree()
	overview.render(rec2, { activeTab = "overview", tasks = {}, bridgeConnected = true }, deps)
	prev = shared.applyTree(fake.ui, prev, ctx2)
	eq(fake.nodes["gate-row-g1"].removed, true, "stale gate row removed after switching to overview")
	truthy(fake.nodes["ov-root"] ~= nil and not fake.nodes["ov-root"].removed, "overview root active")
	fake.ui.assertUniqueKeys()

	truthy(shared.isStatusbarModel({ text = "WS 1 active", pendingGateCount = 0 }), "statusbar model detected")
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
		if method == "workstation.launch" then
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
	eq(mb.methodCounts["workstation.launch"], 1, "launch_submit issued workstation.launch once")
	local foundReq = nil
	for _, c in mb.calls do if c.method == "workstation.launch" then foundReq = c.params end end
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

-- Super-agent entry: autonomy launch mode, verifyCommands, route_action bridge and steer arbitration.
do
	local urlRoute = require("../src/url-route")
	local attentionView = require("../views/attention")
	local poolView = require("../views/pool")
	local detailView = require("../views/detail")

	local modeIntent = vm.decodeIntent("launch-mode:autonomy", "click", "")
	truthy(modeIntent ~= nil and modeIntent.kind == "launch_choice" and modeIntent.value == "autonomy", "launch-mode:autonomy decoded")

	local timers3 = makeFakeTimers()
	local mb3 = makeMockBridge()
	mb3.responder = function(method, params, cb)
		if method == "workstation.launch" then
			cb({ taskId = "task_auto_1", mode = params.mode, threadId = "thr_auto_1", status = "running" }, nil)
			return true
		end
		if method == "prompt.submit" then
			cb({ status = "queued", taskId = params.taskId }, nil)
			return true
		end
		if method == "workstation.overview" then
			cb({ attention = { items = { { id = "a1", kind = "gate", severity = "high", title = "允许 git push", gateId = "g1", actionDigest = "1234567890abcdef" } } }, missions = {} }, nil)
			return true
		end
		return false
	end

	local st3 = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers3.setTimer,
		cancelTimer = timers3.cancelTimer,
		now = function() return timers3.now end,
		bridge = mb3,
		buildRouteUrl = urlRoute.buildRouteUrl,
	})
	st3.bridge = mb3

	local openedUrls = {}
	local mcx3 = {
		render = function() end,
		toast = function() end,
		open = function(self, url) table.insert(openedUrls, url) end,
	}
	local s3 = {
		activeTab = "launch", selectedTab = "launch", selectedTaskId = "task_auto_1",
		tasks = {}, gates = {}, gateNotes = {}, pendingGateIds = {}, lastSeq = 0, snapshotVersion = 0,
		launchForm = {
			goal = "修复结算并发抵扣", cwd = "/tmp/p", mode = "autonomy",
			driverKind = "omp-rpc", isolationMode = "pool", autonomyProfile = "A2",
			verifyText = "npm test\n ./gradlew test ; ",
		},
		launchBusy = false,
	}
	st3:initBlock(s3, mcx3, {}, nil)
	st3:event(s3, { key = "launch-submit", ev = "click", value = "" }, mcx3)
	local launchParams3 = nil
	for _, c in mb3.calls do if c.method == "workstation.launch" then launchParams3 = c.params end end
	truthy(launchParams3 ~= nil, "autonomy workstation.launch sent")
	eq(launchParams3.mode, "autonomy", "autonomy mode forwarded")
	eq(#launchParams3.verifyCommands, 2, "verifyText split into 2 verifyCommands")
	eq(launchParams3.verifyCommands[2], "./gradlew test", "second verifyCommand trimmed")

	st3:event(s3, { key = "winact:open_split:task_auto_1:left", ev = "click", value = "" }, mcx3)
	eq(#openedUrls, 1, "route_action called cx:open once")
	truthy(string.sub(openedUrls[1], 1, #"tern-workstation:action/open_split") == "tern-workstation:action/open_split", "route_action URL uses tern-workstation action scheme")
	truthy(string.find(openedUrls[1], "taskId=task_auto_1", 1, true) ~= nil, "route_action URL encodes taskId")
	truthy(string.find(openedUrls[1], "dir=left", 1, true) ~= nil, "route_action URL encodes dir")

	st3:event(s3, { key = "steer-text", ev = "input", value = "先不要改公共接口，只在订单层做幂等" }, mcx3)
	st3:event(s3, { key = "steer-mode:steer", ev = "click", value = "" }, mcx3)
	st3:event(s3, { key = "steer-send", ev = "click", value = "" }, mcx3)
	local steerParams = nil
	for _, c in mb3.calls do if c.method == "prompt.submit" then steerParams = c.params end end
	truthy(steerParams ~= nil, "steer_send sent prompt.submit RPC")
	eq(steerParams.taskId, "task_auto_1", "steer taskId is selectedTaskId")
	eq(steerParams.mode, "steer", "steer mode forwarded")
	eq(s3.steerDraft, "", "steer draft cleared after send")
	truthy(string.find(s3.steerNotice, "插话", 1, true) ~= nil, "steerNotice set")

	s3.attentionItems = { { id = "a1", kind = "gate", severity = "critical", title = "批准推送", summary = "git push", gateId = "g1", taskId = "task_auto_1", actionDigest = "abcdef1234567890" } }
	s3.resourcesData = { poolSlots = { { id = "slot-1", state = "leased", path = "/Users/tbd/Git/FutuClient2" } }, devices = { { name = "iPhone 16 Pro", platform = "ios" } } }
	s3.missionLedger = {
		hypotheses = { { id = "h1", statement = "乐观锁可防重复扣减", status = "supported" }, { id = "h2", statement = "前端防抖足够", status = "rejected" } },
		decisions = { { title = "选择服务端原子扣减", rationale = "跨端一致" } },
		workUnits = { { id = "wu1", title = "服务端幂等修复", status = "running" } },
		verifications = { { verification = { status = "failed", treeHash = "abcdef1234567890" } } },
		bindings = { { threadId = "thr_auto_1" } },
		steerQueue = { queuedCount = 1, turnInFlight = true },
	}

	local function renderToTree(fn)
		local nodes = {}
		local ui = {
			el = function(key, parent, tag) nodes[key] = { tag = tag, parent = parent, classes = {}, attrs = {}, text = nil } end,
			classes = function(key, c) if nodes[key] then nodes[key].classesStr = c end end,
			attr = function(key, k, v) if nodes[key] then nodes[key].attrs[k] = v end end,
			text = function(key, t) if nodes[key] then nodes[key].text = t end end,
			bind = function(key, ev) end,
		}
		fn(ui)
		return nodes
	end
	local attNodes = renderToTree(function(ui) attentionView.render(ui, s3, { shared = shared }) end)
	truthy(attNodes["att-card-1"] ~= nil and attNodes["winact:open_warroom:task_auto_1"] ~= nil, "attention renders card with warroom action")
	local poolNodes = renderToTree(function(ui) poolView.render(ui, s3, { shared = shared }) end)
	truthy(poolNodes["pool-slot-1"] ~= nil and poolNodes["pool-dev-1"] ~= nil, "pool renders slots and devices")
	local detNodes = renderToTree(function(ui) detailView.render(ui, s3, { shared = shared }) end)
	truthy(detNodes["dt-hyp-1"] ~= nil and detNodes["detail-refresh-ledger"] ~= nil and detNodes["steer-send"] ~= nil, "detail renders hypothesis ledger and steer controls")
	st3:unmountBlock(s3, mcx3)
end


-- Gate approve/reject maps to real permission optionIds and carries digest + revision.
do
	local timers4 = makeFakeTimers()
	local mb4 = makeMockBridge()
	local st4 = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers4.setTimer,
		cancelTimer = timers4.cancelTimer,
		now = function() return timers4.now end,
		bridge = mb4,
	})
	st4.bridge = mb4
	local mcx4 = { render = function() end, toast = function() end }
	local gs4 = {
		activeTab = "attention", selectedTab = "attention", selectedTaskId = nil,
		tasks = {}, gateNotes = {}, pendingGateIds = {}, lastSeq = 0, snapshotVersion = 0,
		gates = { { id = "gp1", status = "open", title = "Push?", revision = 5, actionDigest = "digest_1234567890",
			choices = { { id = "allow_once", label = "允许一次" }, { id = "reject_once", label = "拒绝" } } } },
	}
	st4:initBlock(gs4, mcx4, {}, nil)
	st4:event(gs4, { key = "gate:gp1-approve", ev = "click", value = "" }, mcx4)
	local rp4 = nil
	for _, c in mb4.calls do if c.method == "gate.resolve" then rp4 = c.params end end
	truthy(rp4 ~= nil, "gate approve RPC sent")
	eq(rp4.choice, "allow_once", "approve mapped to real optionId allow_once")
	eq(rp4.actionDigest, "digest_1234567890", "gate digest included from state")
	eq(rp4.expectedRevision, 5, "expectedRevision included from state")
	st4:unmountBlock(gs4, mcx4)
end

-- Evidence tab: select_tab & refresh invoke mobile.runs + mobile.devices, map state, and wire mobile.artifact.
do
	local evidenceView = require("../views/evidence")
	local timers5 = makeFakeTimers()
	local mb5 = makeMockBridge()
	mb5.responder = function(method, params, cb)
		if method == "mobile.runs" then
			cb({
				runs = {
					{
						id = "mvr_ios_1",
						taskId = "task_1",
						platform = "ios",
						deviceId = "ios:iPhone-16",
						status = "passed",
						passed = true,
						summary = "iOS smoke passed",
						steps = {
							{ index = 0, action = "launch", label = "启动应用", status = "passed", detail = "ok", screenshotPath = "/tmp/workstation-artifacts/ios-launch.png", durationMs = 800 },
						},
						screenshots = { "/tmp/workstation-artifacts/ios-launch.png" },
						durationMs = 1500,
						createdAt = 1700000001000,
					},
					{
						id = "mvr_and_1",
						taskId = "task_1",
						platform = "android",
						deviceId = "android:emulator-5554",
						status = "failed",
						passed = false,
						summary = "Android login assertion failed",
						steps = {
							{ index = 0, action = "assert", label = "登录页检查", status = "failed", detail = "missing button", durationMs = 500 },
						},
						screenshots = {},
						durationMs = 1200,
						createdAt = 1700000000000,
					},
				},
			}, nil)
			return true
		end
		if method == "mobile.devices" then
			cb({
				devices = {
					{ id = "sim-1", name = "iPhone 16 Pro", platform = "ios", state = "booted" },
					{ id = "emu-1", name = "Pixel 8", platform = "android", state = "shutdown" },
				},
			}, nil)
			return true
		end
		if method == "mobile.artifact" then
			cb({ path = params.path, bytes = 2048, base64 = "iVBORw0KGgo=" }, nil)
			return true
		end
		return false
	end

	local st5 = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers5.setTimer,
		cancelTimer = timers5.cancelTimer,
		now = function() return timers5.now end,
		bridge = mb5,
	})
	st5.bridge = mb5

	local openedPaths = {}
	local mcx5 = {
		pane = 905,
		render = function() end,
		toast = function() end,
		open = function(_self, p, _how) table.insert(openedPaths, p) end,
	}
	local evState = freshState()
	st5:initBlock(evState, mcx5, {}, nil)
	eq(mb5.methodCounts["mobile.runs"] or 0, 0, "mobile.runs not called before selecting evidence tab")

	-- Selecting evidence tab triggers mobile.runs and mobile.devices.
	st5:event(evState, { key = "tab", ev = "change", value = "evidence" }, mcx5)
	eq(mb5.methodCounts["mobile.runs"], 1, "select_tab evidence calls mobile.runs")
	eq(mb5.methodCounts["mobile.devices"], 1, "select_tab evidence calls mobile.devices")
	eq(evState.mobile.ios.status, "passed", "iOS platform status mapped from mobile.runs")
	eq(evState.mobile.android.status, "failed", "Android platform status mapped from mobile.runs")
	truthy(#evState.failures >= 1, "failed Android run populated state.failures")
	truthy(#evState.evidence >= 3, "screenshot + run records populated state.evidence")

	-- Render views/evidence.luau with populated state.
	local recEv = fakeUi.createFakeUi()
	evidenceView.render(recEv.ui, evState, { shared = shared })
	recEv.ui.assertUniqueKeys()
	eq(recEv.nodes["ev-empty"], nil, "evidence empty state hidden when items present")
	truthy(recEv.nodes["ev-fail-1"] ~= nil, "failure summary rendered")
	truthy(recEv.nodes["evidence-open-mvr_ios_1-shot-1"] ~= nil, "screenshot artifact button rendered")
	truthy(recEv.nodes["evidence-refresh"] ~= nil, "evidence refresh button rendered")

	-- Clicking screenshot artifact invokes mobile.artifact and opens canonical path.
	st5:event(evState, { key = "evidence-open-mvr_ios_1-shot-1", ev = "click", value = "" }, mcx5)
	eq(mb5.methodCounts["mobile.artifact"], 1, "clicking screenshot invokes mobile.artifact")
	eq(openedPaths[1], "/tmp/workstation-artifacts/ios-launch.png", "canonical artifact path opened via cx:open")

	-- Manual refresh & evidence-refresh re-fetch mobile.runs and mobile.devices.
	st5:event(evState, { key = "workstation-refresh", ev = "refresh", value = "" }, mcx5)
	eq(mb5.methodCounts["mobile.runs"], 2, "manual refresh on evidence tab re-fetches mobile.runs")
	eq(mb5.methodCounts["mobile.devices"], 2, "manual refresh on evidence tab re-fetches mobile.devices")

	st5:event(evState, { key = "evidence-refresh", ev = "click", value = "" }, mcx5)
	eq(mb5.methodCounts["mobile.runs"], 3, "evidence-refresh button re-fetches mobile.runs")

	st5:unmountBlock(evState, mcx5)
end

-- Initial outage, TIMEOUT / BRIDGE_DISCONNECTED snapshot failures, mid-session disconnect,
-- reconnect re-subscription with afterSeq, bridge-client status pushes, and offline UI/Omni rendering.
do
	-- A. Initial outage: store starts offline/disconnected and stays offline on BRIDGE_DISCONNECTED and TIMEOUT.
	local timers6 = makeFakeTimers()
	local mb6 = makeMockBridge()
	mb6.responder = function(method, _params, cb)
		if method == "task.list" then
			cb(nil, { message = "workstation-server socket is disconnected", code = "BRIDGE_DISCONNECTED" })
			return true
		end
		if method == "bridge.subscribe" then
			cb(nil, { message = "workstation-server socket is disconnected", code = "BRIDGE_DISCONNECTED" })
			return true
		end
		if method == "workstation.overview" then
			cb(nil, { message = "workstation-server socket is disconnected", code = "BRIDGE_DISCONNECTED" })
			return true
		end
		return false
	end
	local st6 = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timers6.setTimer,
		cancelTimer = timers6.cancelTimer,
		now = function() return timers6.now end,
		bridge = mb6,
	})
	eq(st6.bridgeConnected, false, "host-store initializes bridgeConnected = false until verified")

	local cx6 = makeCx(801)
	local s6 = {
		activeTab = "overview", selectedTab = "overview", selectedTaskId = nil,
		tasks = {}, gates = {}, attentionItems = {}, gateNotes = {}, pendingGateIds = {},
		lastSeq = 0, snapshotVersion = 0, offline = true, bridgeConnected = false, loading = true,
	}
	st6:initBlock(s6, cx6, {}, nil)
	eq(s6.offline, true, "initial outage keeps state.offline = true")
	eq(s6.bridgeConnected, false, "initial outage keeps state.bridgeConnected = false")
	eq(s6.loading, false, "initial outage clears loading flag")
	eq(s6.lastError, "workstation-server socket is disconnected", "initial outage surfaces lastError")

	-- Connect and receive live events to advance lastSeq.
	mb6.responder = function(method, _params, cb)
		if method == "task.list" then
			cb({ tasks = { { id = "t-live", title = "Live task", status = "running" } } }, nil)
			return true
		end
		return false
	end
	st6:handlePush("bridge", { kind = "status", state = "connected" })
	eq(st6.bridgeConnected, true, "status push connected sets store.bridgeConnected = true")
	eq(s6.offline, false, "status push connected clears state.offline")
	eq(s6.lastError, nil, "status push connected clears lastError")

	st6:handlePush("mission", { seq = 42, type = "task.upsert", task = { id = "t-live", title = "Live task", status = "running" } })
	eq(s6.lastSeq, 42, "lastSeq advanced to 42")

	-- TIMEOUT error on requestSnapshot must mark store and state offline and preserve lastError.
	mb6.responder = function(method, _params, cb)
		if method == "task.list" then
			cb(nil, { message = "request timed out: task.list", code = "TIMEOUT" })
			return true
		end
		return false
	end
	st6:requestSnapshot(s6, nil)
	eq(s6.offline, true, "TIMEOUT error from requestSnapshot marks state.offline = true")
	eq(s6.bridgeConnected, false, "TIMEOUT error marks state.bridgeConnected = false")
	eq(st6.bridgeConnected, false, "TIMEOUT error marks store.bridgeConnected = false")
	eq(s6.lastError, "request timed out: task.list", "TIMEOUT error sets state.lastError")

	-- Reconnect push must re-subscribe active channels with afterSeq = 42 and refresh snapshots.
	local resubCalls = {}
	local snapCount = 0
	mb6.responder = function(method, params, cb)
		if method == "bridge.subscribe" then
			table.insert(resubCalls, params)
			cb({ ok = true, subscribed = true }, nil)
			return true
		end
		if method == "task.list" then
			snapCount += 1
			cb({ tasks = { { id = "t-live", title = "Live task", status = "running" } } }, nil)
			return true
		end
		return false
	end
	st6:handlePush("bridge", { kind = "status", state = "reconnected" })
	truthy(#resubCalls >= 1, "reconnected push re-subscribes active channels")
	eq(resubCalls[1].channel, "mission", "re-subscribed mission channel")
	eq(resubCalls[1].params.afterSeq, 42, "re-subscription carries afterSeq = lastSeq (42)")
	truthy(snapCount >= 1, "reconnected push refreshes snapshot")
	eq(s6.offline, false, "state returns online after reconnect")
	eq(s6.bridgeConnected, true, "bridgeConnected returns true after reconnect")
	st6:unmountBlock(s6, cx6)

	-- B. bridge-client.luau: starts disconnected on spawn, intercepts status pushes, fails pending on disconnect,
	-- and preserves backward compatibility on first valid RPC response.
	local bridgeClient = require("../src/bridge-client")
	local spawnedOpts = nil
	local writtenLines = {}
	local spawnMock = function(_argv, opts)
		spawnedOpts = opts
		return {
			pid = 4242,
			write = function(_self, s)
				table.insert(writtenLines, s)
			end,
			close_stdin = function() end,
			kill = function() end,
		}
	end

	local statusEvents = {}
	local pushedEvents = {}
	local debugLogs = {}
	local bcTimers = makeFakeTimers()
	local bcNow = 100
	local bc = bridgeClient.create({
		argv = { "workstation-stdio-bridge", "--socket", "/tmp/fake.sock" },
		getenv = function(_k) return nil end,
		now = function()
			bcNow += 1
			return bcNow
		end,
		timer = function(delayMs, fn)
			local h = bcTimers.setTimer(delayMs, function()
				fn(nil)
			end)
			return {
				cancel = function(_self)
					bcTimers.cancelTimer(h)
				end,
			}
		end,
		json = fakeJson,
		log = {
			debug = function(msg)
				table.insert(debugLogs, msg)
			end,
		},
		process = { spawn = spawnMock },
		onStatus = function(connected, info)
			table.insert(statusEvents, { connected = connected, info = info })
		end,
		onPush = function(ch, data)
			table.insert(pushedEvents, { channel = ch, data = data })
		end,
	})
	bc:connect()
	truthy(spawnedOpts ~= nil, "bridge-client invokes mocked process.spawn")
	eq(bc:isConnected(), false, "bridge-client stays disconnected immediately after spawnProcess")
	truthy(#statusEvents >= 1 and statusEvents[#statusEvents].connected == false, "spawnProcess notifies disconnected/connecting status")

	-- Non-JSON stdout line is logged via injected log.debug without crashing.
	spawnedOpts.stdout("not-json-line")
	truthy(#debugLogs >= 1, "non-JSON line logged via injected log.debug")

	-- Queue an RPC and simulate a disconnected status push -> must fail pending immediately with BRIDGE_DISCONNECTED.
	local pendingErr = nil
	local reqId1 = bc:request("task.list", { limit = 5 }, function(_res, err)
		pendingErr = err
	end)
	truthy(type(reqId1) == "string", "request returns id")
	spawnedOpts.stdout(fakeJson.encode({ type = "push", channel = "bridge", data = { kind = "status", state = "disconnected", reason = "socket_eof" } }))
	truthy(pendingErr ~= nil and pendingErr.code == "BRIDGE_DISCONNECTED", "disconnected status push fails pending RPCs with BRIDGE_DISCONNECTED")
	eq(bc:isConnected(), false, "isConnected remains false after disconnected push")
	eq(#pushedEvents, 0, "status push intercepted and not forwarded to generic onPush")

	-- Connected status push flips isConnected() to true and notifies listeners.
	spawnedOpts.stdout(fakeJson.encode({ type = "push", channel = "bridge", data = { kind = "status", state = "connected" } }))
	eq(bc:isConnected(), true, "connected status push sets isConnected() = true")
	eq(statusEvents[#statusEvents].connected, true, "onStatus notified true on connected push")

	-- Reconnected status push after disconnect flips isConnected() back to true.
	spawnedOpts.stdout(fakeJson.encode({ type = "push", channel = "bridge", data = { kind = "status", state = "disconnected" } }))
	eq(bc:isConnected(), false, "disconnected status push sets isConnected() = false")
	spawnedOpts.stdout(fakeJson.encode({ type = "push", channel = "bridge", data = { kind = "status", state = "reconnected" } }))
	eq(bc:isConnected(), true, "reconnected status push sets isConnected() = true")

	-- Backward compatibility: older bridge without status push flips connected=true on first valid RPC response,
	-- while BRIDGE_DISCONNECTED error response keeps connected=false.
	spawnedOpts.stdout(fakeJson.encode({ type = "push", channel = "bridge", data = { kind = "status", state = "disconnected" } }))
	local reqIdDown = bc:request("task.list", {}, function() end)
	spawnedOpts.stdout(fakeJson.encode({ id = reqIdDown, error = { code = "BRIDGE_DISCONNECTED", message = "down" } }))
	eq(bc:isConnected(), false, "BRIDGE_DISCONNECTED error response does not mark bridge connected")

	local gotCompatRes = nil
	local reqIdCompat = bc:request("task.list", {}, function(res, _err)
		gotCompatRes = res
	end)
	spawnedOpts.stdout(fakeJson.encode({ id = reqIdCompat, result = { tasks = {} } }))
	truthy(gotCompatRes ~= nil, "compat RPC response delivered")
	eq(bc:isConnected(), true, "first valid RPC response flips isConnected() = true for legacy bridge compatibility")

	-- Request timeout fires via injected fake timer.
	local timeoutErr = nil
	bc:request("task.slow", {}, function(_res, err)
		timeoutErr = err
	end, 250)
	bcTimers.advance(250)
	truthy(timeoutErr ~= nil and timeoutErr.code == "TIMEOUT", "request timeout fires via injected timer")

	bc:stop()

	-- C. Offline UI rendering for overview, attention, and Omni modal.
	local attentionView = require("../views/attention")
	local omniController = require("../window/omni-controller")
	local omniUi = require("../omni")

	local ovOffline = fakeUi.createFakeUi()
	overview.render(ovOffline.ui, {
		activeTab = "overview",
		tasks = {},
		gates = {},
		offline = true,
		bridgeConnected = false,
		lastError = "request timed out: task.list",
	}, { shared = shared })
	truthy(ovOffline.nodes["ov-offline"] ~= nil, "overview renders offline banner")
	truthy(string.find(ovOffline.nodes["ov-offline"].text or "", "request timed out", 1, true) ~= nil, "overview offline banner surfaces lastError")
	truthy(string.find(ovOffline.nodes["ov-empty-title"].text or "", "未连接", 1, true) ~= nil, "overview empty state shows offline copy instead of zero-task copy")
	truthy(ovOffline.nodes["ov-empty-retry"] ~= nil, "overview offline empty state offers manual retry button")
	eq(ovOffline.nodes["ov-empty-cta"], nil, "overview offline empty state hides new-task CTA")
	eq(ovOffline.nodes["ov-stat-4-v"].text, "离线", "overview telemetry strip shows 离线")

	local attOffline = fakeUi.createFakeUi()
	attentionView.render(attOffline.ui, {
		activeTab = "attention",
		attentionItems = {},
		offline = true,
		bridgeConnected = false,
		lastError = "workstation-server socket is disconnected",
	}, { shared = shared })
	truthy(attOffline.nodes["att-offline"] ~= nil, "attention renders offline banner")
	truthy(string.find(attOffline.nodes["att-offline"].text or "", "socket is disconnected", 1, true) ~= nil, "attention offline banner surfaces lastError")
	truthy(string.find(attOffline.nodes["att-empty-title"].text or "", "未连接", 1, true) ~= nil, "attention empty state replaces reassuring copy when offline")
	truthy(attOffline.nodes["att-empty-retry"] ~= nil, "attention offline empty state offers manual retry button")
	eq(attOffline.nodes["att-go-new"], nil, "attention offline empty state hides go-new button")
	eq(attOffline.nodes["att-count-badge"].text, "离线", "attention count badge shows 离线 when offline and empty")

	-- Retry buttons decode to refresh intent.
	eq(vm.decodeIntent("ov-empty-retry", "click", "").kind, "refresh", "ov-empty-retry decodes to refresh")
	eq(vm.decodeIntent("att-empty-retry", "click", "").kind, "refresh", "att-empty-retry decodes to refresh")

	-- Omni controller blocks submission while offline; Omni UI renders offline header and disables submit.
	local omniOffModel = omniController.newModel({
		goal = "修复线上崩溃",
		cwd = "/tmp/repo",
		bridgeConnected = false,
		offline = true,
		lastError = "workstation-server socket is disconnected",
	})
	eq(omniOffModel.offline, true, "omni model carries offline = true")
	eq(omniOffModel.bridgeConnected, false, "omni model carries bridgeConnected = false")
	local omniNext, omniAct = omniController.reduce(omniOffModel, { key = "omni-submit", ev = "click", value = "" })
	eq(omniAct, "update", "omni submit blocked while offline")
	truthy(omniNext.error ~= nil and string.find(omniNext.error, "未连接", 1, true) ~= nil, "omni offline submit sets offline error")

	local omniFake = fakeUi.createFakeUi()
	omniUi.mount(omniFake.ui, omniOffModel)
	truthy(string.find(omniFake.nodes["omni-conn"].text or "", "未连接", 1, true) ~= nil, "omni header renders offline copy when disconnected")
	truthy(string.find(omniFake.nodes["omni-conn"].classes or "", "is-offline", 1, true) ~= nil, "omni header has is-offline class when disconnected")
	eq(omniFake.nodes["omni-submit"].attrs.disabled, "true", "omni submit button disabled while offline")
	eq(omniFake.nodes["omni-submit-warroom"].attrs.disabled, "true", "omni warroom submit button disabled while offline")

	local omniOnModel = omniController.newModel({
		goal = "修复线上崩溃",
		cwd = "/tmp/repo",
		bridgeConnected = true,
		offline = false,
	})
	omniUi.update(omniFake.ui, omniOnModel)
	eq(omniFake.nodes["omni-conn"].text, "Core 在线 · 自主闭环", "omni header renders online copy when connected")
	truthy(omniFake.nodes["omni-submit"].attrs.disabled ~= "true", "omni submit button enabled when online")
	truthy(string.find(omniFake.nodes["omni-submit"].classes or "", "is-disabled", 1, true) == nil, "omni submit button clears is-disabled when online")
	eq(omniFake.nodes["omni-submit"].binds.click, true, "omni submit button binds click when online")
end

-- Multi-pane throttle isolation: two mounted panes fetch different taskId mission ledgers,
-- evidence, overview aggregates, and capabilities within the throttle window without blocking each other.
do
	local nowMs = 50_000
	local rpcLog = {}
	local pendingCapCbs = {}
	local mockBridge = {
		connected = true,
		request = function(_self, method, params, cb)
			table.insert(rpcLog, { method = method, params = params })
			if method == "system.capabilities" then
				table.insert(pendingCapCbs, cb)
				return
			end
			if method == "workstation.mission" then
				cb({ taskId = params.taskId, openGates = {} }, nil)
			elseif method == "mobile.runs" then
				cb({ runs = {} }, nil)
			elseif method == "mobile.devices" then
				cb({ devices = {} }, nil)
			elseif method == "workstation.overview" then
				cb({ attention = { items = {} }, missions = {} }, nil)
			else
				cb({ ok = true }, nil)
			end
		end,
	}
	local store = hostStore.create({
		bridge = mockBridge,
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		now = function() return nowMs end,
		setTimer = function(_ms, _fn) return { cancel = function() end } end,
		cancelTimer = function() end,
	})
	store:setBridgeConnected(true)

	local paneA = { pane = 1001, render = function() end }
	local paneB = { pane = 1002, render = function() end }
	local stateA = { activeTab = "detail", selectedTab = "detail", selectedTaskId = "task-A", tasks = {}, gates = {} }
	local stateB = { activeTab = "detail", selectedTab = "detail", selectedTaskId = "task-B", tasks = {}, gates = {} }

	store:initBlock(stateA, paneA, {}, nil)
	store:initBlock(stateB, paneB, {}, nil)
	-- Flush initial capability requests from initBlock so we start clean.
	for _, cb in ipairs(pendingCapCbs) do
		cb({ capabilities = {}, drivers = {} }, nil)
	end
	pendingCapCbs = {}
	rpcLog = {}

	-- Advance past initial throttle window, then fire pane A and pane B within 100ms (< 800ms / 1000ms / 1500ms).
	nowMs += 5000

	store:refreshMissionLedger(stateA, false)
	nowMs += 50
	store:refreshMissionLedger(stateB, false)
	-- Same pane + same task within 800ms is throttled, but same pane switching to another task is not.
	nowMs += 50
	store:refreshMissionLedger(stateA, false)
	stateA.selectedTaskId = "task-C"
	nowMs += 50
	store:refreshMissionLedger(stateA, false)

	local missionTasks = {}
	for _, entry in ipairs(rpcLog) do
		if entry.method == "workstation.mission" then
			table.insert(missionTasks, entry.params.taskId)
		end
	end
	eq(#missionTasks, 3, "two panes and different taskIds fetch mission ledgers without dropping requests")
	eq(missionTasks[1], "task-A", "pane A fetched task-A ledger")
	eq(missionTasks[2], "task-B", "pane B fetched task-B ledger within throttle window")
	eq(missionTasks[3], "task-C", "pane A fetched task-C ledger after switching task within throttle window")

	-- Evidence throttle isolation across panes within 1000ms window.
	rpcLog = {}
	store:refreshEvidenceData(stateA, false)
	nowMs += 50
	store:refreshEvidenceData(stateB, false)
	nowMs += 50
	store:refreshEvidenceData(stateA, false) -- same pane within 1000ms should throttle

	local evidenceRunsCalls = 0
	for _, entry in ipairs(rpcLog) do
		if entry.method == "mobile.runs" then
			evidenceRunsCalls += 1
		end
	end
	eq(evidenceRunsCalls, 2, "pane A and pane B each fetch evidence independently within throttle window")

	-- Capabilities in-flight + throttle isolation across panes within 1500ms window.
	rpcLog = {}
	store:refreshCapabilities(stateA, false)
	nowMs += 50
	store:refreshCapabilities(stateB, false)
	nowMs += 50
	store:refreshCapabilities(stateA, false) -- pane A still inFlight -> suppressed

	local capCalls = 0
	for _, entry in ipairs(rpcLog) do
		if entry.method == "system.capabilities" then
			capCalls += 1
		end
	end
	eq(capCalls, 2, "pane B capabilities fetch is not blocked by pane A inFlight/throttle state")
	for _, cb in ipairs(pendingCapCbs) do
		cb({ capabilities = {}, drivers = {} }, nil)
	end

	store:unmountBlock(stateA, paneA)
	store:unmountBlock(stateB, paneB)
end

-- Multi-pane reconnect (K = 4 panes across C = 3 channels) & multi-pane mount deduplication.
do
	local timersMp = makeFakeTimers()
	local mbMp = makeMockBridge()
	local stMp = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timersMp.setTimer,
		cancelTimer = timersMp.cancelTimer,
		now = function() return timersMp.now end,
		bridge = mbMp,
	})
	stMp:setBridgeConnected(true)

	-- Mount K = 4 panes across C = 3 distinct channels: "mission", "mission:task=t-1", "mission:task=t-2".
	local s1 = stMp:initBlock(freshState(), makeCx(1001), {}, nil)
	local s2 = stMp:initBlock(freshState(), makeCx(1002), { "t-1" }, nil)
	local s3 = stMp:initBlock(freshState(), makeCx(1003), { "t-2" }, nil)
	local s4 = stMp:initBlock(freshState(), makeCx(1004), { "t-1" }, nil)

	-- Verify channelRefs has exactly 3 channels.
	local chanCount = 0
	for _ in pairs(stMp.channelRefs) do
		chanCount += 1
	end
	eq(chanCount, 3, "4 panes span 3 channels (mission, t-1, t-2)")

	-- Disconnect, then reconnect and record exact RPC counts during reconnect.
	stMp:setBridgeConnected(false)
	timersMp.advance(2000)

	local reconnSubscribes = {}
	local reconnCounts = { ["task.list"] = 0, ["workstation.overview"] = 0, ["system.capabilities"] = 0 }
	mbMp.responder = function(method, params, cb)
		if method == "bridge.subscribe" then
			table.insert(reconnSubscribes, params)
			cb({ ok = true }, nil)
			return true
		elseif method == "task.list" then
			reconnCounts["task.list"] += 1
			cb({ tasks = { { id = "t-reconn", title = "Reconnected", status = "running" } }, gates = {} }, nil)
			return true
		elseif method == "workstation.overview" then
			reconnCounts["workstation.overview"] += 1
			cb({ attention = { items = { { id = "att-reconn" } } }, missions = { { id = "m-reconn" } } }, nil)
			return true
		elseif method == "system.capabilities" then
			reconnCounts["system.capabilities"] += 1
			cb({
				schemaVersion = 1,
				capabilities = { { id = "gitops", name = "GitOps" } },
				drivers = { { id = "omp-rpc", label = "omp RPC", available = true } },
			}, nil)
			return true
		end
		return false
	end

	stMp:setBridgeConnected(true)
	eq(#reconnSubscribes, 3, "reconnect sends exactly C = 3 bridge.subscribe calls")
	for i, subParams in ipairs(reconnSubscribes) do
		eq(subParams.snapshotMethod, nil, "reconnect bridge.subscribe #" .. tostring(i) .. " omits snapshotMethod")
		eq(subParams.snapshotParams, nil, "reconnect bridge.subscribe #" .. tostring(i) .. " omits snapshotParams")
	end
	eq(reconnCounts["task.list"], 1, "reconnect across 4 panes issues exactly 1 task.list RPC")
	eq(reconnCounts["workstation.overview"], 1, "reconnect across 4 panes issues exactly 1 workstation.overview RPC")
	eq(reconnCounts["system.capabilities"], 1, "reconnect across 4 panes issues exactly 1 system.capabilities RPC")

	-- All 4 panes received the broadcast snapshot, overview, and capabilities.
	for idx, paneState in ipairs({ s1, s2, s3, s4 }) do
		eq(#paneState.tasks, 1, "pane " .. tostring(idx) .. " received broadcast snapshot tasks")
		eq(paneState.tasks[1].id, "t-reconn", "pane " .. tostring(idx) .. " got reconnected task")
		eq(#paneState.attentionItems, 1, "pane " .. tostring(idx) .. " received broadcast overview attention")
		eq(paneState.capabilitiesLoaded, true, "pane " .. tostring(idx) .. " received broadcast capabilities")
	end
	stMp:closeAll()

	-- Multi-pane mount within throttle window: second pane reuses cached capabilities and coalesces snapshot & overview.
	local timersMount = makeFakeTimers()
	local mbMount = makeMockBridge()
	local pendingSnap = {}
	local mountCounts = { ["task.list"] = 0, ["workstation.overview"] = 0, ["system.capabilities"] = 0 }
	mbMount.responder = function(method, _params, cb)
		if method == "task.list" then
			mountCounts["task.list"] += 1
			table.insert(pendingSnap, cb)
			return true
		elseif method == "workstation.overview" then
			mountCounts["workstation.overview"] += 1
			cb({ attention = { items = { { id = "att-1" } } }, missions = { { id = "m-1" } } }, nil)
			return true
		elseif method == "system.capabilities" then
			mountCounts["system.capabilities"] += 1
			cb({
				schemaVersion = 1,
				capabilities = { { id = "gitops", name = "GitOps" } },
				drivers = { { id = "omp-rpc", label = "omp RPC", available = true } },
			}, nil)
			return true
		end
		return false
	end

	local stMount = hostStore.create({
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		setTimer = timersMount.setTimer,
		cancelTimer = timersMount.cancelTimer,
		now = function() return timersMount.now end,
		bridge = mbMount,
	})
	stMount:setBridgeConnected(true)

	local m1 = stMount:initBlock(freshState(), makeCx(1101), {}, nil)
	eq(mountCounts["task.list"], 1, "first pane mount issues 1 task.list")
	eq(mountCounts["workstation.overview"], 1, "first pane mount issues 1 workstation.overview")
	eq(mountCounts["system.capabilities"], 1, "first pane mount issues 1 system.capabilities")

	-- Mount second pane within 1500ms throttle window while first snapshot is still in flight.
	timersMount.advance(200)
	local m2 = stMount:initBlock(freshState(), makeCx(1102), {}, nil)
	eq(mountCounts["task.list"], 1, "second pane mount coalesces in-flight task.list snapshot")
	eq(mountCounts["workstation.overview"], 1, "second pane mount skips forced workstation.overview within throttle window")
	eq(mountCounts["system.capabilities"], 1, "second pane mount reuses cached capabilities without extra RPC")
	eq(m2.capabilitiesLoaded, true, "second pane immediately hydrated with cached capabilities")
	eq(#m2.attentionItems, 1, "second pane immediately hydrated with existing overview attentionItems")

	-- Completing the single coalesced snapshot hydrates both panes.
	pendingSnap[1]({ tasks = { { id = "t-shared", title = "Shared", status = "running" } }, gates = {} }, nil)
	eq(#m1.tasks, 1, "pane 1 hydrated from coalesced snapshot")
	eq(#m2.tasks, 1, "pane 2 hydrated from coalesced snapshot")
	eq(m2.tasks[1].id, "t-shared", "pane 2 received shared snapshot task")
	stMount:closeAll()
end

return { ok = true }
