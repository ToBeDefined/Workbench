--!nonstrict
-- Unit spec for src/host-runtime.luau:
-- socket path resolution, bridge lifecycle, blockDef init/model/event/save/title/unmount,
-- and host message handling (review_findings, mission_summary, core_rpc).

local hostRuntime = require("../src/host-runtime")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("HOST_RUNTIME_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("HOST_RUNTIME_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

local function makeMockBridgeFactory()
	local created = {}
	local factory = {
		created = created,
	}
	function factory.create(opts)
		local inst = {
			opts = opts,
			connected = false,
			connectCalls = 0,
			stopCalls = 0,
			requests = {},
			responder = nil,
		}
		function inst:connect()
			self.connectCalls += 1
			self.connected = true
			if type(self.opts.onStatus) == "function" then
				self.opts.onStatus(true, { reason = "mock_connected" })
			end
		end
		function inst:isConnected()
			return self.connected == true
		end
		function inst:stop()
			self.stopCalls += 1
			self.connected = false
		end
		function inst:request(method, params, cb, timeoutMs)
			table.insert(self.requests, { method = method, params = params, timeoutMs = timeoutMs })
			if type(self.responder) == "function" then
				local handled = self.responder(method, params, cb)
				if handled == true then
					return "req-custom"
				end
			end
			if method == "task.list" then
				cb({ tasks = { { id = "t1", title = "Build", status = "running" } } }, nil)
			elseif method == "gate.list" then
				cb({ gates = { { id = "g1", status = "open", taskId = "t1" }, { id = "g2", status = "resolved", taskId = "t1" } } }, nil)
			else
				cb({ ok = true, method = method, params = params }, nil)
			end
			return "req-ok"
		end
		table.insert(created, inst)
		return inst
	end
	return factory
end

local function makeCx(pane)
	return {
		pane = pane,
		renderCalls = 0,
		openedUrls = {},
		toasts = {},
		render = function(self) self.renderCalls += 1 end,
		open = function(self, url) table.insert(self.openedUrls, url) end,
		toast = function(self, level, title, sub) table.insert(self.toasts, { level = level, title = title, sub = sub }) end,
	}
end

-- 1. Socket resolution precedence: WORKSTATION_CORE_SOCKET > WORKSTATION_SOCKET > kv.localBridge.socketPath > HOME fallback.
do
	local envMap = {
		WORKSTATION_CORE_SOCKET = "/tmp/core.sock",
		WORKSTATION_SOCKET = "/tmp/legacy.sock",
		HOME = "/Users/dev",
	}
	local kvMap = { localBridge = { socketPath = "/tmp/kv.sock" } }
	local rt = hostRuntime.create({
		getenv = function(k) return envMap[k] end,
		kv = { get = function(k) return kvMap[k] end, set = function(k, v) kvMap[k] = v end },
		bridgeClient = makeMockBridgeFactory(),
	})
	eq(rt.resolveSocketPath(), "/tmp/core.sock", "WORKSTATION_CORE_SOCKET takes highest priority")

	envMap.WORKSTATION_CORE_SOCKET = nil
	eq(rt.resolveSocketPath(), "/tmp/legacy.sock", "WORKSTATION_SOCKET is second priority")

	envMap.WORKSTATION_SOCKET = nil
	eq(rt.resolveSocketPath(), "/tmp/kv.sock", "kv localBridge.socketPath is third priority")

	kvMap.localBridge = nil
	eq(rt.resolveSocketPath(), "/Users/dev/.workstation/workstation.sock", "HOME fallback constructs default socket path")

	envMap.HOME = nil
	eq(rt.resolveSocketPath(), nil, "nil returned when no env/kv/HOME socket available")
end

-- 2. Block lifecycle: init, model, title, save, event, and unmount stopping shared bridge on last instance.
do
	local bf = makeMockBridgeFactory()
	local definedBlocks = {}
	local registeredEvents = {}
	local fakeTern = {
		block = {
			define = function(id, def) definedBlocks[id] = def end,
		},
		on = function(name, handler) registeredEvents[name] = handler end,
	}
	local rt = hostRuntime.create({
		tern = fakeTern,
		getenv = function(k)
			if k == "WORKSTATION_CORE_SOCKET" then return "/tmp/host-rt.sock" end
			if k == "WORKSTATION_STDIO_BRIDGE_BIN" then return "/usr/local/bin/workstation-stdio-bridge" end
			return nil
		end,
		kv = { get = function() return nil end, set = function() end },
		now = function() return 1000 end,
		setTimer = function(_ms, _fn) return { cancel = function() end } end,
		cancelTimer = function() end,
		bridgeClient = bf,
	})
	rt.register()
	truthy(definedBlocks["mission"] == rt.blockDef, "register() defines mission block")
	truthy(registeredEvents["message"] == rt.handleMessage, "register() binds message handler")

	local cx1 = makeCx(101)
	local state1 = rt.blockDef.init(cx1, { "task-42", "detail" }, { selectedProjectId = "proj-9", lastSeq = 7 })
	eq(#bf.created, 1, "init creates shared bridge once")
	eq(bf.created[1].opts.socketPath, "/tmp/host-rt.sock", "bridge receives resolved socketPath")
	eq(bf.created[1].opts.bridgeBinary, "/usr/local/bin/workstation-stdio-bridge", "bridge receives bridgeBinary")
	eq(state1.activeTab, "detail", "init applies tab arg")
	eq(state1.mrPanel.selectedProjectId, "proj-9", "init restores saved selectedProjectId")

	local model1 = rt.blockDef.model(state1, cx1)
	eq(model1.mountKind, "block", "model sets mountKind=block")
	eq(model1.activeTab, "detail", "model exposes activeTab")
	eq(model1.bridgeConnected, true, "model reflects connected bridge")
	truthy(type(model1.capabilities) == "table", "model exposes capabilities table")
	truthy(type(model1.availableDrivers) == "table", "model exposes availableDrivers table")
	eq(model1.capabilitiesLoaded, false, "model exposes capabilitiesLoaded boolean")

	state1.gates = {
		{ id = "g1", status = "open" },
		{ id = "g2", status = "waiting" },
		{ id = "g3", status = "approved" },
	}
	eq(rt.blockDef.title(state1), "Mission Control (2)", "title counts open/pending/waiting gates")
	state1.gates = {}
	eq(rt.blockDef.title(state1), "Mission Control", "title omits count when 0 open gates")

	local saved = rt.blockDef.save(state1)
	eq(saved.selectedTab, "detail", "save persists selectedTab")
	eq(saved.selectedProjectId, "proj-9", "save persists mrPanel.selectedProjectId")

	-- Second block instance keeps bridge alive when first unmounts; stopping only on final unmount.
	local cx2 = makeCx(102)
	local state2 = rt.blockDef.init(cx2, {}, nil)
	rt.blockDef.unmount(state1, cx1)
	eq(bf.created[1].stopCalls, 0, "bridge stays running while another block is mounted")
	rt.blockDef.unmount(state2, cx2)
	eq(bf.created[1].stopCalls, 1, "bridge stops when last block unmounts")
	eq(rt.getBridge(), nil, "sharedBridge cleared after final unmount")
end

-- 3. handleMessage: review_findings, finding_action, mission_summary fan-out, and core_rpc validation.
do
	local bf = makeMockBridgeFactory()
	local rt = hostRuntime.create({
		getenv = function(k)
			if k == "WORKSTATION_CORE_SOCKET" then return "/tmp/msg.sock" end
			return nil
		end,
		kv = { get = function() return nil end, set = function() end },
		now = function() return 2000 end,
		setTimer = function(_ms, _fn) return { cancel = function() end } end,
		cancelTimer = function() end,
		bridgeClient = bf,
	})

	local rf = rt.handleMessage({ data = { op = "workstation.review_findings" } }, nil)
	truthy(type(rf) == "table" and type(rf.findings) == "table", "review_findings returns empty findings table")
	eq(rf.active, false, "review_findings reports active=false when no MR block is mounted")
	eq(rf.reason, "no_active_mr_block", "review_findings reports explicit reason when no MR block is mounted")

	local fa = rt.handleMessage({ data = { op = "workstation.finding_action", action = "openFinding", findingId = "f-1" } }, nil)
	eq(fa.handled, false, "finding_action returns handled=false without mounted MR block")
	eq(fa.active, false, "finding_action reports active=false without mounted MR block")
	eq(fa.reason, "no_active_mr_block", "finding_action reports explicit fallback reason")

	local mi = rt.handleMessage({ data = { op = "workstation.mr_annotation_intent", action = "openDiscussion", discussionId = "d-1" } }, nil)
	eq(mi.handled, false, "mr_annotation_intent returns handled=false without mounted MR block")
	eq(mi.active, false, "mr_annotation_intent reports active=false without mounted MR block")
	eq(mi.reason, "no_active_mr_block", "mr_annotation_intent reports explicit fallback reason")

	local unknown = rt.handleMessage({ data = { op = "other.op" } }, nil)
	eq(unknown, nil, "unknown op returns nil")

	-- mission_summary fans out task.list + gate.list and replies once.
	local replies = {}
	rt.handleMessage({
		data = { op = "workstation.mission_summary" },
		reply = function(_self, val) table.insert(replies, val) end,
	}, nil)
	eq(#replies, 1, "mission_summary replies exactly once")
	eq(#replies[1].tasks, 1, "mission_summary includes tasks from task.list")
	eq(#replies[1].gates, 2, "mission_summary includes gates from gate.list")
	eq(replies[1].bridgeConnected, true, "mission_summary reports bridgeConnected=true")
	eq(replies[1].offline, false, "mission_summary reports offline=false")

	-- core_rpc rejects forbidden bridge.* methods and empty methods.
	local badBridge = rt.handleMessage({ data = { op = "workstation.core_rpc", method = "bridge.subscribe" } }, nil)
	eq(badBridge.error.code, "INVALID_METHOD", "bridge.* RPC method rejected")

	local badEmpty = rt.handleMessage({ data = { op = "workstation.core_rpc", method = "" } }, nil)
	eq(badEmpty.error.code, "INVALID_METHOD", "empty RPC method rejected")

	-- core_rpc forwards allowed methods and replies with result.
	local rpcReplies = {}
	rt.handleMessage({
		data = { op = "workstation.core_rpc", method = "workstation.launch", params = { goal = "Ship it" } },
		reply = function(_self, val) table.insert(rpcReplies, val) end,
	}, nil)
	eq(#rpcReplies, 1, "core_rpc replies once")
	eq(rpcReplies[1].ok, true, "core_rpc forwards bridge response")
	eq(rpcReplies[1].method, "workstation.launch", "core_rpc forwards method name")

	-- Mount an active MR block and verify live review_findings, finding_action, and mr_annotation_intent dispatch.
	local cxMr = makeCx(205)
	local mrState = rt.blockDef.init(cxMr, {}, nil)
	mrState.activeTab = "mr"
	mrState.selectedTab = "mr"
	mrState.mrPanel.selectedProjectId = "proj-7"
	mrState.mrPanel.selectedMrIid = 42
	mrState.mrData = {
		mr = { iid = 42, title = "Fix race", webUrl = "https://gitlab.example.com/team/repo/-/merge_requests/42" },
		baseSha = "aaaa1111",
		headSha = "bbbb2222",
		repoRoot = "/tmp/repo",
		findings = {
			{ id = "f-10", findingId = "f-10", path = "src/a.luau", line = 12, title = "Nil guard" },
		},
		discussions = {
			{ id = "d-99", body = "Check edge case", path = "src/a.luau", line = 12 },
		},
	}

	local rfLive = rt.handleMessage({ data = { op = "workstation.review_findings", pane = 205 } }, nil)
	eq(rfLive.active, true, "review_findings returns active=true for mounted MR block")
	eq(#rfLive.findings, 1, "review_findings returns active MR findings")
	eq(rfLive.findings[1].id, "f-10", "review_findings returns exact finding item")
	eq(rfLive.mrIid, 42, "review_findings returns active mrIid")
	eq(rfLive.mergeBaseSha, "aaaa1111", "review_findings returns mergeBaseSha")
	eq(rfLive.headSha, "bbbb2222", "review_findings returns headSha")
	eq(rfLive.repo, "/tmp/repo", "review_findings returns repo root")
	truthy(type(rfLive.source) == "table" and rfLive.source.kind == "range", "review_findings builds range source")
	truthy(type(rfLive.mrReview) == "table" and #rfLive.mrReview.discussions == 1, "review_findings includes mrReview metadata")

	local faOpen = rt.handleMessage({
		data = {
			op = "workstation.finding_action",
			action = "openFinding",
			findingId = "f-10",
			path = "src/a.luau",
			pane = 205,
		},
	}, nil)
	eq(faOpen.handled, true, "finding_action openFinding handled live")
	eq(faOpen.action, "open_finding", "finding_action normalizes open_finding")
	eq(mrState.mrPanel.findingActionMenuFor, "f-10", "finding_action focuses finding in MR panel")
	eq(mrState.mrPanel.selectedDiffFile, "src/a.luau", "finding_action selects finding file")

	local faAdopt = rt.handleMessage({
		data = {
			op = "workstation.finding_action",
			action = "adopt_finding",
			findingId = "f-10",
			mrIid = 42,
			pane = 205,
		},
	}, nil)
	eq(faAdopt.handled, true, "finding_action adopt_finding handled live")
	eq(mrState.mrData.findings[1].adopted, true, "adopt_finding marks finding adopted in MR state")

	local miDisc = rt.handleMessage({
		data = {
			op = "workstation.mr_annotation_intent",
			intent = { intent = "open_mr_discussion", action = "openDiscussion", kind = "discussion", discussionId = "d-99", mrIid = 42, path = "src/a.luau" },
			action = "openDiscussion",
			kind = "discussion",
			discussionId = "d-99",
			mrIid = 42,
			path = "src/a.luau",
		},
	}, nil)
	eq(miDisc.handled, true, "mr_annotation_intent discussion intent handled live")
	eq(miDisc.action, "open_mr_discussion", "mr_annotation_intent returns normalized discussion action")
	eq(mrState.mrPanel.selectedDiscussionId, "d-99", "mr_annotation_intent updates selectedDiscussionId")
	truthy(cxMr.renderCalls >= 3, "live review IPC actions trigger block renders")

	rt.blockDef.unmount(mrState, cxMr)
end

-- 4. Active-tab model slicing in blockDef.model: omits MR diff leaves & inactive collections on non-MR tabs, emits 1 MR leaf on MR tab.
do
	local bf = makeMockBridgeFactory()
	local rt = hostRuntime.create({
		getenv = function(k)
			if k == "WORKSTATION_CORE_SOCKET" then return "/tmp/slice.sock" end
			return nil
		end,
		kv = { get = function() return nil end, set = function() end },
		now = function() return 3000 end,
		setTimer = function(_ms, _fn) return { cancel = function() end } end,
		cancelTimer = function() end,
		bridgeClient = bf,
	})
	local cx = makeCx(201)
	local st = rt.blockDef.init(cx, {}, nil)
	st.nativeLeaves = { ["custom-non-mr"] = { kind = "text", text = "keep" } }
	st.mrData = {
		projects = { { id = "1", name = "repo" } },
		mrs = { { iid = 11, title = "Huge MR" } },
		mr = { iid = 11, title = "Huge MR" },
		files = {
			{ newPath = "a.rs", path = "a.rs", patch = "+a", nativeToken = "mr-tok-1" },
			{ newPath = "b.rs", path = "b.rs", patch = "+b", nativeToken = "mr-tok-2" },
			{ newPath = "c.rs", path = "c.rs", patch = "+c", nativeToken = "mr-tok-3" },
		},
		nativeLeaves = {
			["mr-tok-1"] = { kind = "diff", text = "+a", lang = "diff" },
			["mr-tok-2"] = { kind = "diff", text = "+b", lang = "diff" },
		},
		ciJobs = { { id = "j1" } },
		pipelines = { { id = "p1" } },
		discussions = { { id = "d1" } },
		findings = { { id = "f1" } },
	}
	st.mrPanel.selectedDiffFile = "a.rs"
	st.missionLedger = { taskId = "t1", steps = { "s1" } }
	st.evidence = { { id = "ev1" } }
	st.resourcesData = { pools = { "p1" } }

	-- Non-MR tab ("launch"): 0 MR diff leaves, MR collections and inactive tab payloads omitted, shared shell preserved.
	st.activeTab = "launch"
	st.selectedTab = "launch"
	local launchModel = rt.blockDef.model(st, cx)
	eq(launchModel.mountKind, "block", "launch model keeps mountKind")
	eq(launchModel.activeTab, "launch", "launch model keeps activeTab")
	truthy(type(launchModel.nativeLeaves) == "table", "launch model keeps nativeLeaves table")
	truthy(launchModel.nativeLeaves["custom-non-mr"] ~= nil, "launch model preserves non-MR nativeLeaves")
	eq(launchModel.nativeLeaves["mr-tok-1"], nil, "launch model omits MR diff leaf 1")
	eq(launchModel.nativeLeaves["mr-tok-2"], nil, "launch model omits MR diff leaf 2")
	eq(launchModel.files, nil, "launch model omits MR files")
	eq(launchModel.mrs, nil, "launch model omits MR list")
	eq(launchModel.projects, nil, "launch model omits MR projects")
	eq(launchModel.ciJobs, nil, "launch model omits MR ciJobs")
	eq(launchModel.discussions, nil, "launch model omits MR discussions")
	eq(launchModel.findings, nil, "launch model omits MR findings")
	eq(launchModel.missionLedger, nil, "launch model omits detail missionLedger")
	eq(launchModel.evidence, nil, "launch model omits evidence collection")
	eq(launchModel.resourcesData, nil, "launch model omits pool resourcesData")
	truthy(type(launchModel.launchForm) == "table", "launch model includes launchForm")
	truthy(type(launchModel.tasks) == "table", "launch model keeps shared tasks for rail")
	truthy(type(launchModel.gates) == "table", "launch model keeps shared gates for rail")
	truthy(type(launchModel.attentionItems) == "table", "launch model keeps shared attentionItems for rail")

	-- MR tab: emits MR fields and ONLY the single selected MR diff leaf (+ non-MR leaf).
	st.activeTab = "mr"
	st.selectedTab = "mr"
	local mrModelOut = rt.blockDef.model(st, cx)
	truthy(type(mrModelOut.files) == "table" and #mrModelOut.files == 3, "mr model includes files")
	truthy(mrModelOut.nativeLeaves["mr-tok-1"] ~= nil, "mr model includes selected MR diff leaf")
	eq(mrModelOut.nativeLeaves["mr-tok-2"], nil, "mr model omits unselected MR diff leaf")
	truthy(mrModelOut.nativeLeaves["custom-non-mr"] ~= nil, "mr model preserves non-MR leaf")
	eq(mrModelOut.launchForm, nil, "mr model omits launchForm")
	eq(mrModelOut.missionLedger, nil, "mr model omits missionLedger")

	rt.blockDef.unmount(st, cx)
end

-- 5. workstation.mission_summary: 0 RPCs with hydrated mounted pane; cold path coalesces overlapping calls, reuses task.list gates, and caches for 5s TTL.
do
	local nowMs = 10000
	local bf = makeMockBridgeFactory()
	local rt = hostRuntime.create({
		getenv = function(k)
			if k == "WORKSTATION_CORE_SOCKET" then return "/tmp/summary.sock" end
			return nil
		end,
		kv = { get = function() return nil end, set = function() end },
		now = function() return nowMs end,
		setTimer = function(_ms, _fn) return { cancel = function() end } end,
		cancelTimer = function() end,
		bridgeClient = bf,
	})

	-- Cold path (no mounted block): queue task.list asynchronously to test single-flight coalescing + gates reuse.
	rt.ensureRuntime()
	local bridge = bf.created[1]
	local pendingTaskList = {}
	local taskListCalls = 0
	local gateListCalls = 0
	bridge.responder = function(method, _params, cb)
		if method == "task.list" then
			taskListCalls += 1
			table.insert(pendingTaskList, cb)
			return true
		elseif method == "gate.list" then
			gateListCalls += 1
			cb({ gates = {} }, nil)
			return true
		end
		return false
	end

	local r1, r2 = {}, {}
	rt.handleMessage({ data = { op = "workstation.mission_summary" }, reply = function(_s, v) table.insert(r1, v) end }, nil)
	rt.handleMessage({ data = { op = "workstation.mission_summary" }, reply = function(_s, v) table.insert(r2, v) end }, nil)
	eq(taskListCalls, 1, "overlapping cold mission_summary calls coalesce to 1 task.list RPC")
	eq(gateListCalls, 0, "no gate.list RPC issued while task.list in-flight")

	pendingTaskList[1]({
		tasks = { { id = "t-cold", status = "running" } },
		gates = { { id = "g-cold", status = "open" } },
	}, nil)
	eq(gateListCalls, 0, "gates returned by task.list reused without calling gate.list")
	eq(#r1, 1, "first waiter received coalesced summary")
	eq(#r2, 1, "second waiter received coalesced summary")
	eq(r1[1].tasks[1].id, "t-cold", "waiter 1 got task")
	eq(r2[1].gates[1].id, "g-cold", "waiter 2 got gate")

	-- Within 5000ms TTL: served from cache with 0 additional RPCs.
	nowMs += 3000
	local r3 = {}
	rt.handleMessage({ data = { op = "workstation.mission_summary" }, reply = function(_s, v) table.insert(r3, v) end }, nil)
	eq(taskListCalls, 1, "mission_summary within 5s TTL served from cache without RPC")
	eq(#r3, 1, "cached summary replied immediately")
	eq(r3[1].tasks[1].id, "t-cold", "cached summary has expected task")

	-- After 5000ms TTL expires: triggers a fresh task.list RPC.
	nowMs += 3000
	local r4 = {}
	rt.handleMessage({ data = { op = "workstation.mission_summary" }, reply = function(_s, v) table.insert(r4, v) end }, nil)
	eq(taskListCalls, 2, "mission_summary after 5s TTL refreshes via task.list")
	pendingTaskList[2]({ tasks = { { id = "t-fresh" } }, gates = {} }, nil)
	eq(r4[1].tasks[1].id, "t-fresh", "refreshed summary returned")

	-- Live hydrated block mounted: 0 Core RPCs even after TTL expires!
	bridge.responder = function(method, _params, cb)
		if method == "task.list" then
			taskListCalls += 1
			cb({ tasks = { { id = "t-live-pane" } }, gates = { { id = "g-live-pane", status = "open" } } }, nil)
			return true
		elseif method == "gate.list" then
			gateListCalls += 1
			cb({ gates = {} }, nil)
			return true
		end
		return false
	end
	local cx = makeCx(301)
	local liveState = rt.blockDef.init(cx, {}, nil)
	local reqCountBeforeSummary = #bridge.requests
	nowMs += 10000
	local rLive = {}
	rt.handleMessage({ data = { op = "workstation.mission_summary" }, reply = function(_s, v) table.insert(rLive, v) end }, nil)
	eq(#bridge.requests, reqCountBeforeSummary, "hydrated mounted pane serves mission_summary with 0 Core RPCs")
	eq(#rLive, 1, "live summary replied once")
	eq(rLive[1].tasks[1].id, "t-live-pane", "live summary returns store tasks")
	eq(rLive[1].gates[1].id, "g-live-pane", "live summary returns store gates")
	eq(rLive[1].bridgeConnected, true, "live summary reports bridgeConnected=true")
	rt.blockDef.unmount(liveState, cx)
end

return { ok = true }
