--!nonstrict
-- Detail tab: task summary, workflow stage spine, objective/activity cards and execution facts.

local M = {}

local function findSelectedTask(m)
	local tasks = m.tasks or {}
	if m.selectedTask ~= nil and type(m.selectedTask) == "table" then
		return m.selectedTask
	end
	local wanted = m.selectedTaskId ~= nil and tostring(m.selectedTaskId) or nil
	for _, t in tasks do
		if type(t) == "table" and wanted ~= nil and tostring(t.id) == wanted then
			return t
		end
	end
	return nil
end

local function formatCost(cost): string
	if type(cost) ~= "table" then
		return "暂无记录"
	end
	if cost.label ~= nil then
		return tostring(cost.label)
	end
	local parts = {}
	if tonumber(cost.usd) ~= nil then
		table.insert(parts, string.format("$%.4f", tonumber(cost.usd) :: number))
	end
	if tonumber(cost.tokens) ~= nil then
		table.insert(parts, tostring(math.floor(tonumber(cost.tokens) :: number)) .. " tokens")
	elseif tonumber(cost.inputTokens) ~= nil or tonumber(cost.outputTokens) ~= nil then
		local tin = tonumber(cost.inputTokens or 0) or 0
		local tout = tonumber(cost.outputTokens or 0) or 0
		table.insert(parts, tostring(math.floor(tin + tout)) .. " tokens")
	end
	if #parts == 0 then
		return "暂无记录"
	end
	return table.concat(parts, " / ")
end

local STAGES = {
	{ id = "intake", label = "理解" },
	{ id = "spec", label = "规格" },
	{ id = "plan", label = "计划" },
	{ id = "review_plan", label = "评审" },
	{ id = "provision", label = "工作区" },
	{ id = "write", label = "实现" },
	{ id = "verify", label = "验证" },
	{ id = "deliver", label = "交付" },
}

local function activeStageIndex(taskStatus)
	local s = tostring(taskStatus or ""):lower()
	if s == "ready" then return 1, "active"
	elseif s == "done" or s == "completed" or s == "succeeded" then return #STAGES + 1, "done"
	elseif s == "failed" then return 6, "bad"
	elseif s == "verifying" then return 7, "active"
	elseif s == "planning" then return 3, "active"
	elseif s == "waiting_gate" or s == "waiting_human" or s == "blocked" then return 6, "warn"
	elseif s == "running" or s == "in_progress" then return 6, "active"
	end
	return 0, "pending"
end

local function renderStageSpine(ui, task, taskId)
	ui.el("dt-pipeline-card", "dt-root", "section")
	ui.classes("dt-pipeline-card", "wb-card")
	ui.el("dt-pipeline-head", "dt-pipeline-card", "div")
	ui.classes("dt-pipeline-head", "wb-card-head")
	ui.el("dt-pipeline-title", "dt-pipeline-head", "h3")
	ui.classes("dt-pipeline-title", "wb-card-title")
	ui.text("dt-pipeline-title", "工作流阶段概览")
	ui.el("dt-pipeline-note", "dt-pipeline-head", "span")
	ui.classes("dt-pipeline-note", "wb-card-meta")
	ui.text("dt-pipeline-note", "按任务当前状态映射的阶段位置")

	if task == nil then
		return
	end
	local activeIdx, mode = activeStageIndex(task.status)
	ui.el("dt-stage-track", "dt-pipeline-card", "div")
	ui.classes("dt-stage-track", "wb-stage-track")
	for i, st in ipairs(STAGES) do
		local cls = "wb-stage-item"
		if mode == "done" or i < activeIdx then
			cls = cls .. " is-done"
		elseif i == activeIdx then
			if mode == "warn" then cls = cls .. " is-warn"
			elseif mode == "bad" then cls = cls .. " is-bad"
			else cls = cls .. " is-active" end
		end
		local k = "dt-stage-" .. st.id
		ui.el(k, "dt-stage-track", "div")
		ui.classes(k, cls)

		ui.el(k .. "-rail", k, "div")
		ui.classes(k .. "-rail", "wb-stage-rail")
		ui.el(k .. "-ll", k .. "-rail", "div")
		ui.classes(k .. "-ll", "wb-stage-line-left")
		ui.el(k .. "-dot", k .. "-rail", "div")
		ui.classes(k .. "-dot", "wb-stage-dot")
		ui.el(k .. "-lr", k .. "-rail", "div")
		ui.classes(k .. "-lr", "wb-stage-line-right")

		ui.el(k .. "-name", k, "div")
		ui.classes(k .. "-name", "wb-stage-name")
		ui.text(k .. "-name", st.label)
	end
end

local function renderBase(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local task = findSelectedTask(m)

	ui.el("dt-root", "", "section")
	ui.classes("dt-root", "wb-view wb-detail")

	if m.offline == true or m.bridgeConnected == false then
		ui.el("dt-offline", "dt-root", "p")
		ui.classes("dt-offline", "wb-alert wb-alert-warn")
		ui.text("dt-offline", "Core 未连接：以下详情可能不是最新状态。")
	end

	ui.el("dt-head", "dt-root", "div")
	ui.classes("dt-head", "wb-page-head")
	ui.el("dt-head-titles", "dt-head", "div")
	ui.classes("dt-head-titles", "wb-head-titles")
	ui.el("dt-title", "dt-head-titles", "h2")
	ui.classes("dt-title", "wb-page-title")
	ui.text("dt-title", task and tostring(task.title or task.goal or task.id) or "任务详情")
	ui.el("dt-sub", "dt-head-titles", "div")
	ui.classes("dt-sub", "wb-kv-row")
	if task ~= nil then
		local status = tostring(task.status or "ready")
		local tone = sh and sh.toneForStatus and sh.toneForStatus(status) or "muted"
		ui.el("dt-head-status", "dt-sub", "span")
		ui.classes("dt-head-status", "wb-badge tone-" .. tone)
		ui.text("dt-head-status", sh and sh.statusTextCn and sh.statusTextCn(status) or status)
		ui.el("dt-head-id", "dt-sub", "span")
		ui.classes("dt-head-id", "wb-card-meta wb-mono")
		ui.text("dt-head-id", tostring(task.id))
	end

	ui.el("dt-back-btn", "dt-head", "button")
	ui.attr("dt-back-btn", "type", "button")
	ui.classes("dt-back-btn", "wb-btn")
	ui.text("dt-back-btn", "返回总览")
	ui.bind("dt-back-btn", "click")

	renderStageSpine(ui, task, task and task.id or nil)

	if task == nil then
		ui.el("dt-empty-box", "dt-root", "div")
		ui.classes("dt-empty-box", "wb-empty-box")
		ui.el("dt-empty-title", "dt-empty-box", "div")
		ui.classes("dt-empty-title", "wb-empty-title")
		ui.text("dt-empty-title", "尚未选择任务")
		ui.el("dt-empty-desc", "dt-empty-box", "p")
		ui.classes("dt-empty-desc", "wb-empty-desc")
		ui.text("dt-empty-desc", "返回「任务总览」点击任意任务行，或新建一个任务查看运行详情。")
		ui.el("dt-empty-go", "dt-empty-box", "button")
		ui.attr("dt-empty-go", "type", "button")
		ui.classes("dt-empty-go", "wb-btn wb-btn-primary")
		ui.text("dt-empty-go", "查看任务总览")
		ui.bind("dt-empty-go", "click")
	end

	-- Build both columns into dt-grid; dt-plan and dt-plan-p* live in the left column.
	ui.el("dt-body-grid", "dt-root", "div")
	ui.classes("dt-body-grid", "wb-detail-grid")
	ui.el("dt-left-col", "dt-body-grid", "div")
	ui.classes("dt-left-col", "wb-stack wb-detail-left")
	ui.el("dt-right-col", "dt-body-grid", "div")
	ui.classes("dt-right-col", "wb-stack wb-detail-right")

	-- Left: objective + session/activity + plan
	ui.el("dt-goal-card", "dt-left-col", "section")
	ui.classes("dt-goal-card", "wb-card")
	ui.el("dt-goal-label", "dt-goal-card", "h3")
	ui.classes("dt-goal-label", "wb-card-title")
	ui.text("dt-goal-label", "任务目标")

	local taskSpec = (task and type(task.spec) == "table") and task.spec or {}
	local goalText = tostring(m.goal or (task and (task.objective or task.goal or task.prompt or taskSpec.objective)) or "")
	ui.el("dt-goal", "dt-goal-card", "p")
	ui.classes("dt-goal", "wb-prose")
	ui.text("dt-goal", goalText ~= "" and goalText or "该任务未填写目标描述。")

	ui.el("dt-session-card", "dt-left-col", "section")
	ui.classes("dt-session-card", "wb-card")
	ui.el("dt-session-title", "dt-session-card", "h3")
	ui.classes("dt-session-title", "wb-card-title")
	ui.text("dt-session-title", "运行会话与最近活动")

	if task ~= nil then
		local taskId = tostring(task.id)
		ui.el("dt-session-actions", "dt-session-card", "div")
		ui.classes("dt-session-actions", "wb-btn-row")
		local chatKey = "task-chat:" .. taskId
		ui.el(chatKey, "dt-session-actions", "button")
		ui.attr(chatKey, "type", "button")
		ui.classes(chatKey, "wb-btn wb-btn-primary")
		ui.text(chatKey, "在 Tern 聊天窗打开会话")
		ui.bind(chatKey, "click")

		local act = m.taskActivity
		ui.el("dt-activity-list", "dt-session-card", "div")
		ui.classes("dt-activity-list", "wb-activity-list")
		if type(act) == "table" and type(act.events) == "table" and #act.events > 0 then
			for i, ev in ipairs(act.events) do
				local rowKey = "dt-act-row-" .. tostring(i)
				ui.el(rowKey, "dt-activity-list", "div")
				ui.classes(rowKey, "wb-activity-row")
				ui.el(rowKey .. "-i", rowKey, "span")
				ui.classes(rowKey .. "-i", "wb-activity-idx")
				ui.text(rowKey .. "-i", tostring(i))
				ui.el(rowKey .. "-t", rowKey, "span")
				ui.classes(rowKey .. "-t", "wb-activity-text")
				ui.text(rowKey .. "-t", tostring(type(ev) == "table" and ev.text or ev))
			end
		else
			ui.el("dt-act-none", "dt-activity-list", "p")
			ui.classes("dt-act-none", "wb-field-hint")
			ui.text("dt-act-none", "该任务暂未产生会话事件。你可以点击上方按钮打开原生会话继续对话。")
		end
	end

	ui.el("dt-plan-card", "dt-left-col", "section")
	ui.classes("dt-plan-card", "wb-card")
	ui.el("dt-plan-title", "dt-plan-card", "h3")
	ui.classes("dt-plan-title", "wb-card-title")
	ui.text("dt-plan-title", "计划步骤")
	ui.el("dt-plan", "dt-plan-card", "div")
	ui.classes("dt-plan", "wb-kv-list")
	local plan = m.plan or {}
	local planCount = math.min(#plan, 50)
	if planCount == 0 then
		ui.el("dt-plan-empty", "dt-plan", "p")
		ui.classes("dt-plan-empty", "wb-field-hint")
		ui.text("dt-plan-empty", "当前还没有已发布的计划步骤。")
	end
	for i = 1, planCount do
		local step = plan[i]
		local sTable = if type(step) == "table" then step else { text = step }
		local stepId = tostring(sTable.id or i)
		local sKey = "dt-plan-" .. stepId
		ui.el(sKey, "dt-plan", "div")
		ui.classes(sKey, "wb-plan-row")
		ui.el(sKey .. "-t", sKey, "span")
		ui.text(sKey .. "-t", tostring(sTable.title or sTable.name or sTable.summary or stepId))
		if sTable.status ~= nil then
			local st = tostring(sTable.status)
			local tone = sh and sh.toneForStatus and sh.toneForStatus(st) or "muted"
			ui.el(sKey .. "-s", sKey, "span")
			ui.classes(sKey .. "-s", "wb-badge tone-" .. tone)
			ui.text(sKey .. "-s", sh and sh.statusTextCn and sh.statusTextCn(st) or st)
		end
	end

	-- Right: facts card
	ui.el("dt-facts-card", "dt-right-col", "section")
	ui.classes("dt-facts-card", "wb-card")
	ui.el("dt-facts-title", "dt-facts-card", "h3")
	ui.classes("dt-facts-title", "wb-card-title")
	ui.text("dt-facts-title", "执行信息")

	local cwdText = tostring((task and task.cwd) or taskSpec.cwd or "未指定")
	sh.kvRow(ui, "dt-kv-cwd", "dt-facts-card", "工程目录", cwdText, true)

	ui.el("dt-cost", "dt-facts-card", "div")
	ui.classes("dt-cost", "wb-kv-row")
	ui.el("dt-cost-k", "dt-cost", "span")
	ui.classes("dt-cost-k", "wb-kv-k")
	ui.text("dt-cost-k", "累计成本")
	ui.el("dt-cost-v", "dt-cost", "span")
	ui.classes("dt-cost-v", "wb-kv-v")
	ui.text("dt-cost-v", formatCost(m.cost))

	local treeHash = tostring(m.treeHash or (task and task.treeHash) or "")
	local treeStatus = tostring(m.treeHashStatus or (task and task.treeHashStatus) or "unverified")
	ui.el("dt-treehash", "dt-facts-card", "div")
	ui.classes("dt-treehash", "wb-kv-row")
	ui.el("dt-treehash-k", "dt-treehash", "span")
	ui.classes("dt-treehash-k", "wb-kv-k")
	ui.text("dt-treehash-k", "TreeHash")
	ui.el("dt-treehash-v", "dt-treehash", "span")
	ui.classes("dt-treehash-v", "wb-kv-v wb-mono")
	ui.attr("dt-treehash", "data-status", treeStatus)
	ui.text("dt-treehash-v", treeHash ~= "" and treeHash or ("未计算 · " .. treeStatus))

	ui.el("dt-tip-card", "dt-right-col", "section")
	ui.classes("dt-tip-card", "wb-card")
	ui.el("dt-tip-title", "dt-tip-card", "h3")
	ui.classes("dt-tip-title", "wb-card-title")
	ui.text("dt-tip-title", "提示")
	ui.el("dt-tip-body", "dt-tip-card", "p")
	ui.classes("dt-tip-body", "wb-field-hint")
	ui.text("dt-tip-body", "在 Tern 原生聊天窗（wb-omp）中可以继续追问、纠正方向或处理权限审批弹窗；审批决定与 Mission Control 共享同一个 Core Gate。")
end

function M.render(ui: any, model: any, deps: any)
	renderBase(ui, model, deps)
end

return M
