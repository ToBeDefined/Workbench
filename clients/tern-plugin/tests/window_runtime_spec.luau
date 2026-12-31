--!nonstrict
-- Unit spec for window/window-runtime.luau:
-- command/keybind registration, workstation:// & tern-workstation:action/ route handling,
-- sidebar/statusbar summary refresh, omni modal wiring, and focus throttle.

local windowRuntime = require("../window/window-runtime")
local urlRoute = require("../src/url-route")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("WINDOW_RUNTIME_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("WINDOW_RUNTIME_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

local function makeFakeWindowEnv(osName)
	local state = {
		commands = {},
		binds = {},
		routes = {},
		mounts = {},
		updates = {},
		unmounts = {},
		events = {},
		widgets = {},
		gitLineItems = {},
		gitFileItems = {},
		kv = {},
		processRuns = {},
		nowMs = 10000,
	}
	local fakeTern = {
		runtime = { os = osName or "macos" },
		getenv = function(k)
			if k == "WORKSTATION_DEFAULT_AGENT" then return "omp" end
			return nil
		end,
		now = function() return state.nowMs end,
		log = { debug = function() end },
		kv = {
			get = function(k) return state.kv[k] end,
			set = function(k, v) state.kv[k] = v end,
		},
		process = {
			run = function(argv, opts, cb)
				table.insert(state.processRuns, { argv = argv, opts = opts })
				if type(cb) == "function" then
					cb({ status = 0, stdout = "", stderr = "" })
				end
			end,
		},
		command = function(spec)
			state.commands[spec.id] = spec
		end,
		bind = function(chord, cmdId)
			state.binds[cmdId] = chord
		end,
		route = {
			link = function(handler)
				table.insert(state.routes, handler)
			end,
		},
		ui = {
			mount = function(id, spec)
				state.mounts[id] = spec
			end,
			update = function(id, model)
				table.insert(state.updates, { id = id, model = model })
			end,
			unmount = function(id)
				table.insert(state.unmounts, id)
			end,
		},
		chrome = {
			widget = function(id, spec)
				state.widgets[id] = spec
			end,
		},
		git = {
			line_item = function(spec) table.insert(state.gitLineItems, spec) end,
			file_item = function(spec) table.insert(state.gitFileItems, spec) end,
		},
		on = function(name, handler)
			state.events[name] = handler
		end,
	}
	return fakeTern, state
end

local function makeWindowCx(hostResponder)
	local calls = {
		newBlocks = {},
		commands = {},
		toasts = {},
		hostSends = {},
	}
	local cx = {
		calls = calls,
		session = {
			focused = function(_self) return 7 end,
			pane = function(_self, _id)
				return { cwd = "/repo/workstation", title = "main", program = "zsh" }
			end,
			selection = function(_self, _id, _opts)
				return { text = "selected snippet" }
			end,
		},
		layout = {
			tab = function(_self, spec, opts)
				table.insert(calls.newBlocks, { kind = "layout.tab", spec = spec, opts = opts })
				return 99
			end,
		},
		new_block = function(_self, kind, args, how, opts)
			table.insert(calls.newBlocks, { kind = kind, args = args, how = how, opts = opts })
			return 55
		end,
		command = function(_self, id)
			table.insert(calls.commands, id)
		end,
		toast = function(_self, level, title, sub)
			table.insert(calls.toasts, { level = level, title = title, sub = sub })
		end,
		hosts = {
			send = function(_self, _target, payload, _opts)
				table.insert(calls.hostSends, payload)
				return {
					next = function(_aw, cb)
						if type(hostResponder) == "function" then
							hostResponder(payload, cb)
						end
					end,
				}
			end,
		},
	}
	return cx
end

-- 1. register() wires commands, macOS vs Linux keybindings, chrome widget, git items, routes, mounts, and events.
do
	local fakeTern, envState = makeFakeWindowEnv("macos")
	local rt = windowRuntime.create({ tern = fakeTern })
	rt.register()

	truthy(envState.commands["open_mission"] ~= nil, "registers open_mission command")
	truthy(envState.commands["next_pending_gate"] ~= nil, "registers next_pending_gate command")
	truthy(envState.commands["refresh_annotations"] ~= nil, "registers refresh_annotations command")
	truthy(envState.commands["open_omni"] ~= nil, "registers open_omni command")
	truthy(envState.commands["open_warroom_tab"] ~= nil, "registers open_warroom_tab command")
	truthy(envState.commands["open_cockpit_new_window"] ~= nil, "registers open_cockpit_new_window command")
	truthy(envState.commands["open_attention"] ~= nil, "registers open_attention command")

	eq(envState.binds["plugin.workstation.open_omni"], "ctrl+alt+space", "binds omni shortcut")
	eq(envState.binds["plugin.workstation.open_mission"], "cmd+alt+shift+m", "macOS binds cmd+alt+shift+m")
	eq(#envState.routes, 1, "registers link route handler")
	truthy(envState.mounts["workstation-mission-sidebar"] ~= nil, "mounts sidebar panel")
	truthy(envState.mounts["workstation-mission-status"] ~= nil, "mounts statusbar widget")
	truthy(envState.widgets["workstation-superagent"] ~= nil, "registers chrome widget")
	eq(#envState.gitLineItems, 1, "registers git line item")
	eq(#envState.gitFileItems, 1, "registers git file item")
	truthy(envState.events["window_start"] ~= nil and envState.events["focus"] ~= nil, "registers lifecycle events")

	-- Non-macOS uses ctrl+alt+shift+m.
	local linuxTern, linuxState = makeFakeWindowEnv("linux")
	windowRuntime.create({ tern = linuxTern }).register()
	eq(linuxState.binds["plugin.workstation.open_mission"], "ctrl+alt+shift+m", "non-macOS binds ctrl+alt+shift+m")
end

-- 2. Summary refresh updates sidebar/statusbar mounts, chrome widget, and open Omni modal connection state.
do
	local fakeTern, envState = makeFakeWindowEnv("macos")
	local rt = windowRuntime.create({ tern = fakeTern })
	rt.register()

	local cx = makeWindowCx(function(payload, cb)
		if payload.op == "workstation.mission_summary" and type(cb) == "function" then
			cb({
				tasks = { { id = "t-1", title = "Deploy", status = "running", cwd = "/repo/a" } },
				gates = { { id = "g-1", status = "open", taskId = "t-1" } },
				bridgeConnected = true,
			}, nil)
		end
	end)

	-- Open Omni modal first so we also verify connection state propagation.
	envState.commands["open_omni"].run(cx)
	truthy(envState.mounts["workstation-omni-modal"] ~= nil, "open_omni mounts omni modal via injected ui")
	eq(rt.isBridgeConnected(), true, "host summary response flips bridgeConnected=true")
	eq(rt.getSummaryModel().pendingGateCount, 1, "summaryModel tracks pendingGateCount")
	eq(rt.getOmniStateRef().model.bridgeConnected, true, "open Omni modal updated with bridgeConnected=true")

	local widgetOut = envState.widgets["workstation-superagent"].render(nil)
	eq(widgetOut.tone, "warn", "chrome widget uses warn tone when gates are pending")
	truthy(string.find(widgetOut.text, "1 待办", 1, true) ~= nil, "chrome widget shows pending count")

	-- focusNextPendingGate opens mission block focused on first open gate's taskId.
	envState.commands["next_pending_gate"].run(cx)
	eq(cx.calls.newBlocks[#cx.calls.newBlocks].args[1], "t-1", "next_pending_gate opens first open gate taskId")

	-- Focus refresh is throttled within 2000ms.
	local sendsBefore = #cx.calls.hostSends
	envState.nowMs = 10000
	rt.handleFocus({}, cx)
	eq(#cx.calls.hostSends, sendsBefore + 1, "first focus triggers summary refresh")
	envState.nowMs = 11000
	rt.handleFocus({}, cx)
	eq(#cx.calls.hostSends, sendsBefore + 1, "second focus within 2000ms is throttled")
	envState.nowMs = 12500
	rt.handleFocus({}, cx)
	eq(#cx.calls.hostSends, sendsBefore + 2, "focus after 2000ms refreshes summary")
end

-- 3. Route link handling for tern-workstation:action/... and sidebar row click.
do
	local fakeTern, envState = makeFakeWindowEnv("macos")
	local rt = windowRuntime.create({ tern = fakeTern })
	rt.register()
	local cx = makeWindowCx(nil)

	local routeUrl = urlRoute.buildRouteUrl("open_split", { taskId = "task_99", dir = "right" })
	local res = envState.routes[1]({ url = routeUrl }, cx)
	truthy(type(res) == "table" and res.handled == true, "tern-workstation route handled")
	eq(cx.calls.newBlocks[1].kind, "workstation.mission", "open_split creates mission block")
	eq(cx.calls.newBlocks[1].args[1], "task_99", "open_split forwards taskId")
	eq(cx.calls.newBlocks[1].how, "beside", "open_split opens beside")

	-- Sidebar row click updates sidebar model and opens split.
	rt.handleSidebarEvent({ key = "task-row-task_77", ev = "click" }, cx)
	eq(cx.calls.newBlocks[#cx.calls.newBlocks].args[1], "task_77", "sidebar row click opens split for task_77")
end

return { ok = true }
