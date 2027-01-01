--!nonstrict
-- Task, workflow launch, mission ledger, workspace resources, navigation, and steer arbitration slice.

local helpers = require("./helpers")

local M = {}

function M.summarizeActivityEvent(ev): string
	if type(ev) ~= "table" then
		return tostring(ev)
	end
	local evType = tostring(ev.type or "event")
	local p = if type(ev.payload) == "table" then ev.payload else {}
	local prefixMap = {
		message_completed = "",
		message_delta = "",
		plan_updated = "计划 · ",
		tool_started = "工具 · ",
		tool_completed = "结果 · ",
		tool_progress = "进度 · ",
		gate_opened = "审批 · ",
		gate_resolved = "裁决 · ",
		prompt_sent = "指令 · ",
		turn_started = "回合 · ",
		turn_completed = "回合 · ",
	}
	local prefix = prefixMap[evType]
	if prefix == nil then
		prefix = tostring(evType) .. " · "
	end
	local text = nil
	if type(p.text) == "string" and p.text ~= "" then
		text = p.text
	elseif type(p.summary) == "string" and p.summary ~= "" then
		text = p.summary
	elseif type(p.toolName) == "string" then
		text = p.toolName
	elseif type(p.title) == "string" and p.title ~= "" then
		text = p.title
	else
		text = ""
	end
	text = string.gsub(text, "\n", " ")
	if text == "" then
		return string.sub(prefix:gsub("%s*·%s*$", ""), 1, 40)
	end
	return prefix .. string.sub(text, 1, 200)
end

function M.findTaskCwdLocal(state, taskId)
	for _, t in state.tasks or {} do
		if type(t) == "table" and tostring(t.id) == tostring(taskId) then
			if type(t.cwd) == "string" and t.cwd ~= "" then
				return t.cwd
			end
			if type(t.spec) == "table" and type(t.spec.cwd) == "string" and t.spec.cwd ~= "" then
				return t.spec.cwd
			end
		end
	end
	return nil
end

function M.create(ctx)
	local store = ctx.store
	local slice = {}
	local getenvFn = ctx.getenv or function(name)
		if tern ~= nil and type(tern.getenv) == "function" then
			return tern.getenv(name)
		end
		return nil
	end
	local processRunFn = ctx.processRun
		or (type(ctx.process) == "table" and type(ctx.process.run) == "function" and ctx.process.run)
		or function(argv, runOpts, cb)
			return tern.process.run(argv, runOpts, cb)
		end

	local overviewFetchAtByPane: { [any]: number } = {}
	local ledgerFetchAtByPane: { [any]: { [string]: number } } = {}

	local function resolvePaneKey(state, inst): any
		local targetInst = inst or (type(store.byState) == "table" and store.byState[state] or nil)
		if type(targetInst) == "table" and targetInst.key ~= nil then
			return targetInst.key
		end
		if state ~= nil then
			return state
		end
		return "__default__"
	end

	function slice.clearInstance(inst)
		if type(inst) ~= "table" then
			return
		end
		if inst.key ~= nil then
			overviewFetchAtByPane[inst.key] = nil
			ledgerFetchAtByPane[inst.key] = nil
		end
		if inst.state ~= nil then
			overviewFetchAtByPane[inst.state] = nil
			ledgerFetchAtByPane[inst.state] = nil
		end
	end

	local function fetchTaskActivity(state, taskId, threadId, inst)
		local function loadThreadEvents(tid)
			ctx.bridgeRequest("context.events", { threadId = tid, afterSeq = 0, limit = 200 }, function(res, _err)
				local list = (type(res) == "table" and type(res.events) == "table") and res.events or {}
				local out = {}
				local startIdx = math.max(1, #list - 19)
				for i = startIdx, #list do
					local ev = list[i]
					table.insert(out, { id = tostring(i), text = M.summarizeActivityEvent(ev) })
				end
				state.taskActivity = { taskId = tostring(taskId), threadId = tostring(tid), events = out }
				ctx.scheduleStateRender(state, inst)
			end)
		end

		if type(threadId) == "string" and threadId ~= "" then
			loadThreadEvents(threadId)
			return
		end

		ctx.bridgeRequest("thread.list", { taskId = tostring(taskId), limit = 5 }, function(res, _err)
			local threads = (type(res) == "table" and type(res.threads) == "table") and res.threads or {}
			local first = threads[1]
			local tid = type(first) == "table" and (first.id or first.threadId) or nil
			if tid ~= nil and tostring(tid) ~= "" then
				loadThreadEvents(tostring(tid))
			else
				state.taskActivity = { taskId = tostring(taskId), events = {} }
				ctx.scheduleStateRender(state, inst)
			end
		end)
	end

	local function spawnTernChatTab(cwd, threadId, onDone)
		local ternExe = getenvFn("WORKSTATION_TERN_BIN") or "/Applications/Tern.app/Contents/MacOS/tern"
		local agentId = getenvFn("WORKSTATION_FACADE_AGENT_ID") or "workstation-omp"
		local argv = { ternExe, "new", "tab", "--cwd", cwd, "--keep-open", "--", ternExe, "acp", agentId }
		if type(threadId) == "string" and threadId ~= "" then
			table.insert(argv, "--resume")
			table.insert(argv, threadId)
		end
		processRunFn(argv, { timeout_ms = 15000 }, function(r)
			local ok = r ~= nil and r.status == 0
			if onDone then
				onDone(ok, r and r.stderr or "")
			end
		end)
	end

	local function openChatForTask(state, taskId, inst)
		local cwd = M.findTaskCwdLocal(state, taskId)
		if cwd == nil or cwd == "" then
			local f = type(state.launchForm) == "table" and state.launchForm.cwd or nil
			cwd = (type(f) == "string" and f ~= "") and f or (getenvFn("PWD") or "/tmp")
		end
		local tid = nil
		local act = state.taskActivity
		if type(act) == "table" and tostring(act.taskId or "") == tostring(taskId) and type(act.threadId) == "string" then
			tid = act.threadId
		end
		local lr = state.launchResult
		if (tid == nil or tid == "") and type(lr) == "table" and tostring(lr.taskId or "") == tostring(taskId) and type(lr.threadId) == "string" then
			tid = lr.threadId
		end
		local function done(ok, stderrText)
			if not ok then
				ctx.safeToast(inst, "error", "Open chat failed", tostring(stderrText or ""))
			end
		end
		if tid ~= nil and tid ~= "" then
			spawnTernChatTab(cwd, tid, done)
			return
		end
		ctx.bridgeRequest("thread.list", { taskId = tostring(taskId), limit = 5 }, function(res, _err)
			local threads = (type(res) == "table" and type(res.threads) == "table") and res.threads or {}
			local first = threads[1]
			local found = type(first) == "table" and (first.id or first.threadId) or nil
			spawnTernChatTab(cwd, found ~= nil and tostring(found) or nil, done)
		end)
	end

	function slice.refreshOverviewAggregate(state, inst, force)
		local paneKey = resolvePaneKey(state, inst)
		local now = ctx.nowFn()
		local lastOverviewFetchAt = overviewFetchAtByPane[paneKey] or -100000
		if not force and now - lastOverviewFetchAt < 1500 then
			return
		end
		overviewFetchAtByPane[paneKey] = now
		ctx.bridgeRequest("workstation.overview", { limit = 100 }, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			if type(res.attention) == "table" and type(res.attention.items) == "table" then
				state.attentionItems = res.attention.items
				helpers.mergeActionDigestGates(state, state.attentionItems)
			end
			if type(res.missions) == "table" then
				state.overviewMissions = res.missions
			end
			for _, target in store.instances do
				if not target.closed then
					target.state.attentionItems = state.attentionItems
					target.state.overviewMissions = state.overviewMissions
					target.state.gates = state.gates
					ctx.scheduleRender(target)
				end
			end
		end)
	end

	function slice.refreshMissionLedger(state, inst, force)
		local tid = state.selectedTaskId
		if tid == nil or tostring(tid) == "" then
			return
		end
		local paneKey = resolvePaneKey(state, inst)
		local taskKey = tostring(tid)
		local byTask = ledgerFetchAtByPane[paneKey]
		if byTask == nil then
			byTask = {}
			ledgerFetchAtByPane[paneKey] = byTask
		end
		local now = ctx.nowFn()
		local lastLedgerFetchAt = byTask[taskKey] or -100000
		if not force and now - lastLedgerFetchAt < 800 then
			return
		end
		byTask[taskKey] = now
		ctx.bridgeRequest("workstation.mission", { taskId = taskKey }, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			state.missionLedger = res
			if type(res.openGates) == "table" then
				helpers.mergeActionDigestGates(state, res.openGates)
			end
			ctx.scheduleStateRender(state, inst)
		end)
	end

	function slice.refreshResourcesData(state, _inst)
		ctx.bridgeRequest("workstation.resources", {}, function(res, _err)
			if type(res) ~= "table" then
				return
			end
			state.resourcesData = res
			for _, target in store.instances do
				if not target.closed then
					target.state.resourcesData = res
					ctx.scheduleRender(target)
				end
			end
		end)
	end

	function slice.handleIntent(state, inst, intent, cx): boolean
		if intent.kind == "select_tab" then
			state.activeTab = intent.tab
			state.selectedTab = intent.tab
			inst.lastActiveTab = intent.tab
			ctx.renderNow(inst)
			if intent.tab == "pool" then
				slice.refreshResourcesData(state, inst)
			elseif intent.tab == "detail" then
				slice.refreshMissionLedger(state, inst, true)
			elseif intent.tab == "evidence" then
				if ctx.refreshEvidenceData then
					ctx.refreshEvidenceData(state, inst, true)
				end
			elseif intent.tab == "attention" or intent.tab == "overview" then
				slice.refreshOverviewAggregate(state, inst, true)
			end
			return true
		end

		if intent.kind == "select_task" then
			state.selectedTaskId = intent.taskId
			state.activeTab = "detail"
			state.selectedTab = "detail"
			inst.lastSelectedTaskId = intent.taskId
			inst.lastActiveTab = "detail"
			ctx.scheduleRender(inst)
			store:requestSnapshot(state, nil)
			fetchTaskActivity(state, intent.taskId, nil, inst)
			slice.refreshMissionLedger(state, inst, true)
			return true
		end

		if intent.kind == "launch_field" or intent.kind == "launch_choice" then
			local form = type(state.launchForm) == "table" and state.launchForm or { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" }
			form[intent.field] = intent.value
			state.launchForm = form
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "launch_reset" then
			local defaultDriver = "omp-rpc"
			if type(state.availableDrivers) == "table" then
				for _, drv in state.availableDrivers do
					if type(drv) == "table" and drv.available == true and type(drv.id) == "string" and drv.id ~= "" then
						defaultDriver = drv.id
						break
					end
				end
			end
			state.launchForm = { goal = "", cwd = "", mode = "workflow", driverKind = defaultDriver, isolationMode = "auto", autonomyProfile = "A2", verifyText = "" }
			state.launchResult = nil
			state.lastError = nil
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "launch_submit" then
			if state.launchBusy == true then
				return true
			end
			local form = type(state.launchForm) == "table" and state.launchForm or {}
			local goal = tostring(form.goal or ""):gsub("^%s+", ""):gsub("%s+$", "")
			if goal == "" then
				state.lastError = "请先输入任务目标 (Goal)"
				ctx.safeToast(inst, "error", "无法发起任务", "请先在任务目标输入框填写目标")
				ctx.scheduleRender(inst)
				return true
			end
			state.launchBusy = true
			state.lastError = nil
			store.rpcSeq = store.rpcSeq + 1
			local idem = "workstation-luau-" .. tostring(store.rpcSeq) .. "-" .. tostring(math.floor(ctx.nowFn()))
			local lmode = form.mode
			if lmode ~= "session" and lmode ~= "workflow" and lmode ~= "autonomy" then
				lmode = "autonomy"
			end
			local params = {
				goal = goal,
				title = string.sub(goal, 1, 60),
				mode = lmode,
				driverKind = (type(form.driverKind) == "string" and form.driverKind ~= "") and form.driverKind or "omp-rpc",
				isolationMode = type(form.isolationMode) == "string" and form.isolationMode or "auto",
				autonomyProfile = type(form.autonomyProfile) == "string" and form.autonomyProfile or "A2",
				idempotencyKey = idem,
			}
			if type(form.cwd) == "string" and form.cwd ~= "" then
				params.cwd = form.cwd
			end
			if type(form.verifyText) == "string" and form.verifyText ~= "" then
				local vcmds = {}
				for line in string.gmatch(form.verifyText, "[^\n;]+") do
					local t = line:gsub("^%s+", ""):gsub("%s+$", "")
					if t ~= "" then
						table.insert(vcmds, t)
					end
				end
				if #vcmds > 0 then
					params.verifyCommands = vcmds
				end
			end
			ctx.renderNow(inst)
			ctx.bridgeRequest("workstation.launch", params, function(res, err)
				state.launchBusy = false
				if err ~= nil then
					state.lastError = tostring(type(err) == "table" and (err.message or err.code) or err)
					ctx.safeToast(inst, "error", "Launch failed", state.lastError)
					ctx.scheduleRender(inst)
					return
				end
				state.launchResult = type(res) == "table" and res or nil
				if type(res) == "table" and res.taskId ~= nil then
					state.selectedTaskId = res.taskId
					state.activeTab = "detail"
					state.selectedTab = "detail"
					inst.lastActiveTab = "detail"
					store:requestSnapshot(state, nil)
					fetchTaskActivity(state, res.taskId, type(res.threadId) == "string" and res.threadId or nil, inst)
					slice.refreshMissionLedger(state, inst, true)
				end
				slice.refreshOverviewAggregate(state, inst, true)
				ctx.scheduleRender(inst)
			end)
			return true
		end

		if intent.kind == "open_chat" then
			openChatForTask(state, intent.taskId, inst)
			return true
		end

		if intent.kind == "set_filter" then
			state.filter = intent.value
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "route_action" then
			if type(ctx.buildRouteUrl) == "function" then
				local p = {}
				local raw = type(intent.rawParams) == "table" and intent.rawParams or {}
				local idPart = raw.idPart and tostring(raw.idPart) or ""
				local subPart = raw.subPart and tostring(raw.subPart) or ""
				if intent.action == "switch_harness" or intent.action == "open_chat" then
					if idPart ~= "" then p.taskId = idPart end
					if subPart ~= "" then p.threadId = subPart end
				else
					if idPart ~= "" then p.taskId = idPart end
					if subPart ~= "" then p.dir = subPart end
				end
				if state.selectedTaskId ~= nil and p.taskId == nil and intent.action ~= "switch_harness" and intent.action ~= "open_chat" then
					p.taskId = tostring(state.selectedTaskId)
				end
				local okUrl, routeUrl = pcall(ctx.buildRouteUrl, intent.action, p)
				if okUrl and type(routeUrl) == "string" and cx ~= nil and type(cx.open) == "function" then
					pcall(function()
						cx:open(routeUrl)
					end)
				end
			end
			return true
		end

		if intent.kind == "steer_field" then
			state.steerDraft = intent.value
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "steer_mode" then
			state.steerMode = intent.mode
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "steer_send" then
			local draft = tostring(state.steerDraft or ""):gsub("^%s+", ""):gsub("%s+$", "")
			if draft == "" or state.selectedTaskId == nil then
				state.steerNotice = "请先输入插话内容或选择任务"
				ctx.scheduleRender(inst)
				return true
			end
			local mode = state.steerMode or "auto"
			ctx.bridgeRequest("prompt.submit", { taskId = tostring(state.selectedTaskId), text = draft, mode = mode }, function(res, err)
				if err ~= nil then
					state.steerNotice = "插话失败：" .. tostring(type(err) == "table" and (err.message or err.code) or err)
				else
					state.steerDraft = ""
					local stTxt = type(res) == "table" and tostring(res.status or "accepted") or "accepted"
					state.steerNotice = "已送达 Core 插话仲裁（" .. stTxt .. "）"
					slice.refreshMissionLedger(state, inst, true)
				end
				ctx.scheduleRender(inst)
			end)
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "refresh_resources" then
			slice.refreshResourcesData(state, inst)
			return true
		end

		if intent.kind == "refresh_ledger" then
			slice.refreshMissionLedger(state, inst, true)
			return true
		end

		if intent.kind == "refresh" then
			store:requestSnapshot(state, nil)
			if ctx.refreshCapabilities then
				ctx.refreshCapabilities(state, inst, true)
			end
			if state.activeTab == "evidence" then
				if ctx.refreshEvidenceData then
					ctx.refreshEvidenceData(state, inst, true)
				end
			elseif state.activeTab == "pool" then
				slice.refreshResourcesData(state, inst)
			elseif state.activeTab == "detail" then
				slice.refreshMissionLedger(state, inst, true)
			else
				slice.refreshOverviewAggregate(state, inst, true)
			end
			return true
		end

		return false
	end

	return slice
end

return M
