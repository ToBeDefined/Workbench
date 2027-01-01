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
	rec.text("omni-title", "快速新建任务")
	local offline = m.offline == true or m.bridgeConnected == false
	rec.el("omni-conn", "omni-head", "span")
	rec.classes("omni-conn", offline and "workstation-omni-conn is-offline" or "workstation-omni-conn")
	rec.text("omni-conn", offline and "服务未连接 · 离线" or "工作台在线 · 自主闭环")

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

	local contract = shared.contract
	local cwdPlaceholder = (contract and contract.OMNI_CWD_PLACEHOLDER) or "默认当前目录（例如 /path/to/repo）"
	local sectionLabels = (contract and contract.SECTION_LABELS) or {}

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
			placeholder = cwdPlaceholder,
		},
	})

	local mode = tostring(m.mode or "autonomy")
	rec.el("omni-mode-label", "workstation-omni-root", "div")
	rec.attr("omni-mode-label", "id", "omni-mode-label")
	rec.classes("omni-mode-label", "workstation-omni-label")
	rec.text("omni-mode-label", sectionLabels.mode or "执行方式")
	rec.el("omni-modes", "workstation-omni-root", "div")
	rec.classes("omni-modes", "workstation-omni-pill-row")
	rec.attr("omni-modes", "role", "group")
	rec.attr("omni-modes", "aria-labelledby", "omni-mode-label")
	pill(rec, "omni-mode:autonomy", "omni-modes", "自主闭环 (验收+自修复)", mode == "autonomy")
	pill(rec, "omni-mode:workflow", "omni-modes", "阶段流水线", mode == "workflow")
	pill(rec, "omni-mode:session", "omni-modes", "交互直跑", mode == "session")
	local modeHint = contract and contract.modeHint and contract.modeHint(mode) or ""
	if modeHint ~= "" then
		rec.el("omni-mode-hint", "workstation-omni-root", "p")
		rec.classes("omni-mode-hint", "workstation-omni-group-hint")
		rec.text("omni-mode-hint", modeHint)
	end

	local iso = tostring(m.isolationMode or "worktree")
	rec.el("omni-iso-label", "workstation-omni-root", "div")
	rec.attr("omni-iso-label", "id", "omni-iso-label")
	rec.classes("omni-iso-label", "workstation-omni-label")
	rec.text("omni-iso-label", sectionLabels.isolation or "工作区隔离策略")
	rec.el("omni-iso-row", "workstation-omni-root", "div")
	rec.classes("omni-iso-row", "workstation-omni-pill-row")
	rec.attr("omni-iso-row", "role", "group")
	rec.attr("omni-iso-row", "aria-labelledby", "omni-iso-label")
	pill(rec, "omni-iso:worktree", "omni-iso-row", "worktree", iso == "worktree")
	pill(rec, "omni-iso:pool", "omni-iso-row", "目录池", iso == "pool")
	pill(rec, "omni-iso:in-place", "omni-iso-row", "原地互斥", iso == "in-place")
	pill(rec, "omni-iso:auto", "omni-iso-row", "auto", iso == "auto")
	local isoHint = contract and contract.isoDesc and contract.isoDesc(iso) or ""
	if isoHint ~= "" then
		rec.el("omni-iso-hint", "workstation-omni-root", "p")
		rec.classes("omni-iso-hint", "workstation-omni-group-hint")
		rec.text("omni-iso-hint", isoHint)
	end

	local au = tostring(m.autonomyProfile or "A2")
	rec.el("omni-auto-label", "workstation-omni-root", "div")
	rec.attr("omni-auto-label", "id", "omni-auto-label")
	rec.classes("omni-auto-label", "workstation-omni-label")
	rec.text("omni-auto-label", sectionLabels.autonomy or "自治级别")
	rec.el("omni-auto-row", "workstation-omni-root", "div")
	rec.classes("omni-auto-row", "workstation-omni-pill-row")
	rec.attr("omni-auto-row", "role", "group")
	rec.attr("omni-auto-row", "aria-labelledby", "omni-auto-label")
	pill(rec, "omni-auto:A2", "omni-auto-row", "A2", au == "A2")
	pill(rec, "omni-auto:A3", "omni-auto-row", "A3", au == "A3")
	pill(rec, "omni-auto:A4", "omni-auto-row", "A4", au == "A4")
	local autoHint = contract and contract.autoDesc and contract.autoDesc(au) or ""
	if autoHint ~= "" then
		rec.el("omni-auto-hint", "workstation-omni-root", "p")
		rec.classes("omni-auto-hint", "workstation-omni-group-hint")
		rec.text("omni-auto-hint", autoHint)
	end

	local errText = nil
	if m.error ~= nil and tostring(m.error) ~= "" then
		errText = tostring(m.error)
	elseif offline then
		local detail = (type(m.lastError) == "string" and m.lastError ~= "") and ("（" .. m.lastError .. "）") or ""
		errText = "服务当前未连接，恢复连接后即可发起任务" .. detail
	end
	if errText ~= nil then
		shared.liveBanner(rec, "omni-error", "workstation-omni-root", errText, "alert", "workstation-omni-error")
	end

	rec.el("omni-foot", "workstation-omni-root", "div")
	rec.classes("omni-foot", "workstation-omni-foot")
	rec.el("omni-hint", "omni-foot", "span")
	rec.classes("omni-hint", "workstation-omni-hint")
	rec.text("omni-hint", offline and "服务离线，暂时无法提交任务 · Esc 关闭" or "点击开始执行将调用模型 · Esc 关闭")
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
	shared.busyButton(rec, "omni-submit", "omni-btns", busy and "正在启动…" or (offline and "服务离线" or "开始执行"), disabled, {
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
