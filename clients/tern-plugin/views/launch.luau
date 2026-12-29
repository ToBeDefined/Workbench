--!nonstrict
-- Launch tab: native task composer (goal, repo cwd, mode, driver, isolation, autonomy) and launch result actions.
-- Pure Luau rendering against the `ui` bundle / recorder interface.

local M = {}

local function label(ui, key, parent, text)
	ui.el(key, parent, "h3")
	ui.text(key, text)
end

local function button(ui, key, parent, text, selected, evName)
	ui.el(key, parent, "button")
	ui.attr(key, "type", "button")
	ui.classes(key, if selected then "wb-btn wb-tab selected" else "wb-btn wb-tab")
	ui.text(key, text)
	ui.bind(key, evName or "click")
end

local function textInput(ui, key, parent, value, placeholder, tag)
	ui.el(key, parent, tag or "input")
	ui.attr(key, "type", "text")
	ui.attr(key, "value", value or "")
	ui.attr(key, "placeholder", placeholder or "")
	ui.classes(key, "wb-filter-input")
	ui.bind(key, "input")
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local form = if type(m.launchForm) == "table" then m.launchForm else {}
	local mode = tostring(form.mode or "workflow")
	local iso = tostring(form.isolationMode or "auto")
	local autonomy = tostring(form.autonomyProfile or "A2")
	local busy = m.launchBusy == true

	ui.el("ln-root", "", "section")
	ui.classes("ln-root", "wb-view wb-view-launch")

	ui.el("ln-title", "ln-root", "h2")
	ui.text("ln-title", "New Task · 发起任务")

	ui.el("ln-hint", "ln-root", "p")
	ui.classes("ln-hint", "wb-muted")
	ui.text("ln-hint", "只有点击「发起任务」才会真实启动执行。完整工作流走 intake→spec→plan→provision→write→verify→review 闭环；单会话直跑直接拉起驱动会话。")

	label(ui, "ln-goal-label", "ln-root", "任务目标 (Goal / Objective)")
	textInput(ui, "launch-goal", "ln-root", form.goal or "", "输入任务目标，例如：修复某功能缺陷、完成设计实现并执行验证…", "textarea")
	ui.attr("launch-goal", "rows", "4")

	label(ui, "ln-cwd-label", "ln-root", "工程目录 (cwd，可留空用默认目录)")
	textInput(ui, "launch-cwd", "ln-root", form.cwd or "", "/Users/tbd/Git/FutuClient1 或具体子仓绝对路径", "input")

	label(ui, "ln-driver-label", "ln-root", "Harness / Driver（默认 omp-rpc）")
	textInput(ui, "launch-driver", "ln-root", form.driverKind or "omp-rpc", "omp-rpc", "input")

	label(ui, "ln-mode-label", "ln-root", "执行模式")
	ui.el("ln-mode-row", "ln-root", "div")
	button(ui, "launch-mode:workflow", "ln-mode-row", "完整工作流 (自我设计/实现/验证)", mode == "workflow")
	button(ui, "launch-mode:session", "ln-mode-row", "单会话直跑 (对话式)", mode == "session")

	label(ui, "ln-iso-label", "ln-root", "工作区隔离方式（写入任务元数据）")
	ui.el("ln-iso-row", "ln-root", "div")
	button(ui, "launch-iso:auto", "ln-iso-row", "auto", iso == "auto")
	button(ui, "launch-iso:worktree", "ln-iso-row", "worktree", iso == "worktree")
	button(ui, "launch-iso:pool", "ln-iso-row", "pool 多目录池", iso == "pool")
	button(ui, "launch-iso:in-place", "ln-iso-row", "in-place 原地互斥锁", iso == "in-place")

	label(ui, "ln-auto-label", "ln-root", "自治级别 (A0 保守 → A4 高度自主)")
	ui.el("ln-auto-row", "ln-root", "div")
	button(ui, "launch-auto:A2", "ln-auto-row", "A2 (默认)", autonomy == "A2")
	button(ui, "launch-auto:A3", "ln-auto-row", "A3", autonomy == "A3")
	button(ui, "launch-auto:A4", "ln-auto-row", "A4", autonomy == "A4")

	ui.el("ln-actions", "ln-root", "div")
	ui.el("launch-submit", "ln-actions", "button")
	ui.attr("launch-submit", "type", "button")
	ui.classes("launch-submit", "wb-btn wb-btn-primary")
	ui.attr("launch-submit", "disabled", if busy then "true" else "false")
	ui.text("launch-submit", if busy then "正在发起任务…" else "发起任务并执行")
	ui.bind("launch-submit", "click")

	button(ui, "launch-clear", "ln-actions", "清空输入", false)

	if m.lastError ~= nil and tostring(m.lastError) ~= "" then
		ui.el("ln-error", "ln-root", "p")
		ui.classes("ln-error", "wb-banner wb-offline")
		ui.text("ln-error", "错误：" .. tostring(m.lastError))
	end

	local lr = m.launchResult
	if type(lr) == "table" and lr.taskId ~= nil then
		ui.el("ln-result", "ln-root", "section")
		ui.classes("ln-result", "wb-group")
		ui.el("ln-result-title", "ln-result", "h3")
		ui.text("ln-result-title", "最近一次发起已受理")
		local lines = {
			"taskId: " .. tostring(lr.taskId),
			"status: " .. tostring(lr.status or ""),
		}
		if lr.workflowRunId ~= nil then
			table.insert(lines, "workflowRunId: " .. tostring(lr.workflowRunId))
		end
		if lr.threadId ~= nil then
			table.insert(lines, "threadId: " .. tostring(lr.threadId))
		end
		for i, line in ipairs(lines) do
			local k = "ln-result-line-" .. tostring(i)
			ui.el(k, "ln-result", "p")
			ui.text(k, line)
		end
		ui.el("ln-result-btns", "ln-result", "div")
		button(ui, "task-chat:" .. tostring(lr.taskId), "ln-result-btns", "在 Tern 原生聊天窗打开会话 (wb-omp)", false)
		button(ui, "launch-detail:" .. tostring(lr.taskId), "ln-result-btns", "查看任务详情与运行记录", false)
	end
end

return M
