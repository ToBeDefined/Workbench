--!nonstrict
-- Workbench window half: command/shortcut wiring, workbench:// link routes, sidebar/statusbar mounts,
-- and review finding annotations. Every handler stays non-blocking and within the 50ms window budget.

local commands = require("./window/commands")
local annotate = require("./window/annotate")
local openTask = require("./window/open-task")
local openCockpit = require("./window/open-cockpit")
local windowBridge = require("./src/window-bridge")
local m4MrReview = require("./window/m4_mr_review")

local tasksCache = {}
local gatesCache = {}
local summaryModel = windowBridge.buildSummaryModel({}, {})

local SIDEBAR_MOUNT_ID = "wb-mission-sidebar"
local STATUS_MOUNT_ID = "wb-mission-status"
local mrReviewState: { [string]: any }? = nil
local lastMrAnnotateResult: { [string]: any }? = nil

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

local function safeGetCwd(cx): string?
	if not isObj(cx) then
		return nil
	end
	local ok, cwd = pcall(function()
		if isObj(cx.session) and type(cx.session.focused) == "function" then
			local p = cx.session:focused()
			if isObj(p) and type(p.cwd) == "string" then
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
		if not isObj(cx) then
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
		if not isObj(cx) then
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

local function applyMrReviewUpdate(cx, payload, paneTarget)
	if type(payload) ~= "table" or not isObj(cx) then
		return false
	end
	local nested = type(payload.mrReview) == "table" and payload.mrReview or (type(payload.mr) == "table" and payload.mr or nil)
	local rs: { [string]: any } = {}
	if type(nested) == "table" then
		for k, v in pairs(nested) do
			rs[k] = v
		end
	end
	rs.repo = rs.repo or rs.repoRoot or payload.repo or payload.repoRoot
	rs.mergeBaseSha = rs.mergeBaseSha or payload.mergeBaseSha or (type(rs.diffRefs) == "table" and rs.diffRefs.base_sha) or payload.baseSha
	rs.headSha = rs.headSha or payload.headSha or (type(rs.diffRefs) == "table" and rs.diffRefs.head_sha) or payload.sha
	rs.discussions = rs.discussions or payload.mrDiscussions or payload.discussions
	rs.findings = rs.findings or payload.mrFindings or payload.findings
	if type(rs.source) ~= "table" and type(payload.source) == "table" and payload.source.kind == "range" then
		rs.source = payload.source
		if rs.mergeBaseSha == nil then
			rs.mergeBaseSha = payload.source.oldest
		end
		if rs.headSha == nil then
			rs.headSha = payload.source.newest
		end
	end

	if rs.mergeBaseSha == nil or rs.headSha == nil then
		return false
	end
	mrReviewState = rs
	local spec: { [string]: any } = { pane = paneTarget or rs.pane or "@focused" }
	if rs.repo ~= nil then
		spec.repo = rs.repo
	end
	local ok, res = pcall(function()
		return m4MrReview.annotateMrOnPane(cx, spec, rs)
	end)
	if ok and type(res) == "table" then
		lastMrAnnotateResult = res
		return res.applied == true
	end
	return false
end

local function refreshAnnotationsForPane(cx, paneTarget)
	local paneId = paneTarget
	if paneId == nil and isObj(cx) and isObj(cx.session) and type(cx.session.focused) == "function" then
		local ok, p = pcall(function()
			return cx.session:focused()
		end)
		if ok and isObj(p) then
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
		if answer.mrReview ~= nil or answer.mr ~= nil or (answer.mergeBaseSha ~= nil and answer.headSha ~= nil) then
			pcall(applyMrReviewUpdate, cx, answer, paneId)
		end
	end, 4000)
end

local regOk = pcall(function()
	commands.register(tern, {
		openMission = function(cx)
			if type(cx) ~= "table" and type(cx) ~= "userdata" then
				return nil
			end
			return cx:new_block("workbench.mission", nil, "tab")
		end,
		focusNextPendingGate = function(cx)
			if type(cx) ~= "table" and type(cx) ~= "userdata" then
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

local function resolveTspLaunchConfig()
	local kvCfg = nil
	pcall(function()
		local v = tern.kv.get("localBridge")
		if type(v) == "table" then
			kvCfg = v
		end
	end)
	local entry = tern.getenv("WB_TSP_PANE_ENTRY")
	if type(entry) ~= "string" or entry == "" then
		entry = (kvCfg and type(kvCfg.tspEntry) == "string" and kvCfg.tspEntry ~= "") and kvCfg.tspEntry or "packages/tsp-panes/dist/runtime.js"
	end
	local socketPath = tern.getenv("WORKBENCH_CORE_SOCKET") or tern.getenv("WB_CORE_SOCKET")
	if type(socketPath) ~= "string" or socketPath == "" then
		socketPath = (kvCfg and type(kvCfg.socketPath) == "string") and kvCfg.socketPath or nil
	end
	return entry, socketPath
end

pcall(tern.command, {
	id = "open_tsp_cockpit",
	title = "Workbench: Open TSP Cockpit",
	icon = "sparkle",
	run = function(cx)
		local entry, socketPath = resolveTspLaunchConfig()
		pcall(openCockpit.openCockpit, cx, { paneKind = "cockpit", cwd = safeGetCwd(cx), entryScript = entry, socketPath = socketPath })
	end,
})

pcall(tern.command, {
	id = "open_tsp_mission",
	title = "Workbench: Open TSP Mission Pane",
	icon = "columns",
	run = function(cx)
		local entry, socketPath = resolveTspLaunchConfig()
		pcall(openCockpit.openCockpit, cx, { paneKind = "mission", cwd = safeGetCwd(cx), entryScript = entry, socketPath = socketPath })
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
	local okMr, mrIntent = pcall(function()
		return m4MrReview.handleAnnotationEvent(ev, lastMrAnnotateResult or mrReviewState or {}, cx)
	end)
	if okMr and type(mrIntent) == "table" then
		pcall(function()
			if isObj(cx) and type(cx.toast) == "function" then
				cx:toast("info", "MR annotation: " .. tostring(mrIntent.intent or mrIntent.action), tostring(mrIntent.path or ""))
			end
		end)
		pcall(windowBridge.sendToHost, cx, {
			op = "wb.mr_annotation_intent",
			intent = mrIntent,
			action = mrIntent.action,
			kind = mrIntent.kind,
			findingId = mrIntent.findingId,
			discussionId = mrIntent.discussionId,
			commentId = mrIntent.commentId,
			mrIid = mrIntent.mrIid,
			path = mrIntent.path,
			line = mrIntent.line,
		}, nil, 3000)
		return true
	end

	local ok, handled = pcall(windowBridge.handleAnnotationEvent, cx, ev, bridgeDeps)
	if ok and handled == true then
		return true
	end
	return nil
end)

pcall(tern.on, "review_changed", function(ev, cx)
	if type(ev) == "table" and (ev.mrReview ~= nil or ev.mr ~= nil or (ev.mergeBaseSha ~= nil and ev.headSha ~= nil)) then
		pcall(applyMrReviewUpdate, cx, ev, ev.pane)
	end
	pcall(refreshAnnotationsForPane, cx, type(ev) == "table" and ev.pane or nil)
end)

pcall(tern.on, "git_changed", function(_ev, cx)
	pcall(refreshAnnotationsForPane, cx, nil)
end)

pcall(tern.on, "window_start", function(cx)
	pcall(refreshSummaryFromHost, cx)
	pcall(refreshSummaryMounts)
end)

local lastSummaryFocusRefreshAt = 0
pcall(tern.on, "focus", function(_ev, cx)
	local now = (type(tern.now) == "function") and tern.now() or 0
	if now - lastSummaryFocusRefreshAt < 2000 then
		return
	end
	lastSummaryFocusRefreshAt = now
	pcall(refreshSummaryFromHost, cx)
end)
