--!nonstrict
-- Workbench window half: command/shortcut wiring, workbench:// link routes, sidebar/statusbar mounts,
-- and review finding annotations. Every handler stays non-blocking and within the 50ms window budget.

local commands = require("./window/commands")
local annotate = require("./window/annotate")
local openTask = require("./window/open-task")
local openCockpit = require("./window/open-cockpit")
local windowBridge = require("./src/window-bridge")

local tasksCache = {}
local gatesCache = {}
local summaryModel = windowBridge.buildSummaryModel({}, {})

local SIDEBAR_MOUNT_ID = "wb-mission-sidebar"
local STATUS_MOUNT_ID = "wb-mission-status"

local function safeGetCwd(cx): string?
	if type(cx) ~= "table" then
		return nil
	end
	local ok, cwd = pcall(function()
		if type(cx.session) == "table" and type(cx.session.focused) == "function" then
			local p = cx.session:focused()
			if type(p) == "table" and type(p.cwd) == "string" then
				return p.cwd
			end
		end
		return nil
	end)
	if ok and type(cwd) == "string" and cwd ~= "" then
		return cwd
	end
	return nil
end

local function lookupTaskCwd(taskId: string): string?
	for _, t in tasksCache do
		if type(t) == "table" and tostring(t.id) == tostring(taskId) and type(t.cwd) == "string" then
			return t.cwd
		end
	end
	return nil
end

local bridgeDeps = {
	decodeAnnotationClick = annotate.decodeAnnotationClick,
	toAnnotations = annotate.toAnnotations,
	openTask = function(cx, taskId)
		if type(cx) ~= "table" then
			return
		end
		local cwd = lookupTaskCwd(taskId) or safeGetCwd(cx)
		local opts: { [string]: any } = { agentId = tern.getenv("WB_DEFAULT_AGENT") or "omp" }
		if cwd ~= nil then
			opts.cwd = cwd
		end
		openTask.openTaskChatPane(cx, opts, nil, nil)
	end,
	openMr = function(cx, mrId)
		if type(cx) ~= "table" then
			return
		end
		pcall(function()
			cx:new_block("workbench.mission", { "mr:" .. tostring(mrId) }, "tab")
		end)
	end,
}

local function refreshSummaryMounts()
	pcall(tern.ui.update, SIDEBAR_MOUNT_ID, summaryModel)
	pcall(tern.ui.update, STATUS_MOUNT_ID, windowBridge.statusbarModel(summaryModel))
end

local function refreshSummaryFromHost(cx)
	windowBridge.sendToHost(cx, { op = "wb.mission_summary" }, function(answer, err)
		if err ~= nil or type(answer) ~= "table" then
			return
		end
		if type(answer.tasks) == "table" then
			tasksCache = answer.tasks
		end
		if type(answer.gates) == "table" then
			gatesCache = answer.gates
		end
		summaryModel = windowBridge.buildSummaryModel(tasksCache, gatesCache, nil)
		refreshSummaryMounts()
	end, 3000)
end

local function refreshAnnotationsForPane(cx, paneTarget)
	local paneId = paneTarget
	if paneId == nil and type(cx) == "table" and type(cx.session) == "table" and type(cx.session.focused) == "function" then
		local ok, p = pcall(function()
			return cx.session:focused()
		end)
		if ok and type(p) == "table" then
			paneId = p.pane or p.id
		end
	end

	windowBridge.sendToHost(cx, { op = "wb.review_findings" }, function(answer, err)
		if err ~= nil or type(answer) ~= "table" then
			return
		end
		local findings = type(answer.findings) == "table" and answer.findings or {}
		local repoRoot = answer.repo
		local source = answer.source
		pcall(windowBridge.applyFindingsToPane, cx, paneId, findings, repoRoot, source, bridgeDeps)
	end, 4000)
end

local regOk = pcall(function()
	commands.register(tern, {
		openMission = function(cx)
			if type(cx) ~= "table" then
				return nil
			end
			return cx:new_block("workbench.mission", nil, "tab")
		end,
		focusNextPendingGate = function(cx)
			if type(cx) ~= "table" then
				return nil
			end
			local firstGate = nil
			for _, g in gatesCache do
				if type(g) == "table" and tostring(g.status or "open") == "open" then
					firstGate = g
					break
				end
			end
			if firstGate and firstGate.taskId ~= nil then
				return cx:new_block("workbench.mission", { tostring(firstGate.taskId) }, "tab")
			end
			return cx:new_block("workbench.mission", nil, "tab")
		end,
		refreshAnnotations = function(cx)
			refreshAnnotationsForPane(cx, nil)
		end,
	})
end)
if not regOk then
	tern.log.debug("workbench window: command registration skipped")
end

pcall(tern.command, {
	id = "open_tsp_cockpit",
	title = "Workbench: Open TSP Cockpit",
	icon = "sparkle",
	run = function(cx)
		local entry = tern.getenv("WB_TSP_PANE_ENTRY") or "packages/tsp-panes/dist/runtime.js"
		pcall(openCockpit.openCockpit, cx, { paneKind = "cockpit", cwd = safeGetCwd(cx), entryScript = entry })
	end,
})

pcall(tern.command, {
	id = "open_tsp_mission",
	title = "Workbench: Open TSP Mission Pane",
	icon = "columns",
	run = function(cx)
		local entry = tern.getenv("WB_TSP_PANE_ENTRY") or "packages/tsp-panes/dist/runtime.js"
		pcall(openCockpit.openCockpit, cx, { paneKind = "mission", cwd = safeGetCwd(cx), entryScript = entry })
	end,
})

local chord = (tern.runtime and tern.runtime.os == "macos") and "cmd+alt+shift+m" or "ctrl+alt+shift+m"
pcall(tern.bind, chord, "plugin.workbench.open_mission")

pcall(tern.route.link, function(link, cx)
	local ok, decision = pcall(windowBridge.handleRouteLink, cx, link, bridgeDeps)
	if ok and type(decision) == "table" then
		return decision
	end
	return nil
end)

pcall(tern.ui.mount, SIDEBAR_MOUNT_ID, {
	ui = "main",
	slot = "sidebar.panel",
	model = { activeTab = "overview", tasks = summaryModel.activeTasks, gates = {}, pendingGateCount = summaryModel.pendingGateCount },
	event = function(ev)
		local actionEv = type(ev) == "table" and ev or {}
		local rowTaskId = string.match(tostring(actionEv.key or ""), "^task%-row%-(.+)$")
		if rowTaskId and (actionEv.ev == "click" or actionEv.ev == "select") then
			pcall(tern.ui.update, SIDEBAR_MOUNT_ID, {
				activeTab = "overview",
				tasks = summaryModel.activeTasks,
				gates = {},
				selectedTaskId = rowTaskId,
				pendingGateCount = summaryModel.pendingGateCount,
			})
		end
	end,
})

pcall(tern.ui.mount, STATUS_MOUNT_ID, {
	ui = "main",
	slot = "statusbar.widget",
	model = windowBridge.statusbarModel(summaryModel),
})

pcall(tern.on, "annotation", function(ev, cx)
	local ok, handled = pcall(windowBridge.handleAnnotationEvent, cx, ev, bridgeDeps)
	if ok and handled == true then
		return true
	end
	return nil
end)

pcall(tern.on, "review_changed", function(ev, cx)
	pcall(refreshAnnotationsForPane, cx, type(ev) == "table" and ev.pane or nil)
end)

pcall(tern.on, "git_changed", function(_ev, cx)
	pcall(refreshAnnotationsForPane, cx, nil)
end)

pcall(tern.on, "window_start", function(cx)
	pcall(refreshSummaryFromHost, cx)
	pcall(refreshSummaryMounts)
end)
