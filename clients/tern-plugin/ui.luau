--!nonstrict
-- Workbench restricted UI bundle wired to view-model and the tab view modules via bare stems.
-- Uses a per-mount-instance declarative tree diff over the keyed bundle `ui` API so re-renders
-- never leave stale nodes behind, and renders compact views for sidebar/statusbar mounts.

local launch = require("launch")
local viewModel = require("view-model")
local shared = require("shared")
local overview = require("overview")
local detail = require("detail")
local gates = require("gates")
local evidence = require("evidence")
local viewsMr = require("views-mr")

local TAB_VIEWS = {
	launch = launch,
	overview = overview,
	detail = detail,
	gates = gates,
	evidence = evidence,
	mr = viewsMr,
}

local TAB_LABELS = {
	{ id = "launch", label = "New Task" },
	{ id = "overview", label = "Overview" },
	{ id = "detail", label = "Detail" },
	{ id = "gates", label = "Gates" },
	{ id = "evidence", label = "Evidence" },
	{ id = "mr", label = "MR" },
}

local deps = { shared = shared, viewsMr = viewsMr }
local prevState = nil
local prevEmbedTokens = {}
local lastMrSelection = { mrIid = nil, path = nil }

local function currentTab(model)
	local tab = "overview"
	if type(model) == "table" then
		local raw = model.activeTab or model.selectedTab
		if type(raw) == "string" and TAB_VIEWS[raw] ~= nil then
			tab = raw
		end
	end
	return tab
end

local function drawChrome(rec, tab)
	rec.el("wb-root", "", "section")
	rec.classes("wb-root", "wb-mission-root wb-mission")
	rec.el("wb-tabs", "wb-root", "div")
	rec.classes("wb-tabs", "wb-tabs")
	for _, item in TAB_LABELS do
		local key = "tab-" .. item.id
		rec.el(key, "wb-tabs", "button")
		rec.classes(key, if item.id == tab then "wb-tab selected" else "wb-tab")
		rec.attr(key, "type", "button")
		rec.attr(key, "data-tab", item.id)
		rec.text(key, item.label)
		rec.bind(key, "click")
	end
end

local function drawStatusbar(rec, m)
	rec.el("wb-statusbar-widget", "", "span")
	rec.classes("wb-statusbar-widget", "wb-statusbar-widget")
	rec.text("wb-statusbar-widget", tostring(m.text or "WB"))
end

local function drawSidebar(rec, m)
	rec.el("wb-sidebar-root", "", "section")
	rec.classes("wb-sidebar-root", "wb-sidebar-root")
	rec.el("wb-sidebar-title", "wb-sidebar-root", "h3")
	rec.text("wb-sidebar-title", "Mission Control")
	local shown = 0
	for _, task in m.tasks or {} do
		if type(task) == "table" and task.id ~= nil and shown < 8 then
			shown += 1
			local id = tostring(task.id)
			local key = "task-row-" .. id
			rec.el(key, "wb-sidebar-root", "div")
			rec.classes(key, "wb-task-row")
			rec.attr(key, "data-task-id", id)
			rec.attr(key, "role", "button")
			rec.text(key, tostring(task.title or id))
			rec.bind(key, "click")
		end
	end
	local gatesShown = tonumber(m.pendingGateCount) or 0
	rec.el("wb-sidebar-gates", "wb-sidebar-root", "p")
	rec.classes("wb-sidebar-gates", "wb-muted")
	rec.text("wb-sidebar-gates", "Pending gates: " .. tostring(gatesShown))
end

local function renderInstance(ui, model)
	local m = type(model) == "table" and model or {}
	local rec, ctx = shared.beginTree()
	if shared.isStatusbarModel(m) then
		drawStatusbar(rec, m)
	elseif shared.isBlockModel(m) or next(m) == nil then
		local tab = currentTab(m)
		drawChrome(rec, tab)
		TAB_VIEWS[tab].render(rec, m, deps)
	else
		drawSidebar(rec, m)
	end
	local oldPrev = prevState
	prevState = shared.applyTree(ui, prevState, ctx)

	-- shared.applyTree replays el/text/attr/classes/bind; native embeds need explicit ui.embed replay.
	if type(ui.embed) == "function" then
		local nextEmbedTokens = {}
		local ctxNodes = (type(ctx) == "table" and type(ctx.nodes) == "table") and ctx.nodes or {}
		local ctxOrder = (type(ctx) == "table" and type(ctx.order) == "table") and ctx.order or {}
		for _, k in ipairs(ctxOrder) do
			local node = ctxNodes[k]
			if type(node) == "table" and type(node.embed) == "table" then
				local key = tostring(k)
				local token = tostring(node.embed.token or "")
				nextEmbedTokens[key] = token
				local oldToken = prevEmbedTokens[key]
				if oldToken ~= token or (type(oldPrev) == "table" and type(oldPrev.nodes) == "table" and oldPrev.nodes[key] == nil) then
					pcall(function()
						ui.embed(key, tostring(node.embed.kind or "native"), token)
					end)
				end
			end
		end
		prevEmbedTokens = nextEmbedTokens
	end

	if type(m) == "table" then
		lastMrSelection.mrIid = m.selectedMrIid or (type(m.mrPanel) == "table" and m.mrPanel.selectedMrIid)
		lastMrSelection.path = m.selectedDiffFile or (type(m.mrPanel) == "table" and m.mrPanel.selectedDiffFile)
	end
end

local function handleMrUiEvent(ui: any, ev: any): boolean
	local key = tostring(ev.key or "")
	local evName = tostring(ev.ev or "")

	if key == "mr-ci-toggle" and evName == "click" then
		ui.send("mr-panel", "toggle_ci", "")
		return true
	end

	local mrRowIid = string.match(key, "^mr%-row:(.+)$")
	if mrRowIid and evName == "click" then
		ui.send("mr-panel", "select_mr", mrRowIid)
		return true
	end

	local filePath = string.match(key, "^mr%-file:%d+:(.+)$")
	if filePath and evName == "click" then
		ui.send("mr-panel", "select_diff_file", filePath)
		return true
	end

	if key == "mr-open-native-review" and evName == "click" then
		local p = tostring(ev.value or lastMrSelection.path or "")
		ui.send("mr-intent:open_native_review", p, tostring(lastMrSelection.mrIid or ""))
		return true
	end

	local adoptId = string.match(key, "^mr%-adopt:(.+)$")
	if adoptId and evName == "click" then
		ui.send("mr-intent:adopt_finding", adoptId, tostring(lastMrSelection.mrIid or ""))
		return true
	end

	local dismissId = string.match(key, "^mr%-dismiss:(.+)$")
	if dismissId and evName == "click" then
		ui.send("mr-intent:dismiss_finding", dismissId, tostring(lastMrSelection.mrIid or ""))
		return true
	end

	local replyId = string.match(key, "^mr%-reply:(.+)$")
	if replyId and evName == "click" then
		ui.send("mr-intent:reply_mr_discussion", replyId, tostring(lastMrSelection.mrIid or ""))
		return true
	end

	if string.sub(key, 1, 3) == "mr-" and evName == "click" then
		ui.send(key, "click", ev.value ~= nil and tostring(ev.value) or "")
		return true
	end

	return false
end

return {
	mount = function(ui: any, model: any)
		prevState = nil
		prevEmbedTokens = {}
		renderInstance(ui, model)
	end,

	update = function(ui: any, model: any)
		renderInstance(ui, model)
	end,

	event = function(ui: any, ev: any)
		if type(ev) ~= "table" then
			return
		end
		if handleMrUiEvent(ui, ev) then
			return
		end
		local k, n, v = viewModel.encodeUiEvent(ev)
		if k ~= nil then
			ui.send(k, n, v)
			return
		end
		if ev.ev == "click" or ev.ev == "input" or ev.ev == "submit" then
			ui.send(tostring(ev.key or ""), tostring(ev.ev), ev.value ~= nil and tostring(ev.value) or "")
		end
	end,
}
