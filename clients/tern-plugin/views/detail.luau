--!nonstrict
-- Detail tab: goal, cost, treeHash gate state, plan steps and recent timeline. Pure Luau.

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
		return "No cost recorded yet"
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
		return "Cost: n/a"
	end
	return table.concat(parts, " · ")
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local task = findSelectedTask(m)

	ui.el("dt-root", "", "section")
	ui.classes("dt-root", "wb-view wb-view-detail")

	if m.offline == true or m.bridgeConnected == false then
		ui.el("dt-offline", "dt-root", "p")
		ui.classes("dt-offline", "wb-banner wb-offline")
		ui.text("dt-offline", "Offline snapshot — details may be stale.")
	end

	ui.el("dt-title", "dt-root", "h2")
	ui.text("dt-title", task and tostring(task.title or task.goal or task.id) or "Task detail")

	local goalText = tostring(m.goal or (task and (task.goal or task.prompt)) or "")
	ui.el("dt-goal-label", "dt-root", "h3")
	ui.text("dt-goal-label", "Goal")
	ui.el("dt-goal", "dt-root", "p")
	ui.text("dt-goal", goalText ~= "" and goalText or "No goal text available.")

	ui.el("dt-cost", "dt-root", "p")
	ui.classes("dt-cost", "wb-detail-cost")
	ui.text("dt-cost", formatCost(m.cost))

	local treeHash = tostring(m.treeHash or (task and task.treeHash) or "")
	local treeStatus = tostring(m.treeHashStatus or (task and task.treeHashStatus) or "unverified")
	ui.el("dt-treehash", "dt-root", "p")
	ui.classes("dt-treehash", "wb-detail-treehash")
	local thTone = sh and sh.statusClass and sh.statusClass(treeStatus) or "muted"
	ui.attr("dt-treehash", "data-status", treeStatus)
	ui.attr("dt-treehash", "data-tone", tostring(thTone))
	ui.text("dt-treehash", "treeHash gate: " .. treeStatus .. (treeHash ~= "" and " · " .. treeHash:sub(1, 16) or ""))

	ui.el("dt-plan-title", "dt-root", "h3")
	ui.text("dt-plan-title", "Plan")
	ui.el("dt-plan", "dt-root", "div")
	local plan = m.plan or {}
	local planCount = math.min(#plan, 50)
	if planCount == 0 then
		ui.el("dt-plan-empty", "dt-plan", "p")
		ui.classes("dt-plan-empty", "wb-muted")
		ui.text("dt-plan-empty", "No plan steps published yet.")
	end
	for i = 1, planCount do
		local step = plan[i]
		local sTable = if type(step) == "table" then step else { text = step }
		local stepId = tostring(sTable.id or i)
		local sKey = "dt-plan-" .. stepId
		ui.el(sKey, "dt-plan", "div")
		ui.classes(sKey, "wb-plan-step")
		local st = tostring(sTable.status or "pending")
		local stLabel = sh and sh.statusLabel and sh.statusLabel(st) or st
		ui.attr(sKey, "data-status", st)
		ui.text(sKey, stLabel .. " · " .. tostring(sTable.title or sTable.text or sTable.summary or stepId))
	end

	ui.el("dt-timeline-title", "dt-root", "h3")
	ui.text("dt-timeline-title", "Recent activity")
	ui.el("dt-timeline", "dt-root", "div")
	local timeline = m.timeline or {}
	local startIdx = math.max(1, #timeline - 29)
	local shownTl = 0
	for i = startIdx, #timeline do
		local entry = timeline[i]
		if type(entry) == "table" or type(entry) == "string" then
			shownTl += 1
			local eTable = if type(entry) == "table" then entry else { text = entry }
			local entryId = tostring(eTable.id or i)
			local tlKey = "dt-tl-" .. entryId
			ui.el(tlKey, "dt-timeline", "div")
			ui.classes(tlKey, "wb-timeline-item")
			ui.text(tlKey, tostring(eTable.summary or eTable.text or eTable.message or eTable.type or entryId))
		end
	end
	if shownTl == 0 then
		ui.el("dt-tl-empty", "dt-timeline", "p")
		ui.classes("dt-tl-empty", "wb-muted")
		ui.text("dt-tl-empty", "No timeline events yet.")
	end
end

return M
