--!nonstrict
-- Overview tab: running / needs-approval / completed task groups plus filter input. Pure Luau.

local M = {}

local GROUPS = {
	{ key = "running", title = "In progress" },
	{ key = "attention", title = "Needs approval" },
	{ key = "done", title = "Completed" },
}

local function fallbackGroup(task)
	local s = tostring(task and task.status or ""):lower()
	if s == "done" or s == "completed" or s == "succeeded" or s == "failed" or s == "cancelled" then
		return "done"
	end
	if s == "blocked" or s == "waiting_gate" or s == "awaiting_approval" then
		return "attention"
	end
	return "running"
end

local function matchesFilter(task, filterText): boolean
	if filterText == "" then
		return true
	end
	local hay = tostring(task.id or "") .. " " .. tostring(task.title or task.goal or "") .. " " .. tostring(task.repo or task.cwd or "")
	return string.find(string.lower(hay), filterText, 1, true) ~= nil
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local filterText = string.lower(tostring(m.filter or ""))
	local selectedTaskId = m.selectedTaskId ~= nil and tostring(m.selectedTaskId) or nil

	ui.el("ov-root", "", "section")
	ui.classes("ov-root", "wb-view wb-view-overview")
	ui.attr("ov-root", "data-active-tab", tostring(m.activeTab or "overview"))

	if m.offline == true or m.bridgeConnected == false then
		ui.el("ov-offline", "ov-root", "p")
		ui.classes("ov-offline", "wb-banner wb-offline")
		ui.text("ov-offline", "Core is disconnected. Showing last synced tasks until reconnect.")
	end

	ui.el("overview-filter", "ov-root", "input")
	ui.classes("overview-filter", "wb-filter-input")
	ui.attr("overview-filter", "type", "search")
	ui.attr("overview-filter", "placeholder", "Filter tasks by title, id or repo")
	ui.attr("overview-filter", "aria-label", "Filter tasks")
	ui.attr("overview-filter", "value", tostring(m.filter or ""))
	ui.bind("overview-filter", "input")

	local buckets = { running = {}, attention = {}, done = {} }
	for _, task in m.tasks or {} do
		if type(task) == "table" and task.id ~= nil and matchesFilter(task, filterText) then
			local g = sh and sh.taskGroup and sh.taskGroup(task) or fallbackGroup(task)
			if not buckets[g] then
				g = "running"
			end
			table.insert(buckets[g], task)
		end
	end

	local totalShown = 0
	for _, group in GROUPS do
		local rows = buckets[group.key]
		if #rows > 0 then
			local gKey = "ov-group-" .. group.key
			ui.el(gKey, "ov-root", "section")
			ui.classes(gKey, "wb-group wb-group-" .. group.key)
			local hKey = gKey .. "-title"
			ui.el(hKey, gKey, "h2")
			ui.text(hKey, group.title .. " (" .. tostring(#rows) .. ")")

			local listKey = gKey .. "-list"
			ui.el(listKey, gKey, "div")
			for _, task in rows do
				totalShown += 1
				local id = tostring(task.id)
				local rowKey = "task-row-" .. id
				local isSelected = selectedTaskId ~= nil and selectedTaskId == id
				ui.el(rowKey, listKey, "div")
				ui.classes(rowKey, isSelected and "wb-task-row selected" or "wb-task-row")
				ui.attr(rowKey, "data-task-id", id)
				ui.attr(rowKey, "role", "button")
				ui.attr(rowKey, "tabindex", "0")
				ui.bind(rowKey, "click")

				local titleKey = "task-title-" .. id
				ui.el(titleKey, rowKey, "span")
				ui.classes(titleKey, "wb-task-title")
				ui.text(titleKey, tostring(task.title or task.goal or id))

				local status = tostring(task.status or task.state or "unknown")
				local stKey = "task-status-" .. id
				local tone = sh and sh.statusClass and sh.statusClass(status) or "muted"
				local label = sh and sh.statusLabel and sh.statusLabel(status) or status
				ui.el(stKey, rowKey, "span")
				ui.classes(stKey, "wb-badge " .. tostring(tone))
				ui.text(stKey, tostring(label))

				local metaKey = "task-meta-" .. id
				local meta = tostring(task.repo or task.cwd or task.branch or "")
				ui.el(metaKey, rowKey, "span")
				ui.classes(metaKey, "wb-muted")
				ui.text(metaKey, meta)
			end
		end
	end

	if totalShown == 0 then
		ui.el("ov-empty", "ov-root", "p")
		ui.classes("ov-empty", "wb-muted wb-empty")
		ui.text("ov-empty", "No tasks match the current filter.")
	end
end

return M
