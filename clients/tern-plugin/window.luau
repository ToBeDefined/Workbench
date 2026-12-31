--!nonstrict
-- Workstation window half: command/shortcut wiring, workstation:// link routes, sidebar/statusbar mounts,
-- and review finding annotations. Every handler stays non-blocking and within the 50ms window budget.

local commands = require("./window/commands")
local annotate = require("./window/annotate")
local openTask = require("./window/open-task")
local windowBridge = require("./src/window-bridge")
local m4MrReview = require("./window/m4_mr_review")
local launcher = require("./window/launcher")
local contextCollect = require("./window/context-collect")
local omniController = require("./window/omni-controller")
local urlRoute = require("./src/url-route")

local tasksCache = {}
local gatesCache = {}
local hostBridgeConnected = false
local hostLastError: string? = nil
local summaryModel = windowBridge.buildSummaryModel({}, {})
summaryModel.bridgeConnected = false
summaryModel.offline = true
local omniStateRef = { model = nil }

local SIDEBAR_MOUNT_ID = "workstation-mission-sidebar"
local STATUS_MOUNT_ID = "workstation-mission-status"
local statusbarModelWithKind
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
			if type(p) == "number" and type(cx.session.pane) == "function" then
				local info = cx.session:pane(p)
				if isObj(info) and type(info.cwd) == "string" and info.cwd ~= "" then
					return info.cwd
				end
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
		local opts: { [string]: any } = { agentId = tern.getenv("WORKSTATION_DEFAULT_AGENT") or "omp" }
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
			cx:new_block("workstation.mission", { "mr:" .. tostring(mrId) }, "tab")
		end)
	end,
}

local function refreshSummaryMounts()
	pcall(tern.ui.update, SIDEBAR_MOUNT_ID, summaryModel)
	pcall(tern.ui.update, STATUS_MOUNT_ID, statusbarModelWithKind())
end

local function updateOpenOmniConnection()
	if type(omniStateRef.model) == "table" then
		omniStateRef.model.bridgeConnected = hostBridgeConnected
		omniStateRef.model.offline = not hostBridgeConnected
		omniStateRef.model.lastError = hostLastError
		pcall(tern.ui.update, "workstation-omni-modal", omniStateRef.model)
	end
end

local function refreshSummaryFromHost(cx)
	windowBridge.sendToHost(cx, { op = "workstation.mission_summary" }, function(answer, err)
		if err ~= nil or type(answer) ~= "table" or answer.error ~= nil then
			hostBridgeConnected = false
			local errObj = (type(answer) == "table" and answer.error) or err
			if type(errObj) == "table" then
				hostLastError = tostring(errObj.message or errObj.code or "Core bridge unavailable")
			elseif errObj ~= nil then
				hostLastError = tostring(errObj)
			end
			summaryModel = windowBridge.buildSummaryModel(tasksCache, gatesCache, nil)
			summaryModel.bridgeConnected = false
			summaryModel.offline = true
			refreshSummaryMounts()
			updateOpenOmniConnection()
			return
		end
		if type(answer.tasks) == "table" then
			tasksCache = answer.tasks
		end
		if type(answer.gates) == "table" then
			gatesCache = answer.gates
		end
		hostBridgeConnected = answer.bridgeConnected == true
		hostLastError = (type(answer.lastError) == "string" and answer.lastError ~= "") and answer.lastError or nil
		summaryModel = windowBridge.buildSummaryModel(tasksCache, gatesCache, nil)
		summaryModel.bridgeConnected = hostBridgeConnected
		summaryModel.offline = not hostBridgeConnected
		refreshSummaryMounts()
		updateOpenOmniConnection()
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

	windowBridge.sendToHost(cx, { op = "workstation.review_findings" }, function(answer, err)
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
			return cx:new_block("workstation.mission", nil, "tab", { focus = true })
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
				return cx:new_block("workstation.mission", { tostring(firstGate.taskId) }, "tab")
			end
			return cx:new_block("workstation.mission", nil, "tab")
		end,
		refreshAnnotations = function(cx)
			refreshAnnotationsForPane(cx, nil)
		end,
	})
end)
if not regOk then
	tern.log.debug("workstation window: command registration skipped")
end

local function openChatWindowAction(cx: any, o: any): ()
	local opts = type(o) == "table" and o or {}
	local cwd = (type(opts.cwd) == "string" and opts.cwd ~= "") and opts.cwd or safeGetCwd(cx) or "."
	local placement = opts.placement or "tab"
	local threadId = opts.threadId ~= nil and tostring(opts.threadId) or nil
	local okB, argv = pcall(launcher.buildAcpDiscreteArgv, {
		agentId = "workstation-omp",
		cwd = cwd,
		threadId = threadId,
		placement = placement == "split" and "split" or "tab",
		dir = opts.dir or "right",
	})
	if not okB then
		if isObj(cx) and type(cx.toast) == "function" then
			pcall(function() cx:toast("error", "打开会话参数无效", tostring(argv)) end)
		end
		return
	end
	tern.process.run(argv, { timeout_ms = 15000 }, function(r: any)
		if (r == nil or r.status ~= 0) and isObj(cx) and type(cx.toast) == "function" then
			pcall(function() cx:toast("error", "打开会话失败", tostring(r and r.stderr or "")) end)
		end
	end)
end

local launcherDeps = {
	requestCoreRpc = windowBridge.requestCoreRpc,
	openChat = openChatWindowAction,
}

local function openOmniModal(cx: any, prefillGoal: string?, cwdOverride: string?, extraChips: any?): ()
	local info = contextCollect.collect(cx)
	local chips = {}
	if type(extraChips) == "table" then
		for _, c in ipairs(extraChips) do table.insert(chips, c) end
	end
	for _, c in ipairs(info.chips) do
		if #chips < 5 then table.insert(chips, c) end
	end
	local cwd = cwdOverride or ((info.cwd ~= "" and info.cwd) or safeGetCwd(cx) or "")
	omniController.open(cx, {
		goal = prefillGoal or "",
		cwd = cwd,
		chips = chips,
		bridgeConnected = hostBridgeConnected,
		offline = not hostBridgeConnected,
		lastError = hostLastError,
	}, {
		stateRef = omniStateRef,
		requestCoreRpc = windowBridge.requestCoreRpc,
		openWarroom = function(wcx: any, taskId: string, warCwd: string?)
			launcher.executeWindowAction(wcx, "open_warroom", { taskId = taskId, cwd = warCwd }, launcherDeps)
		end,
	})
	pcall(refreshSummaryFromHost, cx)
end

statusbarModelWithKind = function()
	local m = windowBridge.statusbarModel(summaryModel)
	m.mountKind = "statusbar"
	return m
end

pcall(tern.command, {
	id = "open_omni",
	title = "Workstation: Open Omni Composer",
	icon = "sparkle",
	run = function(cx)
		openOmniModal(cx, nil, nil, nil)
	end,
})

pcall(tern.command, {
	id = "open_warroom_tab",
	title = "Workstation: Open Mission Warroom Tab (3-pane)",
	icon = "columns",
	run = function(cx)
		local tid = tasksCache[1] and tostring(tasksCache[1].id) or nil
		launcher.executeWindowAction(cx, "open_warroom", { taskId = tid }, launcherDeps)
	end,
})

pcall(tern.command, {
	id = "open_cockpit_new_window",
	title = "Workstation: Open Cockpit in New Tern Window",
	icon = "sidebar",
	run = function(cx)
		launcher.executeWindowAction(cx, "open_new_window", { layout = "cockpit" }, launcherDeps)
	end,
})

pcall(tern.command, {
	id = "open_attention",
	title = "Workstation: Open Attention Inbox",
	icon = "inbox",
	run = function(cx)
		if isObj(cx) and type(cx.new_block) == "function" then
			pcall(function() cx:new_block("workstation.mission", nil, "tab") end)
		end
	end,
})

pcall(tern.bind, "ctrl+alt+space", "plugin.workstation.open_omni")

if type(tern.chrome) == "table" and type(tern.chrome.widget) == "function" then
	pcall(tern.chrome.widget, "workstation-superagent", {
		name = "Workstation",
		description = "Super-agent 进行中任务与待审批",
		icon = "sparkle",
		styles = { "text" },
		render = function(_pane)
			local pending = tonumber(summaryModel.pendingGateCount) or 0
			local active = tonumber(summaryModel.totalActive) or 0
			local cardRows = {}
			if pending > 0 then
				table.insert(cardRows, { label = "待审批", text = tostring(pending) .. " 项需裁决", tone = "warn" })
			end
			for i = 1, math.min(#tasksCache, 5) do
				table.insert(cardRows, { label = "任务", text = tostring(tasksCache[i].title or tasksCache[i].id):sub(1, 80) })
			end
			return {
				text = "WS " .. tostring(active) .. (pending > 0 and (" · " .. tostring(pending) .. " 待办") or ""),
				tone = pending > 0 and "warn" or "accent",
				title = "Workstation Super-agent",
				command = "plugin.workstation.open_attention",
				card = cardRows,
			}
		end,
	})
end

if type(tern.git) == "table" then
	if type(tern.git.line_item) == "function" then
		pcall(tern.git.line_item, {
			id = "workstation-omni-fix-lines",
			title = "交给 Workstation 修复选中代码…",
			icon = "sparkle",
			run = function(info: any, cx: any)
				if type(info) ~= "table" then return end
				local p = tostring(info.path or "")
				local fromL = tostring(info.from or 1)
				local toL = tostring(info.to or info.from or 1)
				openOmniModal(
					cx,
					"请检查并修复 " .. p .. " 第 " .. fromL .. "-" .. toL .. " 行附近的问题（diff 侧：" .. tostring(info.side or "new") .. "）。",
					tostring(info.root or ""),
					{ { label = p .. ":" .. fromL .. "-" .. toL } }
				)
			end,
		})
	end
	if type(tern.git.file_item) == "function" then
		pcall(tern.git.file_item, {
			id = "workstation-omni-fix-file",
			title = "交给 Workstation 处理此文件…",
			icon = "file",
			run = function(info: any, cx: any)
				if type(info) ~= "table" then return end
				local p = tostring(info.path or "")
				openOmniModal(
					cx,
					"请处理并改进文件 " .. p .. "（先分析上下文，实现后给出变更与验证结论）。",
					tostring(info.root or ""),
					{ { label = p } }
				)
			end,
		})
	end
end

local chord = (tern.runtime and tern.runtime.os == "macos") and "cmd+alt+shift+m" or "ctrl+alt+shift+m"
pcall(tern.bind, chord, "plugin.workstation.open_mission")

pcall(tern.route.link, function(link, cx)
	local url = isObj(link) and link.url or nil
	if type(url) == "string" then
		local okP, parsed = pcall(urlRoute.parseRouteUrl, url)
		if okP and type(parsed) == "table" then
			local okE, execErr = pcall(function()
				launcher.executeWindowAction(cx, parsed.action, parsed.params, launcherDeps)
			end)
			if not okE and isObj(cx) and type(cx.toast) == "function" then
				pcall(function() cx:toast("error", "Workstation 窗口动作失败", tostring(execErr)) end)
			end
			return { handled = true }
		end
	end
	local ok, decision = pcall(windowBridge.handleRouteLink, cx, link, bridgeDeps)
	if ok and type(decision) == "table" then
		return decision
	end
	return nil
end)

pcall(tern.ui.mount, SIDEBAR_MOUNT_ID, {
	ui = "main",
	slot = "sidebar.panel",
	model = { mountKind = "sidebar", activeTab = "overview", tasks = summaryModel.activeTasks, gates = {}, pendingGateCount = summaryModel.pendingGateCount, bridgeConnected = hostBridgeConnected, offline = not hostBridgeConnected },
	event = function(ev, cx)
		local actionEv = type(ev) == "table" and ev or {}
		local rowTaskId = string.match(tostring(actionEv.key or ""), "^task%-row%-(.+)$")
		if rowTaskId and (actionEv.ev == "click" or actionEv.ev == "select") then
			pcall(tern.ui.update, SIDEBAR_MOUNT_ID, {
				mountKind = "sidebar",
				activeTab = "overview",
				tasks = summaryModel.activeTasks,
				gates = {},
				selectedTaskId = rowTaskId,
				pendingGateCount = summaryModel.pendingGateCount,
			})
			if isObj(cx) then
				pcall(function()
					launcher.executeWindowAction(cx, "open_split", { taskId = rowTaskId, dir = "right" }, launcherDeps)
				end)
			end
		end
	end,
})

pcall(tern.ui.mount, STATUS_MOUNT_ID, {
	ui = "main",
	slot = "statusbar.widget",
	model = statusbarModelWithKind(),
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
			op = "workstation.mr_annotation_intent",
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
	pcall(launcher.consumePendingNewWindow, cx, nil)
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
