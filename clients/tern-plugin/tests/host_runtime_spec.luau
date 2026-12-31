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

	local fa = rt.handleMessage({ data = { op = "workstation.finding_action" } }, nil)
	eq(fa.handled, false, "finding_action returns handled=false")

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
end

return { ok = true }
