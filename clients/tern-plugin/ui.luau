--!nonstrict
-- Workbench restricted UI bundle wired to view-model and the tab view modules via bare stems.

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

local TAB_ROOTS = {
	overview = "ov-root",
	detail = "dt-root",
	gates = "gt-root",
	evidence = "ev-root",
}

local deps = { shared = shared }

local lastTab: string? = nil
local lastCounts = { tasks = -1, gates = -1, evidence = -1, failures = -1 }

local function safeRemove(ui: any, key: string)
	if type(ui.remove) == "function" then
		pcall(ui.remove, key)
	end
end

local function currentTab(model: any): string
	local tab = "overview"
	if type(model) == "table" then
		local raw = model.activeTab or model.selectedTab
		if type(raw) == "string" and TAB_VIEWS[raw] ~= nil then
			tab = raw
		end
	end
	return tab
end

local function drawChrome(ui: any, tab: string)
	ui.el("wb-root", "", "section")
	ui.classes("wb-root", "wb-mission-root wb-mission")
	ui.el("wb-tabs", "wb-root", "div")
	ui.classes("wb-tabs", "wb-tabs")
	for _, item in TAB_LABELS do
		local key = "tab-" .. item.id
		ui.el(key, "wb-tabs", "button")
		ui.classes(key, if item.id == tab then "wb-tab selected" else "wb-tab")
		ui.attr(key, "type", "button")
		ui.attr(key, "data-tab", item.id)
		ui.text(key, item.label)
		ui.bind(key, "click")
	end
end

local function draw(ui: any, model: any, forceClean: boolean)
	local m = type(model) == "table" and model or {}
	local tab = currentTab(m)

	if forceClean or lastTab == nil then
		for _, rootKey in TAB_ROOTS do
			safeRemove(ui, rootKey)
		end
	else
		local tCount = #(m.tasks or {})
		local gCount = #(m.gates or {})
		local eCount = #(m.evidence or {})
		local fCount = #(m.failures or {})
		local shrank = false
		if tab == "overview" and lastCounts.tasks >= 0 and tCount < lastCounts.tasks then
			shrank = true
		elseif tab == "gates" and lastCounts.gates >= 0 and gCount < lastCounts.gates then
			shrank = true
		elseif tab == "evidence" then
			if lastCounts.evidence >= 0 and eCount < lastCounts.evidence then
				shrank = true
			end
			if lastCounts.failures >= 0 and fCount < lastCounts.failures then
				shrank = true
			end
		end

		if tab ~= lastTab or shrank then
			for _, rootKey in TAB_ROOTS do
				safeRemove(ui, rootKey)
			end
		end
	end

	drawChrome(ui, tab)
	TAB_VIEWS[tab].render(ui, m, deps)

	lastTab = tab
	lastCounts = {
		tasks = #(m.tasks or {}),
		gates = #(m.gates or {}),
		evidence = #(m.evidence or {}),
		failures = #(m.failures or {}),
	}
end

return {
	mount = function(ui: any, model: any)
		draw(ui, model, true)
	end,

	update = function(ui: any, model: any)
		draw(ui, model, false)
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
