--!nonstrict
-- Workbench restricted UI bundle skeleton; all requires use manifest module stems.

local mods = {
	viewModel = require("view-model"),
	shared = require("shared"),
	overview = require("overview"),
	detail = require("detail"),
	gates = require("gates"),
	evidence = require("evidence"),
	modelMr = require("model-mr"),
	viewsMr = require("views-mr"),
	actionsMr = require("actions-mr"),
}

local function draw(ui: any, model: any)
	local moduleCount = 0
	for _ in mods do
		moduleCount += 1
	end

	local summary = "Workbench Mission Control"
	if type(model) == "table" and type(model.summary) == "string" then
		summary = model.summary
	end

	ui.el("wb-root", "", "section")
	ui.classes("wb-root", "wb-mission-root wb-mission-skeleton")
	ui.el("wb-summary", "wb-root", "p")
	ui.text("wb-summary", summary)
	ui.el("wb-module-count", "wb-root", "span")
	ui.text("wb-module-count", tostring(moduleCount))
end

return {
	mount = function(ui: any, model: any)
		draw(ui, model)
	end,

	update = function(ui: any, model: any)
		draw(ui, model)
	end,

	event = function(ui: any, ev: any)
		if type(ev) == "table" and ev.ev == "click" and ev.key == "wb-refresh" then
			ui.send("wb-refresh", "refresh", "1")
		end
	end,
}
