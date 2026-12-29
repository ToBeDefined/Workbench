--!nonstrict
-- Workbench restricted UI bundle wired to view-model and the tab view modules via bare stems.
-- Uses a per-mount-instance declarative tree diff over the keyed bundle `ui` API so re-renders
-- never leave stale nodes behind, and renders compact views for sidebar/statusbar mounts.

local viewModel = require("view-model")
local shared = require("shared")
local overview = require("overview")
local detail = require("detail")
local gates = require("gates")
local evidence = require("evidence")

local TAB_VIEWS = {
	overview = overview,
	detail = detail,
	gates = gates,
	evidence = evidence,
}

local TAB_LABELS = {
	{ id = "overview", label = "Overview" },
	{ id = "detail", label = "Detail" },
	{ id = "gates", label = "Gates" },
	{ id = "evidence", label = "Evidence" },
}

local deps = { shared = shared }
local prevState = nil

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
	prevState = shared.applyTree(ui, prevState, ctx)
end

return {
	mount = function(ui: any, model: any)
		prevState = nil
		renderInstance(ui, model)
	end,

	update = function(ui: any, model: any)
		renderInstance(ui, model)
	end,

	event = function(ui: any, ev: any)
		if type(ev) ~= "table" then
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
