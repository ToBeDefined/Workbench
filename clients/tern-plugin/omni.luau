--!nonstrict
-- Restricted UI bundle for the Omni modal ([ui.omni]). Reuses shared beginTree/applyTree keyed reconciler.

local shared = (function()
	local ok, mod = pcall(function() return require("shared") end)
	if ok then
		return mod
	end
	return require("./views/shared")
end)()

local prevState = nil

local function pill(ui, key, parent, text, active)
	shared.toggleButton(ui, key, parent, text, active, {
		baseClass = "wb-omni-pill",
		attrs = { ["data-pill"] = key },
	})
end

local function draw(ui: any, model: any)
	local m = type(model) == "table" and model or {}
	local rec, ctx = shared.beginTree()

	rec.el("wb-omni-root", "", "section")
	rec.classes("wb-omni-root", "wb-omni-root")
	rec.attr("wb-omni-root", "role", "dialog")
	rec.attr("wb-omni-root", "aria-modal", "true")
	rec.attr("wb-omni-root", "aria-labelledby", "omni-title")

	rec.el("omni-head", "wb-omni-root", "div")
	rec.classes("omni-head", "wb-omni-head")
	rec.el("omni-title", "omni-head", "h1")
	rec.attr("omni-title", "id", "omni-title")
	rec.classes("omni-title", "wb-omni-title")
	rec.text("omni-title", "下达给 Super-agent 的任务")
	rec.el("omni-conn", "omni-head", "span")
	rec.classes("omni-conn", "wb-omni-conn")
	rec.text("omni-conn", "Core 在线 · 自主闭环")

	local chips = type(m.chips) == "table" and m.chips or {}
	if #chips > 0 then
		rec.el("omni-chips", "wb-omni-root", "div")
		rec.classes("omni-chips", "wb-omni-chips")
		for i, c in ipairs(chips) do
			local k = "omni-chip-" .. tostring(i)
			local chipLabel = tostring(type(c) == "table" and c.label or c)
			rec.el(k, "omni-chips", "div")
			rec.classes(k, "wb-omni-chip")
			rec.el(k .. "-t", k, "span")
			rec.classes(k .. "-t", "wb-omni-chip-text")
			rec.text(k .. "-t", chipLabel)
			local rm = "omni-chip-remove:" .. tostring(i)
			rec.el(rm, k, "button")
			rec.attr(rm, "type", "button")
			rec.attr(rm, "aria-label", "移除 " .. chipLabel)
			rec.classes(rm, "wb-omni-chip-x")
			rec.text(rm, "×")
			rec.bind(rm, "click")
		end
	end

	shared.labeledField(rec, {
		controlKey = "omni-goal",
		parent = "wb-omni-root",
		tag = "textarea",
		classes = "wb-omni-textarea",
		id = "omni-goal",
		ariaLabel = "任务目标描述",
		attrs = {
			value = tostring(m.goal or ""),
			placeholder = "要达成什么目标？可附验收标准、边界约束。例：修复当前文件中的空指针崩溃并补充单测验证…",
			rows = "4",
		},
	})

	rec.el("omni-cwd-row", "wb-omni-root", "div")
	rec.classes("omni-cwd-row", "wb-omni-cwd-row")
	shared.labeledField(rec, {
		labelKey = "omni-cwd-label",
		labelParent = "omni-cwd-row",
		labelClass = "wb-omni-label",
		labelText = "工程目录",
		controlKey = "omni-goal-cwd",
		parent = "omni-cwd-row",
		tag = "input",
		classes = "wb-omni-input",
		attrs = {
			type = "text",
			value = tostring(m.cwd or ""),
			placeholder = "默认当前目录",
		},
	})

	rec.el("omni-mode-label", "wb-omni-root", "div")
	rec.classes("omni-mode-label", "wb-omni-label")
	rec.text("omni-mode-label", "执行方式")
	rec.el("omni-modes", "wb-omni-root", "div")
	rec.classes("omni-modes", "wb-omni-pill-row")
	pill(rec, "omni-mode:autonomy", "omni-modes", "自主闭环 (验收+自修复)", (m.mode or "autonomy") == "autonomy")
	pill(rec, "omni-mode:workflow", "omni-modes", "阶段流水线", m.mode == "workflow")
	pill(rec, "omni-mode:session", "omni-modes", "交互直跑", m.mode == "session")

	rec.el("omni-iso-label", "wb-omni-root", "div")
	rec.classes("omni-iso-label", "wb-omni-label")
	rec.text("omni-iso-label", "隔离与自治")
	rec.el("omni-iso-row", "wb-omni-root", "div")
	rec.classes("omni-iso-row", "wb-omni-pill-row")
	local iso = m.isolationMode or "worktree"
	pill(rec, "omni-iso:worktree", "omni-iso-row", "worktree", iso == "worktree")
	pill(rec, "omni-iso:pool", "omni-iso-row", "目录池", iso == "pool")
	pill(rec, "omni-iso:in-place", "omni-iso-row", "原地互斥", iso == "in-place")
	pill(rec, "omni-iso:auto", "omni-iso-row", "auto", iso == "auto")

	local au = m.autonomyProfile or "A2"
	pill(rec, "omni-auto:A2", "omni-iso-row", "A2", au == "A2")
	pill(rec, "omni-auto:A3", "omni-iso-row", "A3", au == "A3")
	pill(rec, "omni-auto:A4", "omni-iso-row", "A4", au == "A4")

	if m.error ~= nil and tostring(m.error) ~= "" then
		shared.liveBanner(rec, "omni-error", "wb-omni-root", tostring(m.error), "alert", "wb-omni-error")
	end

	rec.el("omni-foot", "wb-omni-root", "div")
	rec.classes("omni-foot", "wb-omni-foot")
	rec.el("omni-hint", "omni-foot", "span")
	rec.classes("omni-hint", "wb-omni-hint")
	rec.text("omni-hint", "点击开始执行将调用模型 · Esc 关闭")
	rec.el("omni-btns", "omni-foot", "div")
	rec.classes("omni-btns", "wb-omni-btn-group")

	rec.el("omni-cancel", "omni-btns", "button")
	rec.attr("omni-cancel", "type", "button")
	rec.classes("omni-cancel", "wb-omni-pill")
	rec.attr("omni-cancel", "data-pill", "omni-cancel")
	rec.text("omni-cancel", "取消")
	rec.bind("omni-cancel", "click")

	local busy = m.busy == true
	shared.busyButton(rec, "omni-submit", "omni-btns", busy and "正在启动…" or "开始执行", busy, {
		baseClass = "wb-omni-primary",
	})

	shared.busyButton(rec, "omni-submit-warroom", "omni-btns", "执行并开作战室", busy, {
		baseClass = "wb-omni-secondary",
	})

	prevState = shared.applyTree(ui, prevState, ctx)
end

return {
	mount = function(ui: any, model: any)
		prevState = nil
		draw(ui, model)
	end,
	update = function(ui: any, model: any)
		draw(ui, model)
	end,
	event = function(ui: any, ev: any)
		if type(ev) ~= "table" then
			return
		end
		local k = tostring(ev.key or "")
		local n = tostring(ev.ev or "")
		ui.send(k, n, ev.value ~= nil and tostring(ev.value) or "")
	end,
}
