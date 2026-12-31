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
		baseClass = "workstation-omni-pill",
		attrs = { ["data-pill"] = key },
	})
end

local function draw(ui: any, model: any)
	local m = type(model) == "table" and model or {}
	local rec, ctx = shared.beginTree()

	rec.el("workstation-omni-root", "", "section")
	rec.classes("workstation-omni-root", "workstation-omni-root")
	rec.attr("workstation-omni-root", "role", "dialog")
	rec.attr("workstation-omni-root", "aria-modal", "true")
	rec.attr("workstation-omni-root", "aria-labelledby", "omni-title")

	rec.el("omni-head", "workstation-omni-root", "div")
	rec.classes("omni-head", "workstation-omni-head")
	rec.el("omni-title", "omni-head", "h1")
	rec.attr("omni-title", "id", "omni-title")
	rec.classes("omni-title", "workstation-omni-title")
	rec.text("omni-title", "下达给 Super-agent 的任务")
	local offline = m.offline == true or m.bridgeConnected == false
	rec.el("omni-conn", "omni-head", "span")
	rec.classes("omni-conn", offline and "workstation-omni-conn is-offline" or "workstation-omni-conn")
	rec.text("omni-conn", offline and "Core 未连接 · 离线" or "Core 在线 · 自主闭环")

	local chips = type(m.chips) == "table" and m.chips or {}
	if #chips > 0 then
		rec.el("omni-chips", "workstation-omni-root", "div")
		rec.classes("omni-chips", "workstation-omni-chips")
		for i, c in ipairs(chips) do
			local k = "omni-chip-" .. tostring(i)
			local chipLabel = tostring(type(c) == "table" and c.label or c)
			rec.el(k, "omni-chips", "div")
			rec.classes(k, "workstation-omni-chip")
			rec.el(k .. "-t", k, "span")
			rec.classes(k .. "-t", "workstation-omni-chip-text")
			rec.text(k .. "-t", chipLabel)
			local rm = "omni-chip-remove:" .. tostring(i)
			rec.el(rm, k, "button")
			rec.attr(rm, "type", "button")
			rec.attr(rm, "aria-label", "移除 " .. chipLabel)
			rec.classes(rm, "workstation-omni-chip-x")
			rec.text(rm, "×")
			rec.bind(rm, "click")
		end
	end

	shared.labeledField(rec, {
		controlKey = "omni-goal",
		parent = "workstation-omni-root",
		tag = "textarea",
		classes = "workstation-omni-textarea",
		id = "omni-goal",
		ariaLabel = "任务目标描述",
		attrs = {
			value = tostring(m.goal or ""),
			placeholder = "要达成什么目标？可附验收标准、边界约束。例：修复当前文件中的空指针崩溃并补充单测验证…",
			rows = "4",
		},
	})

	rec.el("omni-cwd-row", "workstation-omni-root", "div")
	rec.classes("omni-cwd-row", "workstation-omni-cwd-row")
	shared.labeledField(rec, {
		labelKey = "omni-cwd-label",
		labelParent = "omni-cwd-row",
		labelClass = "workstation-omni-label",
		labelText = "工程目录",
		controlKey = "omni-goal-cwd",
		parent = "omni-cwd-row",
		tag = "input",
		classes = "workstation-omni-input",
		attrs = {
			type = "text",
			value = tostring(m.cwd or ""),
			placeholder = "默认当前目录",
		},
	})

	rec.el("omni-mode-label", "workstation-omni-root", "div")
	rec.classes("omni-mode-label", "workstation-omni-label")
	rec.text("omni-mode-label", "执行方式")
	rec.el("omni-modes", "workstation-omni-root", "div")
	rec.classes("omni-modes", "workstation-omni-pill-row")
	pill(rec, "omni-mode:autonomy", "omni-modes", "自主闭环 (验收+自修复)", (m.mode or "autonomy") == "autonomy")
	pill(rec, "omni-mode:workflow", "omni-modes", "阶段流水线", m.mode == "workflow")
	pill(rec, "omni-mode:session", "omni-modes", "交互直跑", m.mode == "session")

	rec.el("omni-iso-label", "workstation-omni-root", "div")
	rec.classes("omni-iso-label", "workstation-omni-label")
	rec.text("omni-iso-label", "隔离与自治")
	rec.el("omni-iso-row", "workstation-omni-root", "div")
	rec.classes("omni-iso-row", "workstation-omni-pill-row")
	local iso = m.isolationMode or "worktree"
	pill(rec, "omni-iso:worktree", "omni-iso-row", "worktree", iso == "worktree")
	pill(rec, "omni-iso:pool", "omni-iso-row", "目录池", iso == "pool")
	pill(rec, "omni-iso:in-place", "omni-iso-row", "原地互斥", iso == "in-place")
	pill(rec, "omni-iso:auto", "omni-iso-row", "auto", iso == "auto")

	local au = m.autonomyProfile or "A2"
	pill(rec, "omni-auto:A2", "omni-iso-row", "A2", au == "A2")
	pill(rec, "omni-auto:A3", "omni-iso-row", "A3", au == "A3")
	pill(rec, "omni-auto:A4", "omni-iso-row", "A4", au == "A4")

	local errText = nil
	if m.error ~= nil and tostring(m.error) ~= "" then
		errText = tostring(m.error)
	elseif offline then
		local detail = (type(m.lastError) == "string" and m.lastError ~= "") and ("（" .. m.lastError .. "）") or ""
		errText = "Core 当前未连接，恢复连接后即可发起任务" .. detail
	end
	if errText ~= nil then
		shared.liveBanner(rec, "omni-error", "workstation-omni-root", errText, "alert", "workstation-omni-error")
	end

	rec.el("omni-foot", "workstation-omni-root", "div")
	rec.classes("omni-foot", "workstation-omni-foot")
	rec.el("omni-hint", "omni-foot", "span")
	rec.classes("omni-hint", "workstation-omni-hint")
	rec.text("omni-hint", offline and "Core 离线，暂时无法提交任务 · Esc 关闭" or "点击开始执行将调用模型 · Esc 关闭")
	rec.el("omni-btns", "omni-foot", "div")
	rec.classes("omni-btns", "workstation-omni-btn-group")

	rec.el("omni-cancel", "omni-btns", "button")
	rec.attr("omni-cancel", "type", "button")
	rec.classes("omni-cancel", "workstation-omni-pill")
	rec.attr("omni-cancel", "data-pill", "omni-cancel")
	rec.text("omni-cancel", "取消")
	rec.bind("omni-cancel", "click")

	local busy = m.busy == true
	local disabled = busy or offline
	shared.busyButton(rec, "omni-submit", "omni-btns", busy and "正在启动…" or (offline and "Core 离线" or "开始执行"), disabled, {
		baseClass = "workstation-omni-primary",
	})

	shared.busyButton(rec, "omni-submit-warroom", "omni-btns", "执行并开作战室", disabled, {
		baseClass = "workstation-omni-secondary",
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
