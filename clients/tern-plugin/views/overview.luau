--!nonstrict
-- Overview tab: compact engineering task list with a flat telemetry strip and quiet filter toolbar.

local M = {}

local GROUPS = {
	{ key = "running", title = "进行中" },
	{ key = "attention", title = "待处理与待审批" },
	{ key = "done", title = "已结束" },
}

local function fallbackGroup(task)
	local s = tostring(task and task.status or ""):lower()
	if s == "done" or s == "completed" or s == "succeeded" or s == "failed" or s == "cancelled" then
		return "done"
	end
	if s == "blocked" or s == "waiting_gate" or s == "awaiting_approval" or s == "waiting_human" then
		return "attention"
	end
	return "running"
end

local function matchesFilter(task, filterText): boolean
	if filterText == "" then
		return true
	end
	local hay = tostring(task.id or "") .. " " .. tostring(task.title or task.goal or task.objective or "") .. " " .. tostring(task.repo or task.cwd or "")
	return string.find(string.lower(hay), filterText, 1, true) ~= nil
end

local function taskStripeClass(task, sh): string
	local s = tostring(task.status or ""):lower()
	if s == "failed" or s == "error" then return "workstation-task-row st-bad" end
	local g = sh and sh.taskGroup and sh.taskGroup(task) or fallbackGroup(task)
	if g == "attention" then return "workstation-task-row st-warn" end
	if g == "done" then return "workstation-task-row st-ok" end
	return "workstation-task-row st-accent"
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local filterText = string.lower(tostring(m.filter or ""))
	local selectedTaskId = m.selectedTaskId ~= nil and tostring(m.selectedTaskId) or nil
	local allTasks = type(m.tasks) == "table" and m.tasks or {}
	local gatesList = type(m.gates) == "table" and m.gates or {}

	ui.el("ov-root", "", "section")
	ui.classes("ov-root", "workstation-view workstation-overview")

	local isOffline = m.offline == true or m.bridgeConnected == false
	local errDetail = (type(m.lastError) == "string" and m.lastError ~= "") and ("（" .. m.lastError .. "）") or ""
	if isOffline then
		local offlineMsg = "Core 当前未连接：显示的是最近一次同步结果，恢复连接后会自动刷新。" .. errDetail
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "ov-offline", "ov-root", offlineMsg, "status", "workstation-alert workstation-alert-warn")
		else
			ui.el("ov-offline", "ov-root", "p")
			ui.classes("ov-offline", "workstation-alert workstation-alert-warn")
			ui.attr("ov-offline", "role", "status")
			ui.text("ov-offline", offlineMsg)
		end
	end

	ui.el("ov-head", "ov-root", "div")
	ui.classes("ov-head", "workstation-page-head")
	ui.el("ov-head-titles", "ov-head", "div")
	ui.classes("ov-head-titles", "workstation-head-titles")
	ui.el("ov-title", "ov-head-titles", "h2")
	ui.classes("ov-title", "workstation-page-title")
	ui.text("ov-title", "任务总览")
	ui.el("ov-subtitle", "ov-head-titles", "p")
	ui.classes("ov-subtitle", "workstation-page-sub")
	ui.text("ov-subtitle", "查看运行中的 agent 任务与门禁状态；点击任意任务查看详情或打开原生会话。")

	ui.el("ov-new-task-btn", "ov-head", "button")
	ui.attr("ov-new-task-btn", "type", "button")
	ui.classes("ov-new-task-btn", "workstation-btn workstation-btn-primary")
	ui.text("ov-new-task-btn", "新建任务")
	ui.bind("ov-new-task-btn", "click")

	local buckets = { running = {}, attention = {}, done = {} }
	local openGates = 0
	for _, g in gatesList do
		if type(g) == "table" then
			local gs = tostring(g.status or "open"):lower()
			if gs == "open" or gs == "pending" or gs == "waiting" then
				openGates += 1
			end
		end
	end

	for _, task in allTasks do
		if type(task) == "table" and task.id ~= nil then
			local g = sh and sh.taskGroup and sh.taskGroup(task) or fallbackGroup(task)
			if not buckets[g] then
				g = "running"
			end
			table.insert(buckets[g], task)
		end
	end

	ui.el("ov-stats", "ov-root", "div")
	ui.classes("ov-stats", "workstation-stats-strip")
	local stats = {
		{ label = "进行中任务", value = tostring(#buckets.running), vcls = "workstation-stat-value" },
		{ label = "待裁决审批", value = tostring(openGates), vcls = openGates > 0 and "workstation-stat-value tone-warn" or "workstation-stat-value" },
		{ label = "已结束任务", value = tostring(#buckets.done), vcls = "workstation-stat-value" },
		{ label = "引擎状态", value = (m.offline == true or m.bridgeConnected == false) and "离线" or "在线", vcls = (m.offline == true or m.bridgeConnected == false) and "workstation-stat-value tone-warn" or "workstation-stat-value tone-ok" },
	}
	for i, st in ipairs(stats) do
		local k = "ov-stat-" .. tostring(i)
		ui.el(k, "ov-stats", "div")
		ui.classes(k, "workstation-stat-cell")
		ui.el(k .. "-l", k, "span")
		ui.classes(k .. "-l", "workstation-stat-label")
		ui.text(k .. "-l", st.label)
		ui.el(k .. "-v", k, "span")
		ui.classes(k .. "-v", st.vcls)
		ui.text(k .. "-v", st.value)
	end

	if not isOffline and m.capabilitiesLoaded == true and type(m.capabilities) == "table" and #m.capabilities > 0 then
		ui.el("ov-cap-strip", "ov-root", "div")
		ui.classes("ov-cap-strip", "workstation-cap-strip")
		ui.attr("ov-cap-strip", "data-capabilities-loaded", "true")
		ui.el("ov-cap-label", "ov-cap-strip", "span")
		ui.classes("ov-cap-label", "workstation-toolbar-meta")
		ui.text("ov-cap-label", "已探测能力")
		for _, cap in m.capabilities do
			local capId = if type(cap) == "table" then tostring(cap.id or "") else tostring(cap or "")
			if capId ~= "" then
				local capKey = "ov-cap-badge-" .. capId
				ui.el(capKey, "ov-cap-strip", "span")
				ui.classes(capKey, "workstation-badge tone-info")
				ui.attr(capKey, "data-capability-id", capId)
				ui.text(capKey, capId)
			end
		end
		if type(m.availableDrivers) == "table" and #m.availableDrivers > 0 then
			local readyCount = 0
			for _, drv in m.availableDrivers do
				if type(drv) == "table" and drv.available == true then
					readyCount += 1
				end
			end
			ui.el("ov-cap-drivers", "ov-cap-strip", "span")
			ui.classes("ov-cap-drivers", "workstation-badge tone-muted")
			ui.text("ov-cap-drivers", "驱动 " .. tostring(readyCount) .. "/" .. tostring(#m.availableDrivers) .. " 就绪")
		end
	end

	ui.el("ov-toolbar", "ov-root", "div")
	ui.classes("ov-toolbar", "workstation-toolbar")
	ui.el("ov-filter-wrap", "ov-toolbar", "div")
	ui.classes("ov-filter-wrap", "workstation-filter-wrap")
	ui.el("ov-filter-lead", "ov-filter-wrap", "span")
	ui.classes("ov-filter-lead", "workstation-filter-lead")
	ui.text("ov-filter-lead", "筛选")

	ui.el("overview-filter", "ov-filter-wrap", "input")
	ui.classes("overview-filter", "workstation-filter-input")
	ui.attr("overview-filter", "type", "search")
	ui.attr("overview-filter", "placeholder", "按标题、任务目标或目录搜索…")
	ui.attr("overview-filter", "aria-label", "筛选任务")
	ui.attr("overview-filter", "value", tostring(m.filter or ""))
	ui.bind("overview-filter", "input")

	local totalMatched = #buckets.running + #buckets.attention + #buckets.done
	local matchedShown = 0
	for _, group in GROUPS do
		for _, task in buckets[group.key] do
			if matchesFilter(task, filterText) then
				matchedShown += 1
			end
		end
	end

	ui.el("ov-filter-meta", "ov-toolbar", "span")
	ui.classes("ov-filter-meta", "workstation-toolbar-meta")
	ui.text("ov-filter-meta", "显示 " .. tostring(matchedShown) .. " / " .. tostring(totalMatched) .. " 个任务")

	local totalShown = 0
	for _, group in GROUPS do
		local rows = {}
		for _, t in buckets[group.key] do
			if matchesFilter(t, filterText) then
				table.insert(rows, t)
			end
		end
		if #rows > 0 then
			local gKey = "ov-group-" .. group.key
			ui.el(gKey, "ov-root", "section")
			ui.classes(gKey, "workstation-group-section")
			ui.el(gKey .. "-head", gKey, "div")
			ui.classes(gKey .. "-head", "workstation-group-header")
			ui.el(gKey .. "-title", gKey .. "-head", "h3")
			ui.classes(gKey .. "-title", "workstation-group-title")
			ui.text(gKey .. "-title", group.title)
			ui.el(gKey .. "-count", gKey .. "-head", "span")
			ui.classes(gKey .. "-count", "workstation-count-pill")
			ui.text(gKey .. "-count", tostring(#rows))

			local listKey = gKey .. "-list"
			ui.el(listKey, gKey, "div")
			ui.classes(listKey, "workstation-task-list")

			for _, task in rows do
				totalShown += 1
				local id = tostring(task.id)
				local shellKey = "task-shell-" .. id
				ui.el(shellKey, listKey, "div")
				ui.classes(shellKey, "workstation-task-shell")

				local rowKey = "task-row-" .. id
				local isSelected = selectedTaskId ~= nil and selectedTaskId == id
				local rowCls = taskStripeClass(task, sh)
				if isSelected then
					rowCls = rowCls .. " selected"
				end
				ui.el(rowKey, shellKey, "button")
				ui.attr(rowKey, "type", "button")
				ui.classes(rowKey, rowCls)
				ui.attr(rowKey, "data-task-id", id)
				ui.attr(rowKey, "aria-pressed", isSelected and "true" or "false")
				ui.bind(rowKey, "click")

				local topKey = rowKey .. "-top"
				ui.el(topKey, rowKey, "span")
				ui.classes(topKey, "workstation-task-top")

				ui.el("task-title-" .. id, topKey, "span")
				ui.classes("task-title-" .. id, "workstation-task-title")
				ui.text("task-title-" .. id, tostring(task.title or task.objective or id))

				local status = tostring(task.status or task.state or "ready")
				local tone = sh and sh.toneForStatus and sh.toneForStatus(status) or "muted"
				local label = sh and sh.statusTextCn and sh.statusTextCn(status) or status
				ui.el("task-status-" .. id, topKey, "span")
				ui.classes("task-status-" .. id, "workstation-badge tone-" .. tostring(tone))
				ui.text("task-status-" .. id, tostring(label))

				ui.el("task-meta-" .. id, rowKey, "span")
				ui.classes("task-meta-" .. id, "workstation-task-meta")
				local meta = tostring(task.objective or task.goal or "")
				if meta == "" then
					meta = tostring(task.cwd or task.repo or task.branch or ("任务编号 " .. id))
				elseif type(task.spec) == "table" and type(task.spec.cwd) == "string" and task.spec.cwd ~= "" then
					meta = meta .. "  |  " .. task.spec.cwd
				end
				if #meta > 160 then
					meta = string.sub(meta, 1, 160)
				end
				ui.text("task-meta-" .. id, meta)

				local actRow = "task-acts-" .. id
				ui.el(actRow, shellKey, "div")
				ui.classes(actRow, "workstation-task-acts")
				local actionDefs = {
					{ key = "winact:open_warroom:" .. id, label = "作战室", act = "open_warroom" },
					{ key = "winact:open_split:" .. id .. ":right", label = "分屏", act = "open_split" },
					{ key = "winact:open_new_window:" .. id, label = "新窗口", act = "open_new_window" },
					{ key = "winact:open_chat:" .. id, label = "原生会话", act = "open_chat" },
				}
				for _, ad in ipairs(actionDefs) do
					ui.el(ad.key, actRow, "button")
					ui.attr(ad.key, "type", "button")
					ui.classes(ad.key, "workstation-btn workstation-btn-quiet workstation-mini-btn")
					ui.attr(ad.key, "data-winact", ad.act)
					ui.text(ad.key, ad.label)
					ui.bind(ad.key, "click")
				end
			end
		end
	end

	if totalShown == 0 then
		ui.el("ov-empty", "ov-root", "div")
		ui.classes("ov-empty", "workstation-empty-box")
		ui.el("ov-empty-title", "ov-empty", "div")
		ui.classes("ov-empty-title", "workstation-empty-title")
		if isOffline and totalMatched == 0 then
			ui.text("ov-empty-title", "Core 未连接，无法加载任务列表")
		else
			ui.text("ov-empty-title", totalMatched == 0 and "还没有开发任务" or "没有匹配筛选条件的任务")
		end
		ui.el("ov-empty-desc", "ov-empty", "p")
		ui.classes("ov-empty-desc", "workstation-empty-desc")
		if isOffline and totalMatched == 0 then
			ui.text("ov-empty-desc", "正在等待 workstation-server 恢复连接；连接恢复后将自动同步任务。" .. errDetail)
			ui.el("ov-empty-retry", "ov-empty", "button")
			ui.attr("ov-empty-retry", "type", "button")
			ui.classes("ov-empty-retry", "workstation-btn workstation-btn-primary")
			ui.text("ov-empty-retry", "重试连接")
			ui.bind("ov-empty-retry", "click")
		else
			ui.text("ov-empty-desc", totalMatched == 0 and "从「新建任务」发起一个目标，Core 将按所选模式自动完成设计与实现。" or "试着清空上方搜索关键词，或切换到其他状态分组查看。")
			if totalMatched == 0 then
				ui.el("ov-empty-cta", "ov-empty", "button")
				ui.attr("ov-empty-cta", "type", "button")
				ui.classes("ov-empty-cta", "workstation-btn workstation-btn-primary")
				ui.text("ov-empty-cta", "新建任务")
				ui.bind("ov-empty-cta", "click")
			end
		end
	end
end

return M
