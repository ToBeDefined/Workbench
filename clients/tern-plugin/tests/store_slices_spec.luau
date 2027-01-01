--!nonstrict
-- Unit spec for modular host-store slices:
-- src/store/{helpers,channel-slice,task-slice,gate-slice,evidence-slice}.luau

local helpers = require("../src/store/helpers")
local channelSliceMod = require("../src/store/channel-slice")
local taskSliceMod = require("../src/store/task-slice")
local gateSliceMod = require("../src/store/gate-slice")
local evidenceSliceMod = require("../src/store/evidence-slice")
local capabilitiesSliceMod = require("../src/store/capabilities-slice")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("STORE_SLICE_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("STORE_SLICE_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

-- 1. helpers: channelForScope, isDisconnectError, buildRpcForIntent, mergeActionDigestGates
do
	eq(helpers.channelForScope("t-1", nil), "mission:task=t-1", "channelForScope prioritizes taskId")
	eq(helpers.channelForScope(nil, "thr-9"), "mission:thread=thr-9", "channelForScope uses threadId")
	eq(helpers.channelForScope(nil, nil), "mission", "channelForScope defaults to mission")

	truthy(helpers.isDisconnectError({ code = "BRIDGE_UNAVAILABLE" }), "BRIDGE_UNAVAILABLE is disconnect")
	truthy(helpers.isDisconnectError({ code = "BRIDGE_EXIT" }), "BRIDGE_EXIT is disconnect")
	truthy(helpers.isDisconnectError({ code = "TIMEOUT" }), "TIMEOUT is disconnect")
	truthy(helpers.isDisconnectError({ code = "BRIDGE_DISCONNECTED" }), "BRIDGE_DISCONNECTED is disconnect")
	eq(helpers.isDisconnectError({ code = "INVALID_PARAMS" }), false, "INVALID_PARAMS is not disconnect")
	eq(helpers.isDisconnectError(nil), false, "nil is not disconnect")

	local method, params = helpers.buildRpcForIntent({
		kind = "resolve_gate",
		gateId = "g-42",
		choice = "allow_once",
		note = "Looks safe",
		expectedRevision = 4,
		actionDigest = "1234567890abcdef",
	}, 7, 12345)
	eq(method, "gate.resolve", "resolve_gate builds gate.resolve method")
	eq(params.gateId, "g-42", "gateId forwarded")
	eq(params.choice, "allow_once", "choice forwarded")
	eq(params.note, "Looks safe", "note forwarded")
	eq(params.expectedRevision, 4, "expectedRevision forwarded")
	eq(params.actionDigest, "1234567890abcdef", "actionDigest forwarded")
	eq(params.idempotencyKey, "workstation-gate-g-42-7-12345", "idempotencyKey deterministic")

	local st = { gates = { { id = "g1", status = "open" } } }
	helpers.mergeActionDigestGates(st, {
		{ id = "g1", actionDigest = "abcd1234efgh5678" },
		{ id = "g2", status = "open", actionDigest = "9999888877776666" },
	})
	eq(#st.gates, 2, "mergeActionDigestGates merges existing and appends new")
	eq(st.gates[1].actionDigest, "abcd1234efgh5678", "existing gate enriched with actionDigest")
	eq(st.gates[2].id, "g2", "new gate appended")
end

-- 2. gate-slice: resolveChoiceForGate option mapping & fallback semantics
do
	local gWithOptions = {
		id = "g1",
		recommended = "allow_always",
		choices = {
			{ id = "allow_once", label = "Allow once" },
			{ id = "reject_once", label = "Reject" },
		},
	}
	eq(gateSliceMod.resolveChoiceForGate(gWithOptions, "allow_once"), "allow_once", "explicit option id preserved")
	eq(gateSliceMod.resolveChoiceForGate(gWithOptions, "approve"), "allow_once", "approve maps to first non-reject option")
	eq(gateSliceMod.resolveChoiceForGate(gWithOptions, "reject"), "reject_once", "reject maps to reject option")

	local gRecommendedOnly = { id = "g2", recommended = "allow_project", choices = {} }
	eq(gateSliceMod.resolveChoiceForGate(gRecommendedOnly, "approve"), "allow_project", "approve falls back to recommended")
	eq(gateSliceMod.resolveChoiceForGate(gRecommendedOnly, "reject"), "reject_once", "reject falls back to reject_once")
end

-- 3. evidence-slice: buildEvidenceFromMobile aggregates platforms, failures, deduplicated screenshots, and idle devices
do
	local runs = {
		{
			id = "run-1",
			taskId = "t-1",
			platform = "ios",
			deviceId = "iPhone-16",
			status = "passed",
			passed = true,
			summary = "iOS green",
			screenshots = { "/tmp/a.png", "/tmp/a.png" },
			steps = {
				{ label = "Boot", status = "passed", screenshotPath = "/tmp/a.png" },
				{ label = "Home", status = "passed", screenshotPath = "/tmp/b.png" },
			},
		},
	}
	local devices = {
		{ id = "d1", name = "iPhone 16", platform = "ios", state = "booted" },
		{ id = "d2", name = "Pixel 9", platform = "android", state = "shutdown" },
	}
	local mobile, failures, evidence = evidenceSliceMod.buildEvidenceFromMobile(runs, devices)
	eq(mobile.ios.status, "passed", "ios status from latest run")
	eq(#mobile.ios.checks, 2, "ios checks from steps")
	eq(mobile.android.status, "unverified", "android remains unverified without runs")
	eq(#mobile.android.checks, 1, "android idle device listed when no run")
	eq(mobile.android.checks[1].name, "Pixel 9", "android device name recorded")
	eq(#failures, 0, "no failures for passed run")
	-- 2 deduplicated screenshots + 1 mobile_run entry
	eq(#evidence, 3, "evidence includes deduplicated screenshots plus mobile_run")
end

-- 4. task-slice: summarizeActivityEvent, findTaskCwdLocal, launch_field & launch_reset
do
	eq(taskSliceMod.summarizeActivityEvent({ type = "tool_started", payload = { toolName = "rg" } }), "工具 · rg", "tool_started summary")
	eq(taskSliceMod.summarizeActivityEvent({ type = "message_completed", payload = { text = "line1\nline2" } }), "line1 line2", "newlines collapsed")
	eq(taskSliceMod.summarizeActivityEvent({ type = "custom_ev", payload = {} }), "custom_ev", "empty payload strips separator")

	local cwd = taskSliceMod.findTaskCwdLocal({
		tasks = {
			{ id = "t1", spec = { cwd = "/tmp/from-spec" } },
			{ id = "t2", cwd = "/tmp/direct" },
		},
	}, "t1")
	eq(cwd, "/tmp/from-spec", "findTaskCwdLocal reads spec.cwd fallback")

	local renders = 0
	local spawnedChats = {}
	local fakeStore = { instances = {}, byState = {}, rpcSeq = 0, bridgeConnected = true, closed = false }
	function fakeStore:requestSnapshot() end
	local tSlice = taskSliceMod.create({
		store = fakeStore,
		nowFn = function() return 1000 end,
		getenv = function(k)
			if k == "WORKSTATION_TERN_BIN" then return "/opt/tern" end
			if k == "WORKSTATION_FACADE_AGENT_ID" then return "custom-agent" end
			if k == "PWD" then return "/tmp/fallback-pwd" end
			return nil
		end,
		processRun = function(argv, opts, cb)
			table.insert(spawnedChats, { argv = argv, opts = opts })
			if cb then cb({ status = 0, stderr = "" }) end
		end,
		bridgeRequest = function(_method, _params, cb)
			if cb then cb({ threads = { { id = "thr-42" } } }, nil) end
			return true
		end,
		safeToast = function() end,
		renderNow = function() renders += 1 end,
		scheduleRender = function() renders += 1 end,
		scheduleStateRender = function() renders += 1 end,
	})
	local st = { launchForm = { goal = "" }, lastError = "old" }
	local inst = { closed = false }
	truthy(tSlice.handleIntent(st, inst, { kind = "launch_field", field = "goal", value = "Ship Phase 4a" }, nil), "launch_field handled")
	eq(st.launchForm.goal, "Ship Phase 4a", "launch_field updated goal")
	truthy(tSlice.handleIntent(st, inst, { kind = "launch_reset" }, nil), "launch_reset handled")
	eq(st.launchForm.goal, "", "launch_reset cleared goal")
	eq(st.lastError, nil, "launch_reset cleared lastError")
	truthy(renders >= 2, "launch intents scheduled renders")
	truthy(tSlice.handleIntent(st, inst, { kind = "open_chat", taskId = "t-9" }, nil), "open_chat handled")
	eq(#spawnedChats, 1, "open_chat invoked injected processRun")
	eq(spawnedChats[1].argv[1], "/opt/tern", "open_chat used injected WORKSTATION_TERN_BIN")
	eq(spawnedChats[1].argv[5], "/tmp/fallback-pwd", "open_chat used injected PWD fallback")
	eq(spawnedChats[1].argv[10], "custom-agent", "open_chat used injected WORKSTATION_FACADE_AGENT_ID")
	eq(spawnedChats[1].argv[12], "thr-42", "open_chat resumed discovered thread")
end

-- 5. channel-slice: ref-counted subscriptions & unsubscribe on last release
do
	local calls = {}
	local mockBridge = {
		request = function(_self, method, params, cb)
			table.insert(calls, { method = method, params = params })
			if cb then
				cb({ ok = true }, nil)
			end
		end,
	}
	local store = {
		bridge = mockBridge,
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
	local cSlice = channelSliceMod.create({
		store = store,
		requestTimeoutMs = 5000,
		scheduleRender = function() end,
		applyReducerToState = function() end,
	})
	local inst1 = { channels = {}, state = { lastSeq = 5 }, closed = false }
	local inst2 = { channels = {}, state = { lastSeq = 12 }, closed = false }
	store.instances["p1"] = inst1
	store.instances["p2"] = inst2

	cSlice.subscribeInstanceToChannel(inst1, "mission", { method = "events.subscribe", params = { afterSeq = 0 } }, {})
	cSlice.subscribeInstanceToChannel(inst2, "mission", { method = "events.subscribe", params = { afterSeq = 0 } }, {})
	eq(store.channelRefs["mission"], 2, "two instances share ref count 2")
	eq(#calls, 1, "bridge.subscribe issued only once for shared channel")

	cSlice.releaseChannel("mission")
	eq(store.channelRefs["mission"], 1, "first release decrements ref count to 1")
	eq(#calls, 1, "no bridge.unsubscribe while ref count > 0")

	cSlice.releaseChannel("mission")
	eq(store.channelRefs["mission"], nil, "final release removes ref count entry")
	eq(calls[2].method, "bridge.unsubscribe", "final release sends bridge.unsubscribe")
end

-- 6. capabilities-slice: manifest parsing, older-daemon METHOD_NOT_FOUND fallback to driver.list
do
	local parsed = capabilitiesSliceMod.parseCapabilityManifest({
		schemaVersion = 1,
		engine = "rust-workstation-server",
		serverVersion = "1.0.0",
		protocolVersion = 1,
		capabilities = {
			{ id = "system", name = "System", methods = { "system.capabilities" } },
			{ id = "gitops", name = "GitOps", methods = { "gitlab.listMrs" } },
		},
		drivers = {
			{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming" }, supportsCustomCommand = true },
			{ id = "acp", label = "ACP", aliases = { "acp-v1" }, available = false, capabilities = { "stdio" }, supportsCustomCommand = true },
		},
	})
	truthy(parsed ~= nil, "parseCapabilityManifest parses valid manifest")
	eq(#parsed.capabilities, 2, "two capabilities parsed")
	eq(#parsed.drivers, 2, "two drivers parsed")
	eq(parsed.hasCapabilitiesField, true, "hasCapabilitiesField true")
	eq(capabilitiesSliceMod.parseCapabilityManifest({ ok = true }), nil, "non-manifest stub returns nil")

	truthy(capabilitiesSliceMod.isUnsupportedMethodError({ code = "METHOD_NOT_FOUND" }), "METHOD_NOT_FOUND recognized")
	truthy(capabilitiesSliceMod.isUnsupportedMethodError({ message = "unknown method 'system.capabilities'" }), "unknown method message recognized")
	eq(capabilitiesSliceMod.isUnsupportedMethodError({ code = "TIMEOUT" }), false, "TIMEOUT is not unsupported method")

	-- Older daemon fallback: system.capabilities -> METHOD_NOT_FOUND, falls back to driver.list.
	local calls = {}
	local store = {
		instances = {},
		byState = {},
		closed = false,
		capabilities = {},
		availableDrivers = {},
		capabilitiesLoaded = false,
		capabilityManifest = nil,
		capabilitiesError = nil,
	}
	local st = { launchForm = { driverKind = "" } }
	store.instances["p1"] = { state = st, closed = false }
	local capSlice = capabilitiesSliceMod.create({
		store = store,
		nowFn = function() return 5000 end,
		scheduleRender = function() end,
		bridgeRequest = function(method, _params, cb)
			table.insert(calls, method)
			if method == "system.capabilities" then
				cb(nil, { code = "METHOD_NOT_FOUND", message = "unknown method 'system.capabilities'" })
			elseif method == "driver.list" then
				cb({
					drivers = {
						{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming" } },
					},
				}, nil)
			end
			return true
		end,
	})
	capSlice.refreshCapabilities(st, store.instances["p1"], true)
	eq(calls[1], "system.capabilities", "queries system.capabilities first")
	eq(calls[2], "driver.list", "falls back to driver.list on METHOD_NOT_FOUND")
	eq(st.capabilitiesLoaded, false, "capabilitiesLoaded stays false on older daemon")
	eq(#st.availableDrivers, 1, "driver.list populates availableDrivers on older daemon")
	eq(st.launchForm.driverKind, "omp-rpc", "empty launchForm.driverKind seeded from discovered driver")
	eq(st.capabilitiesError, nil, "older daemon fallback does not surface error")
end

-- 7. task-slice: direct taskId tail query in fetchTaskActivity (zero thread.list), launch_submit, stale guard, overview coalescing
do
	local calls = {}
	local pendingEvents = {}
	local pendingOverview = {}
	local fakeStore = { instances = {}, byState = {}, rpcSeq = 0, bridgeConnected = true, closed = false }
	function fakeStore:requestSnapshot() end

	local nowMs = 1000
	local tSlice = taskSliceMod.create({
		store = fakeStore,
		nowFn = function() return nowMs end,
		bridgeRequest = function(method, params, cb)
			table.insert(calls, { method = method, params = params })
			if method == "thread.list" then
				error("REGRESSION: fetchTaskActivity must not call thread.list")
			end
			if method == "context.events" then
				table.insert(pendingEvents, { params = params, cb = cb })
				return true
			end
			if method == "workstation.launch" then
				if cb then
					cb({ taskId = "task-launched", threadId = "thr-launched-1" }, nil)
				end
				return true
			end
			if method == "workstation.overview" then
				table.insert(pendingOverview, { params = params, cb = cb })
				return true
			end
			if cb then cb({ ok = true }, nil) end
			return true
		end,
		safeToast = function() end,
		renderNow = function() end,
		scheduleRender = function() end,
		scheduleStateRender = function() end,
	})

	local st = {
		activeTab = "overview",
		selectedTab = "overview",
		selectedTaskId = nil,
		launchForm = { goal = "Ship tail query", cwd = "/tmp/repo", mode = "workflow", driverKind = "omp-rpc" },
		tasks = {},
		gates = {},
	}
	local inst = { state = st, closed = false }
	fakeStore.instances["p1"] = inst
	fakeStore.byState[st] = inst

	-- 7a. select_task queries context.events directly with taskId, tail=true, limit=20 (never thread.list or limit=200).
	truthy(tSlice.handleIntent(st, inst, { kind = "select_task", taskId = "task-A" }, nil), "select_task handled")
	eq(#pendingEvents, 1, "select_task dispatched exactly one context.events RPC")
	eq(pendingEvents[1].params.taskId, "task-A", "context.events uses taskId directly")
	eq(pendingEvents[1].params.tail, true, "context.events uses tail=true")
	eq(pendingEvents[1].params.limit, 20, "context.events uses limit=20")
	eq(pendingEvents[1].params.threadId, nil, "context.events omits threadId")
	eq(pendingEvents[1].params.afterSeq, nil, "context.events omits afterSeq")

	-- 7b. Out-of-order response for task-A arriving after selecting task-B must not overwrite task-B's activity.
	truthy(tSlice.handleIntent(st, inst, { kind = "select_task", taskId = "task-B" }, nil), "second select_task handled")
	eq(#pendingEvents, 2, "second select_task dispatched context.events for task-B")
	eq(pendingEvents[2].params.taskId, "task-B", "second context.events targets task-B")

	pendingEvents[2].cb({
		events = {
			{ seq = 499, type = "tool_started", payload = { toolName = "cargo" } },
			{ seq = 500, type = "message_completed", payload = { text = "done-500" } },
		},
	}, nil)
	eq(st.taskActivity.taskId, "task-B", "task-B activity applied")
	eq(#st.taskActivity.events, 2, "task-B has 2 events in ascending order")
	eq(st.taskActivity.events[1].text, "工具 · cargo", "first event summarized")
	eq(st.taskActivity.events[2].text, "done-500", "latest event (seq 500) preserved at tail")

	-- Stale task-A response arrives late -> ignored.
	pendingEvents[1].cb({
		events = {
			{ seq = 1, type = "message_completed", payload = { text = "stale-A" } },
		},
	}, nil)
	eq(st.taskActivity.taskId, "task-B", "stale task-A response did not overwrite task-B")
	eq(st.taskActivity.events[2].text, "done-500", "task-B events preserved after stale response")

	-- 7c. launch_submit uses tail=true, limit=20 and preserves res.threadId on state.taskActivity.
	local eventsBeforeLaunch = #pendingEvents
	truthy(tSlice.handleIntent(st, inst, { kind = "launch_submit" }, nil), "launch_submit handled")
	eq(#pendingEvents, eventsBeforeLaunch + 1, "launch_submit dispatched context.events")
	local launchEvReq = pendingEvents[#pendingEvents]
	eq(launchEvReq.params.taskId, "task-launched", "launch_submit queries context.events by taskId")
	eq(launchEvReq.params.tail, true, "launch_submit queries with tail=true")
	eq(launchEvReq.params.limit, 20, "launch_submit queries with limit=20")
	launchEvReq.cb({ events = { { seq = 1, type = "prompt_sent", payload = { text = "go" } } } }, nil)
	eq(st.taskActivity.taskId, "task-launched", "launch_submit set taskActivity.taskId")
	eq(st.taskActivity.threadId, "thr-launched-1", "launch_submit preserved res.threadId on taskActivity")

	-- 7d. refreshOverviewAggregate single-flight coalesces concurrent calls even when force=true.
	-- Note: launch_submit already started an overview request that is still pending in pendingOverview.
	local ovCountFromLaunch = #pendingOverview
	eq(ovCountFromLaunch, 1, "launch_submit queued 1 workstation.overview request")
	tSlice.refreshOverviewAggregate(st, inst, true)
	eq(#pendingOverview, 1, "refreshOverviewAggregate coalesced concurrent in-flight call while launch overview pending")
	pendingOverview[1].cb({ attention = { items = { { id = "a1" } } }, missions = { { id = "m1" } } }, nil)
	eq(#st.attentionItems, 1, "overview response applied after completion")
	tSlice.refreshOverviewAggregate(st, inst, true)
	tSlice.refreshOverviewAggregate(st, inst, true)
	eq(#pendingOverview, 2, "refreshOverviewAggregate allows 1 new forced call once idle and coalesces duplicate")
	pendingOverview[2].cb({ attention = { items = { { id = "a2" } } }, missions = {} }, nil)
	eq(st.attentionItems[1].id, "a2", "second overview response applied")
end

return { ok = true }
