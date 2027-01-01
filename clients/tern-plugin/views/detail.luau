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
	ui.classes("dt-pipeline-card", "workstation-card")
	ui.el("dt-pipeline-head", "dt-pipeline-card", "div")
	ui.classes("dt-pipeline-head", "workstation-card-head")
	ui.el("dt-pipeline-title", "dt-pipeline-head", "h3")
	ui.classes("dt-pipeline-title", "workstation-card-title")
	ui.text("dt-pipeline-title", "工作流阶段概览")
	ui.el("dt-pipeline-note", "dt-pipeline-head", "span")
	ui.classes("dt-pipeline-note", "workstation-card-meta")
	ui.text("dt-pipeline-note", "按任务当前状态映射的阶段位置")

	if task == nil then
		return
	end
	local activeIdx, mode = activeStageIndex(task.status)
	ui.el("dt-stage-track", "dt-pipeline-card", "div")
	ui.classes("dt-stage-track", "workstation-stage-track")
	for i, st in ipairs(STAGES) do
		local cls = "workstation-stage-item"
		local glyph = ""
		local statusText = "未开始"
		if mode == "done" or i < activeIdx then
			cls = cls .. " is-done"
			glyph = "✓"
			statusText = "已完成"
		elseif i == activeIdx then
			if mode == "warn" then
				cls = cls .. " is-warn"
				glyph = "!"
				statusText = "等待确认"
			elseif mode == "bad" then
				cls = cls .. " is-bad"
				glyph = "×"
				statusText = "失败"
			else
				cls = cls .. " is-active"
				glyph = "•"
				statusText = "进行中"
			end
		end
		local k = "dt-stage-" .. st.id
		ui.el(k, "dt-stage-track", "div")
		ui.classes(k, cls)
		if i == activeIdx then
			ui.attr(k, "aria-current", "step")
		end

		ui.el(k .. "-rail", k, "div")
		ui.classes(k .. "-rail", "workstation-stage-rail")
		ui.el(k .. "-ll", k .. "-rail", "div")
		ui.classes(k .. "-ll", "workstation-stage-line-left")
		ui.el(k .. "-dot", k .. "-rail", "div")
		ui.classes(k .. "-dot", "workstation-stage-dot")
		ui.el(k .. "-glyph", k .. "-dot", "span")
		ui.classes(k .. "-glyph", "workstation-stage-glyph")
		ui.attr(k .. "-glyph", "aria-hidden", "true")
		ui.text(k .. "-glyph", glyph)
		ui.el(k .. "-lr", k .. "-rail", "div")
		ui.classes(k .. "-lr", "workstation-stage-line-right")

		ui.el(k .. "-name", k, "div")
		ui.classes(k .. "-name", "workstation-stage-name")
		ui.text(k .. "-name", st.label)
		ui.el(k .. "-status", k, "span")
		ui.classes(k .. "-status", "workstation-sr-only")
		ui.text(k .. "-status", statusText)
	end
end

local function renderBase(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local task = findSelectedTask(m)

	ui.el("dt-root", "", "section")
	ui.classes("dt-root", "workstation-view workstation-detail")

	if m.offline == true or m.bridgeConnected == false then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "dt-offline", "dt-root", "Core 未连接：以下详情可能不是最新状态。", "status", "workstation-alert workstation-alert-warn")
		else
			ui.el("dt-offline", "dt-root", "p")
			ui.classes("dt-offline", "workstation-alert workstation-alert-warn")
			ui.attr("dt-offline", "role", "status")
			ui.text("dt-offline", "Core 未连接：以下详情可能不是最新状态。")
		end
	end

	ui.el("dt-head", "dt-root", "div")
	ui.classes("dt-head", "workstation-page-head")
	ui.el("dt-head-titles", "dt-head", "div")
	ui.classes("dt-head-titles", "workstation-head-titles")
	ui.el("dt-title", "dt-head-titles", "h2")
	ui.classes("dt-title", "workstation-page-title")
	ui.text("dt-title", task and tostring(task.title or task.goal or task.id) or "任务详情")
	ui.el("dt-sub", "dt-head-titles", "div")
	ui.classes("dt-sub", "workstation-kv-row")
	if task ~= nil then
		local status = tostring(task.status or "ready")
		local tone = sh and sh.toneForStatus and sh.toneForStatus(status) or "muted"
		ui.el("dt-head-status", "dt-sub", "span")
		ui.classes("dt-head-status", "workstation-badge tone-" .. tone)
		ui.text("dt-head-status", sh and sh.statusTextCn and sh.statusTextCn(status) or status)
		ui.el("dt-head-id", "dt-sub", "span")
		ui.classes("dt-head-id", "workstation-card-meta workstation-mono")
		ui.text("dt-head-id", tostring(task.id))
	end

	ui.el("dt-back-btn", "dt-head", "button")
	ui.attr("dt-back-btn", "type", "button")
	ui.classes("dt-back-btn", "workstation-btn")
	ui.text("dt-back-btn", "返回总览")
	ui.bind("dt-back-btn", "click")

	if task == nil then
		if sh and sh.emptyState then
			sh.emptyState(ui, "dt-empty-box", "dt-root", {
				titleKey = "dt-empty-title",
				title = "尚未选择任务",
				descKey = "dt-empty-desc",
				description = "返回「任务总览」点击任意任务行，或新建一个任务查看运行详情。",
				action = {
					key = "dt-empty-go",
					label = "查看任务总览",
					classes = "workstation-btn workstation-btn-primary",
				},
			})
		else
			ui.el("dt-empty-box", "dt-root", "div")
			ui.classes("dt-empty-box", "workstation-empty-box")
			ui.el("dt-empty-title", "dt-empty-box", "div")
			ui.classes("dt-empty-title", "workstation-empty-title")
			ui.text("dt-empty-title", "尚未选择任务")
			ui.el("dt-empty-desc", "dt-empty-box", "p")
			ui.classes("dt-empty-desc", "workstation-empty-desc")
			ui.text("dt-empty-desc", "返回「任务总览」点击任意任务行，或新建一个任务查看运行详情。")
			ui.el("dt-empty-go", "dt-empty-box", "button")
			ui.attr("dt-empty-go", "type", "button")
			ui.classes("dt-empty-go", "workstation-btn workstation-btn-primary")
			ui.text("dt-empty-go", "查看任务总览")
			ui.bind("dt-empty-go", "click")
		end
		return
	end

	renderStageSpine(ui, task, task.id)

	-- Build both columns into dt-grid; dt-plan and dt-plan-p* live in the left column.
	ui.el("dt-body-grid", "dt-root", "div")
	ui.classes("dt-body-grid", "workstation-detail-grid")
	ui.el("dt-left-col", "dt-body-grid", "div")
	ui.classes("dt-left-col", "workstation-stack workstation-detail-left")
	ui.el("dt-right-col", "dt-body-grid", "div")
	ui.classes("dt-right-col", "workstation-stack workstation-detail-right")

	-- Left: objective + session/activity + plan
	ui.el("dt-goal-card", "dt-left-col", "section")
	ui.classes("dt-goal-card", "workstation-card")
	ui.el("dt-goal-label", "dt-goal-card", "h3")
	ui.classes("dt-goal-label", "workstation-card-title")
	ui.text("dt-goal-label", "任务目标")

	local taskSpec = (task and type(task.spec) == "table") and task.spec or {}
	local goalText = tostring(m.goal or (task and (task.objective or task.goal or task.prompt or taskSpec.objective)) or "")
	ui.el("dt-goal", "dt-goal-card", "p")
	ui.classes("dt-goal", "workstation-prose")
	ui.text("dt-goal", goalText ~= "" and goalText or "该任务未填写目标描述。")

	ui.el("dt-session-card", "dt-left-col", "section")
	ui.classes("dt-session-card", "workstation-card")
	ui.el("dt-session-title", "dt-session-card", "h3")
	ui.classes("dt-session-title", "workstation-card-title")
	ui.text("dt-session-title", "运行会话与最近活动")

	if task ~= nil then
		local taskId = tostring(task.id)
		ui.el("dt-session-actions", "dt-session-card", "div")
		ui.classes("dt-session-actions", "workstation-btn-row")
		local chatKey = "task-chat:" .. taskId
		ui.el(chatKey, "dt-session-actions", "button")
		ui.attr(chatKey, "type", "button")
		ui.classes(chatKey, "workstation-btn workstation-btn-primary")
		ui.text(chatKey, "在 Tern 聊天窗打开会话")
		ui.bind(chatKey, "click")

		local act = m.taskActivity
		ui.el("dt-activity-list", "dt-session-card", "div")
		ui.classes("dt-activity-list", "workstation-activity-list")
		if type(act) == "table" and type(act.events) == "table" and #act.events > 0 then
			for i, ev in ipairs(act.events) do
				local rowKey = "dt-act-row-" .. tostring(i)
				ui.el(rowKey, "dt-activity-list", "div")
				ui.classes(rowKey, "workstation-activity-row")
				ui.el(rowKey .. "-i", rowKey, "span")
				ui.classes(rowKey .. "-i", "workstation-activity-idx")
				ui.text(rowKey .. "-i", tostring(i))
				ui.el(rowKey .. "-t", rowKey, "span")
				ui.classes(rowKey .. "-t", "workstation-activity-text")
				ui.text(rowKey .. "-t", tostring(type(ev) == "table" and ev.text or ev))
			end
		else
			ui.el("dt-act-none", "dt-activity-list", "p")
			ui.classes("dt-act-none", "workstation-field-hint")
			ui.text("dt-act-none", "该任务暂未产生会话事件。你可以点击上方按钮打开原生会话继续对话。")
		end
	end

	ui.el("dt-plan-card", "dt-left-col", "section")
	ui.classes("dt-plan-card", "workstation-card")
	ui.el("dt-plan-title", "dt-plan-card", "h3")
	ui.classes("dt-plan-title", "workstation-card-title")
	ui.text("dt-plan-title", "计划步骤")
	ui.el("dt-plan", "dt-plan-card", "div")
	ui.classes("dt-plan", "workstation-kv-list")
	local plan = m.plan or {}
	local planCount = math.min(#plan, 50)
	if planCount == 0 then
		ui.el("dt-plan-empty", "dt-plan", "p")
		ui.classes("dt-plan-empty", "workstation-field-hint")
		ui.text("dt-plan-empty", "当前还没有已发布的计划步骤。")
	end
	for i = 1, planCount do
		local step = plan[i]
		local sTable = if type(step) == "table" then step else { text = step }
		local stepId = tostring(sTable.id or i)
		local sKey = "dt-plan-" .. stepId
		ui.el(sKey, "dt-plan", "div")
		ui.classes(sKey, "workstation-plan-row")
		ui.el(sKey .. "-t", sKey, "span")
		ui.text(sKey .. "-t", tostring(sTable.title or sTable.name or sTable.summary or stepId))
		if sTable.status ~= nil then
			local st = tostring(sTable.status)
			local tone = sh and sh.toneForStatus and sh.toneForStatus(st) or "muted"
			ui.el(sKey .. "-s", sKey, "span")
			ui.classes(sKey .. "-s", "workstation-badge tone-" .. tone)
			ui.text(sKey .. "-s", sh and sh.statusTextCn and sh.statusTextCn(st) or st)
		end
	end

	-- Right: facts card
	ui.el("dt-facts-card", "dt-right-col", "section")
	ui.classes("dt-facts-card", "workstation-card")
	ui.el("dt-facts-title", "dt-facts-card", "h3")
	ui.classes("dt-facts-title", "workstation-card-title")
	ui.text("dt-facts-title", "执行信息")

	local cwdText = tostring((task and task.cwd) or taskSpec.cwd or "未指定")
	sh.kvRow(ui, "dt-kv-cwd", "dt-facts-card", "工程目录", cwdText, true)

	ui.el("dt-cost", "dt-facts-card", "div")
	ui.classes("dt-cost", "workstation-kv-row")
	ui.el("dt-cost-k", "dt-cost", "span")
	ui.classes("dt-cost-k", "workstation-kv-k")
	ui.text("dt-cost-k", "累计成本")
	ui.el("dt-cost-v", "dt-cost", "span")
	ui.classes("dt-cost-v", "workstation-kv-v")
	ui.text("dt-cost-v", formatCost(m.cost))

	local treeHash = tostring(m.treeHash or (task and task.treeHash) or "")
	local treeStatus = tostring(m.treeHashStatus or (task and task.treeHashStatus) or "unverified")
	ui.el("dt-treehash", "dt-facts-card", "div")
	ui.classes("dt-treehash", "workstation-kv-row")
	ui.el("dt-treehash-k", "dt-treehash", "span")
	ui.classes("dt-treehash-k", "workstation-kv-k")
	ui.text("dt-treehash-k", "TreeHash")
	ui.el("dt-treehash-v", "dt-treehash", "span")
	ui.classes("dt-treehash-v", "workstation-kv-v workstation-mono")
	ui.attr("dt-treehash", "data-status", treeStatus)
	ui.text("dt-treehash-v", treeHash ~= "" and treeHash or ("未计算 · " .. treeStatus))

	ui.el("dt-tip-card", "dt-right-col", "section")
	ui.classes("dt-tip-card", "workstation-card")
	ui.el("dt-tip-title", "dt-tip-card", "h3")
	ui.classes("dt-tip-title", "workstation-card-title")
	ui.text("dt-tip-title", "提示")
	ui.el("dt-tip-body", "dt-tip-card", "p")
	ui.classes("dt-tip-body", "workstation-field-hint")
	ui.text("dt-tip-body", "在 Tern 原生聊天窗（workstation-omp）中可以继续追问、纠正方向或处理权限审批弹窗；审批决定与 Mission Control 共享同一个 Core Gate。")
end

local HYP_STATUS = {
	proposed = { text = "提议", tone = "accent" },
	testing = { text = "验证中", tone = "live" },
	supported = { text = "已证实", tone = "ok" },
	rejected = { text = "已证伪", tone = "bad" },
}

local VER_STATUS_CN = {
	passed = { text = "验收通过", tone = "ok" },
	failed = { text = "验收未过", tone = "bad" },
	infrastructure_error = { text = "基础设施故障", tone = "warn" },
	anti_cheat_rejected = { text = "防篡改拦截", tone = "bad" },
	skipped_no_oracle = { text = "无 Oracle 豁免", tone = "muted" },
}

local function renderCockpitExtras(ui, model, deps)
	local m = type(model) == "table" and model or {}
	local ledger = type(m.missionLedger) == "table" and m.missionLedger or {}
	local task = findSelectedTask(m)
	local taskId = task and tostring(task.id) or (m.selectedTaskId and tostring(m.selectedTaskId) or nil)
	if taskId == nil then
		return
	end

	ui.el("dt-cockpit-extra", "dt-root", "div")
	ui.classes("dt-cockpit-extra", "workstation-view workstation-cockpit-extra")

	if taskId ~= nil then
		local threadId = nil
		if type(ledger.bindings) == "table" and type(ledger.bindings[1]) == "table" and ledger.bindings[1].threadId ~= nil then
			threadId = tostring(ledger.bindings[1].threadId)
		end
		if threadId == nil and type(m.taskActivity) == "table" and m.taskActivity.threadId ~= nil then
			threadId = tostring(m.taskActivity.threadId)
		end

		ui.el("dt-win-bar", "dt-cockpit-extra", "section")
		ui.classes("dt-win-bar", "workstation-card")
		ui.el("dt-win-bar-head", "dt-win-bar", "div")
		ui.classes("dt-win-bar-head", "workstation-card-head")
		ui.el("dt-win-bar-title", "dt-win-bar-head", "h3")
		ui.classes("dt-win-bar-title", "workstation-card-title")
		ui.text("dt-win-bar-title", "在 Tern 中展开此任务")

		ui.el("dt-win-btns", "dt-win-bar", "div")
		ui.classes("dt-win-btns", "workstation-btn-row")
		local defs = {
			{ key = "winact:open_warroom:" .. taskId, label = "三叶作战室 Tab", act = "open_warroom" },
			{ key = "winact:open_split:" .. taskId .. ":right", label = "右侧分屏", act = "open_split" },
			{ key = "winact:open_split:" .. taskId .. ":down", label = "下方分屏", act = "open_below" },
			{ key = "winact:open_new_window:" .. taskId, label = "独立新窗口", act = "open_new_window" },
			{ key = "winact:open_chat:" .. taskId .. ":" .. tostring(threadId or ""), label = "原生聊天窗", act = "open_chat" },
			{ key = "winact:switch_harness:" .. taskId .. ":" .. tostring(threadId or ""), label = "切换 Harness (胶囊)", act = "switch_harness" },
		}
		for _, item in ipairs(defs) do
			ui.el(item.key, "dt-win-btns", "button")
			ui.attr(item.key, "type", "button")
			ui.classes(item.key, "workstation-btn")
			ui.attr(item.key, "data-winact", item.act)
			ui.text(item.key, item.label)
			ui.bind(item.key, "click")
		end
	end

	ui.el("dt-ledgers-grid", "dt-cockpit-extra", "div")
	ui.classes("dt-ledgers-grid", "workstation-detail-grid")
	ui.el("dt-ledgers-left", "dt-ledgers-grid", "div")
	ui.classes("dt-ledgers-left", "workstation-stack workstation-detail-left")
	ui.el("dt-ledgers-right", "dt-ledgers-grid", "div")
	ui.classes("dt-ledgers-right", "workstation-stack workstation-detail-right")

	ui.el("dt-hyp-card", "dt-ledgers-left", "section")
	ui.classes("dt-hyp-card", "workstation-card")
	ui.el("dt-hyp-head", "dt-hyp-card", "div")
	ui.classes("dt-hyp-head", "workstation-card-head")
	ui.el("dt-hyp-title", "dt-hyp-head", "h3")
	ui.classes("dt-hyp-title", "workstation-card-title")
	ui.text("dt-hyp-title", "假设账本（防重走死路）")
	local hyps = type(ledger.hypotheses) == "table" and ledger.hypotheses or {}
	ui.el("dt-hyp-count", "dt-hyp-head", "span")
	ui.classes("dt-hyp-count", "workstation-card-meta")
	ui.text("dt-hyp-count", tostring(#hyps) .. " 条记录")
	if #hyps == 0 then
		ui.el("dt-hyp-empty", "dt-hyp-card", "p")
		ui.classes("dt-hyp-empty", "workstation-field-hint")
		ui.text("dt-hyp-empty", "首轮失败被验证拦截或 agent 主动记录假设后，这里会记录方案状态与已排除路径。")
	end
	for i = 1, math.min(#hyps, 20) do
		local h = hyps[i]
		if type(h) == "table" then
			local hs = tostring(h.status or "proposed")
			local meta = HYP_STATUS[hs] or { text = hs, tone = "muted" }
			local hk = "dt-hyp-" .. tostring(i)
			ui.el(hk, "dt-hyp-card", "div")
			ui.classes(hk, "workstation-hyp-row")
			ui.el(hk .. "-top", hk, "div")
			ui.classes(hk .. "-top", "workstation-card-head")
			ui.el(hk .. "-b", hk .. "-top", "span")
			ui.classes(hk .. "-b", "workstation-badge tone-" .. meta.tone)
			ui.text(hk .. "-b", meta.text)
			ui.el(hk .. "-t", hk, "p")
			ui.classes(hk .. "-t", "workstation-gate-summary")
			ui.text(hk .. "-t", tostring(h.statement or h.id or ""))
		end
	end

	local wus = type(ledger.workUnits) == "table" and ledger.workUnits or {}
	if #wus > 0 then
		ui.el("dt-wu-card", "dt-ledgers-left", "section")
		ui.classes("dt-wu-card", "workstation-card")
		ui.el("dt-wu-title", "dt-wu-card", "h3")
		ui.classes("dt-wu-title", "workstation-card-title")
		ui.text("dt-wu-title", "工作单元与执行拓扑 (" .. tostring(#wus) .. ")")
		for i = 1, math.min(#wus, 20) do
			local w = wus[i]
			if type(w) == "table" then
				local wk = "dt-wu-" .. tostring(i)
				ui.el(wk, "dt-wu-card", "div")
				ui.classes(wk, "workstation-plan-row")
				ui.el(wk .. "-t", wk, "span")
				ui.text(wk .. "-t", tostring(w.title or w.id or ""))
				ui.el(wk .. "-s", wk, "span")
				ui.classes(wk .. "-s", "workstation-badge tone-muted")
				ui.text(wk .. "-s", tostring(w.status or ""))
			end
		end
	end

	ui.el("dt-dec-card", "dt-ledgers-right", "section")
	ui.classes("dt-dec-card", "workstation-card")
	ui.el("dt-dec-title", "dt-dec-card", "h3")
	ui.classes("dt-dec-title", "workstation-card-title")
	ui.text("dt-dec-title", "决策记录")
	local decs = type(ledger.decisions) == "table" and ledger.decisions or {}
	if #decs == 0 then
		ui.el("dt-dec-empty", "dt-dec-card", "p")
		ui.classes("dt-dec-empty", "workstation-field-hint")
		ui.text("dt-dec-empty", "暂无已记录的方案转向决策。")
	end
	for i = 1, math.min(#decs, 10) do
		local dec = decs[i]
		if type(dec) == "table" then
			local dk = "dt-dec-" .. tostring(i)
			ui.el(dk, "dt-dec-card", "div")
			ui.classes(dk, "workstation-kv-list")
			ui.el(dk .. "-t", dk, "div")
			ui.classes(dk .. "-t", "workstation-section-title")
			ui.text(dk .. "-t", tostring(dec.title or dec.choice or ""))
			if dec.rationale ~= nil then
				ui.el(dk .. "-r", dk, "p")
				ui.classes(dk .. "-r", "workstation-field-hint")
				ui.text(dk .. "-r", tostring(dec.rationale))
			end
		end
	end

	ui.el("dt-ver-card", "dt-ledgers-right", "section")
	ui.classes("dt-ver-card", "workstation-card")
	ui.el("dt-ver-head", "dt-ver-card", "div")
	ui.classes("dt-ver-head", "workstation-card-head")
	ui.el("dt-ver-title", "dt-ver-head", "h3")
	ui.classes("dt-ver-title", "workstation-card-title")
	ui.text("dt-ver-title", "Core 独立验收记录")
	ui.el("detail-refresh-ledger", "dt-ver-head", "button")
	ui.attr("detail-refresh-ledger", "type", "button")
	ui.classes("detail-refresh-ledger", "workstation-btn workstation-btn-quiet workstation-mini-btn")
	ui.text("detail-refresh-ledger", "刷新账本")
	ui.bind("detail-refresh-ledger", "click")
	local vers = type(ledger.verifications) == "table" and ledger.verifications or {}
	local verShown = 0
	for i, v in ipairs(vers) do
		if type(v) == "table" and (type(v.verification) == "table" or v.status ~= nil) and verShown < 5 then
			verShown += 1
			local vs = type(v.verification) == "table" and tostring(v.verification.status or "unknown") or tostring(v.status or "unknown")
			local sh = type(deps) == "table" and deps.shared or nil
			local fallbackTone = (sh and sh.toneForStatus) and sh.toneForStatus(vs) or "muted"
			local vmeta = VER_STATUS_CN[vs] or { text = (sh and sh.statusTextCn) and sh.statusTextCn(vs) or vs, tone = fallbackTone }
			local vk = "dt-ver-" .. tostring(verShown)
			ui.el(vk, "dt-ver-card", "div")
			ui.classes(vk, "workstation-kv-row")
			ui.el(vk .. "-b", vk, "span")
			ui.classes(vk .. "-b", "workstation-badge tone-" .. vmeta.tone)
			ui.text(vk .. "-b", vmeta.text)
			ui.el(vk .. "-h", vk, "span")
			ui.classes(vk .. "-h", "workstation-card-meta workstation-mono")
			local vth = type(v.verification) == "table" and v.verification.treeHash or nil
			local th = vth and string.sub(tostring(vth), 1, 10) or (v.checkpointTreeHash and string.sub(tostring(v.checkpointTreeHash), 1, 10) or (v.runId and string.sub(tostring(v.runId), 1, 12) or ""))
			ui.text(vk .. "-h", th)
		end
	end
	if verShown == 0 then
		ui.el("dt-ver-none", "dt-ver-card", "p")
		ui.classes("dt-ver-none", "workstation-field-hint")
		ui.text("dt-ver-none", "尚未触发 Core 独立验收。")
	end

	ui.el("dt-steer-card", "dt-cockpit-extra", "section")
	ui.classes("dt-steer-card", "workstation-card")
	ui.el("dt-steer-head", "dt-steer-card", "div")
	ui.classes("dt-steer-head", "workstation-card-head")
	ui.el("dt-steer-title", "dt-steer-head", "h3")
	ui.classes("dt-steer-title", "workstation-card-title")
	ui.text("dt-steer-title", "运行中插话（Core 监督仲裁保护）")
	local sq = type(ledger.steerQueue) == "table" and ledger.steerQueue or {}
	ui.el("dt-steer-state", "dt-steer-head", "span")
	ui.classes("dt-steer-state", "workstation-card-meta")
	local inFlightText = sq.turnInFlight == true and "当前回合进行中" or "当前空闲"
	ui.text("dt-steer-state", inFlightText .. " · 排队插话 " .. tostring(sq.queuedCount or 0) .. " 条")

	ui.el("dt-steer-modes", "dt-steer-card", "div")
	ui.classes("dt-steer-modes", "workstation-seg-group")
	local curMode = m.steerMode or "auto"
	local modes = {
		{ id = "auto", label = "自动排队 (推荐)" },
		{ id = "steer", label = "立即插话 steer" },
		{ id = "interrupt", label = "打断重来 interrupt" },
	}
	local sh = type(deps) == "table" and deps.shared or nil
	for _, md in ipairs(modes) do
		local mk = "steer-mode:" .. md.id
		local active = curMode == md.id
		if sh and sh.toggleButton then
			sh.toggleButton(ui, mk, "dt-steer-modes", md.label, active, {
				baseClass = "workstation-seg-btn",
				attrs = { ["data-pill"] = md.id },
			})
		else
			ui.el(mk, "dt-steer-modes", "button")
			ui.attr(mk, "type", "button")
			ui.classes(mk, active and "workstation-seg-btn is-active" or "workstation-seg-btn")
			ui.attr(mk, "aria-pressed", active and "true" or "false")
			ui.text(mk, md.label)
			ui.attr(mk, "data-pill", md.id)
			ui.bind(mk, "click")
		end
	end

	ui.el("dt-steer-input-row", "dt-steer-card", "div")
	ui.classes("dt-steer-input-row", "workstation-btn-row")
	if sh and sh.labeledField then
		sh.labeledField(ui, {
			controlKey = "steer-text",
			parent = "dt-steer-input-row",
			tag = "input",
			classes = "workstation-input workstation-steer-input",
			id = "steer-text",
			ariaLabel = "运行中插话内容",
			attrs = {
				type = "text",
				placeholder = "补充约束、纠正方向或追加要求…（排队模式不会导致提前判 done）",
				value = tostring(m.steerDraft or ""),
			},
		})
	else
		ui.el("steer-text", "dt-steer-input-row", "input")
		ui.classes("steer-text", "workstation-input workstation-steer-input")
		ui.attr("steer-text", "id", "steer-text")
		ui.attr("steer-text", "type", "text")
		ui.attr("steer-text", "aria-label", "运行中插话内容")
		ui.attr("steer-text", "placeholder", "补充约束、纠正方向或追加要求…（排队模式不会导致提前判 done）")
		ui.attr("steer-text", "value", tostring(m.steerDraft or ""))
		ui.bind("steer-text", "input")
	end

	ui.el("steer-send", "dt-steer-input-row", "button")
	ui.attr("steer-send", "type", "button")
	ui.classes("steer-send", "workstation-btn workstation-btn-primary")
	ui.text("steer-send", "发送插话")
	ui.bind("steer-send", "click")

	if m.steerNotice ~= nil and tostring(m.steerNotice) ~= "" then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "dt-steer-notice", "dt-steer-card", tostring(m.steerNotice), "status", "workstation-field-hint")
		else
			ui.el("dt-steer-notice", "dt-steer-card", "p")
			ui.classes("dt-steer-notice", "workstation-field-hint")
			ui.attr("dt-steer-notice", "role", "status")
			ui.text("dt-steer-notice", tostring(m.steerNotice))
		end
	end
end

function M.render(ui: any, model: any, deps: any)
	renderBase(ui, model, deps)
	renderCockpitExtras(ui, model, deps)
end

return M
