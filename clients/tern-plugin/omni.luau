--!nonstrict
-- Restricted UI bundle for the Omni modal ([ui.omni]). Reuses shared beginTree/applyTree keyed reconciler.

local okShared, sharedMod = pcall(require, "shared")
local shared = if okShared then sharedMod else require("./views/shared")

local prevState = nil

local function pill(ui, key, parent, text, active)
	ui.el(key, parent, "button")
	ui.attr(key, "type", "button")
	ui.classes(key, active and "workstation-omni-pill is-active" or "workstation-omni-pill")
	ui.text(key, text)
	ui.attr(key, "data-pill", key)
	ui.bind(key, "click")
end

local function draw(ui: any, model: any)
	local m = type(model) == "table" and model or {}
	local rec, ctx = shared.beginTree()

	rec.el("workstation-omni-root", "", "section")
	rec.classes("workstation-omni-root", "workstation-omni-root")

	rec.el("omni-head", "workstation-omni-root", "div")
	rec.classes("omni-head", "workstation-omni-head")
	rec.el("omni-title", "omni-head", "h3")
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
			rec.el(k, "omni-chips", "div")
			rec.classes(k, "workstation-omni-chip")
			rec.el(k .. "-t", k, "span")
			rec.classes(k .. "-t", "workstation-omni-chip-text")
			rec.text(k .. "-t", tostring(type(c) == "table" and c.label or c))
			local rm = "omni-chip-remove:" .. tostring(i)
			rec.el(rm, k, "button")
			rec.attr(rm, "type", "button")
			rec.classes(rm, "workstation-omni-chip-x")
			rec.text(rm, "×")
			rec.bind(rm, "click")
		end
	end

	rec.el("omni-goal", "workstation-omni-root", "textarea")
	rec.classes("omni-goal", "workstation-omni-textarea")
	rec.attr("omni-goal", "value", tostring(m.goal or ""))
	rec.attr("omni-goal", "placeholder", "要达成什么目标？可附验收标准、边界约束。例：修复当前文件中的空指针崩溃并补充单测验证…")
	rec.attr("omni-goal", "rows", "4")
	rec.bind("omni-goal", "input")

	rec.el("omni-cwd-row", "workstation-omni-root", "div")
	rec.classes("omni-cwd-row", "workstation-omni-cwd-row")
	rec.el("omni-cwd-label", "omni-cwd-row", "span")
	rec.classes("omni-cwd-label", "workstation-omni-label")
	rec.text("omni-cwd-label", "工程目录")
	rec.el("omni-goal-cwd", "omni-cwd-row", "input")
	rec.classes("omni-goal-cwd", "workstation-omni-input")
	rec.attr("omni-goal-cwd", "type", "text")
	rec.attr("omni-goal-cwd", "value", tostring(m.cwd or ""))
	rec.attr("omni-goal-cwd", "placeholder", "默认当前目录")
	rec.bind("omni-goal-cwd", "input")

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
		rec.el("omni-error", "workstation-omni-root", "p")
		rec.classes("omni-error", "workstation-omni-error")
		rec.text("omni-error", errText)
	end

	rec.el("omni-foot", "workstation-omni-root", "div")
	rec.classes("omni-foot", "workstation-omni-foot")
	rec.el("omni-hint", "omni-foot", "span")
	rec.classes("omni-hint", "workstation-omni-hint")
	rec.text("omni-hint", offline and "Core 离线，暂时无法提交任务 · Esc 关闭" or "点击开始执行将调用模型 · Esc 关闭")
	rec.el("omni-btns", "omni-foot", "div")
	rec.classes("omni-btns", "workstation-omni-btn-group")

	pill(rec, "omni-cancel", "omni-btns", "取消", false)
	local busy = m.busy == true
	local disabled = busy or offline
	rec.el("omni-submit", "omni-btns", "button")
	rec.attr("omni-submit", "type", "button")
	if disabled then
		rec.attr("omni-submit", "disabled", "true")
	end
	rec.classes("omni-submit", disabled and "workstation-omni-primary is-disabled" or "workstation-omni-primary")
	rec.text("omni-submit", busy and "正在启动…" or (offline and "Core 离线" or "开始执行"))
	if not disabled then
		rec.bind("omni-submit", "click")
	end

	rec.el("omni-submit-warroom", "omni-btns", "button")
	rec.attr("omni-submit-warroom", "type", "button")
	if disabled then
		rec.attr("omni-submit-warroom", "disabled", "true")
	end
	rec.classes("omni-submit-warroom", disabled and "workstation-omni-secondary is-disabled" or "workstation-omni-secondary")
	rec.text("omni-submit-warroom", "执行并开作战室")
	if not disabled then
		rec.bind("omni-submit-warroom", "click")
	end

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
