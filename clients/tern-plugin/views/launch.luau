--!nonstrict
-- New Task composer: mission brief on the left, execution contract on the right, receipt card below.

local M = {}

local FALLBACK_CWD_PLACEHOLDER = "/path/to/repo 或子仓路径"
local FALLBACK_SECTION_LABELS = {
	mode = "执行方式",
	isolation = "工作区隔离策略",
	autonomy = "自治级别",
}
local FALLBACK_MODE_DESC = {
	autonomy = "自主闭环（默认推荐）：工作台独立运行验收命令、校验代码快照、检测测试篡改、失败分诊并自动修复，已证伪假设记入账本避免重走死路。",
	workflow = "端到端自动工作流：理解需求 → 方案规格 → 计划评审 → 准备隔离工作区 → 编码实现 → 构建/设备验证 → 评审与修复。",
	session = "单会话直接执行：立即创建托管的 agent 会话并投递目标，适合小步修改与交互式调试。",
}
local FALLBACK_ISO_DESC = {
	["auto"] = "由系统按工程特征决定隔离策略（默认）。",
	["worktree"] = "为任务分配独立 Git worktree，不污染当前检出分支。",
	["pool"] = "从本地多目录槽位池申请目录并加互斥锁（适合多工作区并行开发）。",
	["in-place"] = "在当前目录原地执行，并持有写者互斥锁防止多任务踩踏。",
}
local FALLBACK_AUTO_DESC = {
	["A2"] = "A2：常规读写自动放行，涉及风险命令或越权操作时向你请求批准。",
	["A3"] = "A3：较高自主度，更多本地构建与验证步骤自动执行，关键门禁仍需确认。",
	["A4"] = "A4：高自主度闭环，推送/合并/高风险外部动作仍需人工裁决。",
}

local FALLBACK_DRIVERS = {
	{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming", "steer", "workflow" }, supportsCustomCommand = true, isFallback = true },
	{ id = "acp", label = "ACP Agent", available = true, capabilities = { "stdio" }, supportsCustomCommand = true, isFallback = true },
}

local function resolveLaunchDrivers(m, vm)
	if type(vm) == "table" and type(vm.resolveDrivers) == "function" then
		return vm.resolveDrivers(m)
	end
	if type(m.availableDrivers) == "table" and #m.availableDrivers > 0 then
		return m.availableDrivers
	end
	if type(m.capabilityManifest) == "table" and type(m.capabilityManifest.drivers) == "table" and #m.capabilityManifest.drivers > 0 then
		return m.capabilityManifest.drivers
	end
	return FALLBACK_DRIVERS
end

local function isDriverSelected(drv, driverKind: string): boolean
	if type(drv) ~= "table" or driverKind == "" then
		return false
	end
	local id = tostring(drv.id or drv.kind or "")
	if id == driverKind then
		return true
	end
	if type(drv.aliases) == "table" then
		for _, alias in drv.aliases do
			if tostring(alias) == driverKind then
				return true
			end
		end
	end
	if drv.supportsCustomCommand == true and id ~= "" then
		local prefix = string.match(driverKind, "^([^:]+):.+$")
		if prefix == id then
			return true
		end
	end
	return false
end

local function buildDriverHint(m, drivers, driverKind: string): string
	local hasLiveDrivers = type(m.availableDrivers) == "table" and #m.availableDrivers > 0
	if not hasLiveDrivers and m.capabilitiesLoaded ~= true then
		return "默认驱动列表（连接 Core 后将自动探测本机可用驱动与能力）。"
	end
	local matched = nil
	for _, drv in drivers do
		if isDriverSelected(drv, driverKind) then
			matched = drv
			break
		end
	end
	if matched == nil then
		return "自定义驱动：" .. driverKind .. "（可点击上方已探测驱动快速切换）。"
	end
	local parts = {}
	local statusTxt = if matched.available == true then "就绪" else "未检测到可执行文件"
	table.insert(parts, tostring(matched.label or matched.id) .. " · " .. statusTxt)
	if type(matched.capabilities) == "table" and #matched.capabilities > 0 then
		local capStrs = {}
		for _, c in matched.capabilities do
			table.insert(capStrs, tostring(c))
		end
		table.insert(parts, "能力：" .. table.concat(capStrs, ", "))
	end
	if matched.supportsCustomCommand == true then
		table.insert(parts, "支持自定义命令覆盖（" .. tostring(matched.id) .. ":<cmd>）")
	end
	return table.concat(parts, " · ")
end

local function pillBtn(ui, key, parent, text, active, sh, extraOpts)
	local eo = type(extraOpts) == "table" and extraOpts or {}
	local baseClass = tostring(eo.baseClass or "workstation-seg-btn")
	local attrs = { ["data-pill"] = key }
	if type(eo.attrs) == "table" then
		for k, v in eo.attrs do
			attrs[k] = v
		end
	end
	if sh and sh.toggleButton then
		sh.toggleButton(ui, key, parent, text, active, {
			baseClass = baseClass,
			attrs = attrs,
		})
		return
	end
	ui.el(key, parent, "button")
	ui.attr(key, "type", "button")
	ui.classes(key, active and (baseClass .. " is-active") or baseClass)
	ui.attr(key, "aria-pressed", active and "true" or "false")
	ui.text(key, text)
	for k, v in attrs do
		if v ~= nil then
			ui.attr(key, tostring(k), tostring(v))
		end
	end
	ui.bind(key, "click")
end

local function contractSection(ui, key, parent, label, hint)
	local labelId = key .. "-label"
	ui.el(key, parent, "div")
	ui.classes(key, "workstation-contract-row")
	ui.el(labelId, key, "div")
	ui.attr(labelId, "id", labelId)
	ui.classes(labelId, "workstation-field-label")
	ui.text(labelId, label)
	ui.el(key .. "-row", key, "div")
	ui.classes(key .. "-row", "workstation-seg-group")
	ui.attr(key .. "-row", "role", "group")
	ui.attr(key .. "-row", "aria-labelledby", labelId)
	if hint ~= nil and hint ~= "" then
		ui.el(key .. "-hint", key, "p")
		ui.classes(key .. "-hint", "workstation-field-hint")
		ui.text(key .. "-hint", hint)
	end
	return key .. "-row"
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local contract = (sh and type(sh.contract) == "table") and sh.contract or nil
	local cwdPlaceholder = (contract and contract.CWD_PLACEHOLDER) or FALLBACK_CWD_PLACEHOLDER
	local sectionLabels = (contract and type(contract.SECTION_LABELS) == "table") and contract.SECTION_LABELS or FALLBACK_SECTION_LABELS
	local modeDescMap = (contract and type(contract.MODE_DESC) == "table") and contract.MODE_DESC or FALLBACK_MODE_DESC
	local isoDescMap = (contract and type(contract.ISO_DESC) == "table") and contract.ISO_DESC or FALLBACK_ISO_DESC
	local autoDescMap = (contract and type(contract.AUTO_DESC) == "table") and contract.AUTO_DESC or FALLBACK_AUTO_DESC
	local vm = type(deps) == "table" and deps.viewModel or nil
	local form = if type(m.launchForm) == "table" then m.launchForm else {}
	local mode = tostring(form.mode or "autonomy")
	local iso = tostring(form.isolationMode or "auto")
	local autonomy = tostring(form.autonomyProfile or "A2")
	local driverKind = tostring(form.driverKind or "omp-rpc")
	local drivers = resolveLaunchDrivers(m, vm)
	local busy = m.launchBusy == true

	ui.el("ln-root", "", "section")
	ui.classes("ln-root", "workstation-view workstation-launch")

	ui.el("ln-head", "ln-root", "div")
	ui.classes("ln-head", "workstation-head-titles")
	ui.el("ln-title", "ln-head", "h2")
	ui.classes("ln-title", "workstation-page-title")
	ui.text("ln-title", "新建任务")
	ui.el("ln-lead", "ln-head", "p")
	ui.classes("ln-lead", "workstation-page-sub")
	ui.text("ln-lead", "描述你要达成的目标。只有你点击「开始执行任务」后，Core 才会真正启动 agent 会话。")

	ui.el("ln-grid", "ln-root", "div")
	ui.classes("ln-grid", "workstation-launch-grid")

	ui.el("ln-left-col", "ln-grid", "div")
	ui.classes("ln-left-col", "workstation-stack workstation-launch-left")
	ui.el("ln-brief-card", "ln-left-col", "section")
	ui.classes("ln-brief-card", "workstation-card")

	ui.el("ln-brief-head", "ln-brief-card", "div")
	ui.classes("ln-brief-head", "workstation-card-head")
	ui.el("ln-brief-title", "ln-brief-head", "h3")
	ui.classes("ln-brief-title", "workstation-card-title")
	ui.text("ln-brief-title", "目标描述")
	ui.el("ln-brief-meta", "ln-brief-head", "span")
	ui.classes("ln-brief-meta", "workstation-card-meta")
	ui.text("ln-brief-meta", "建议写清背景、约束与验收标准")

	ui.el("launch-goal", "ln-brief-card", "textarea")
	ui.classes("launch-goal", "workstation-textarea")
	ui.attr("launch-goal", "value", tostring(form.goal or ""))
	ui.attr("launch-goal", "placeholder", "例如：修复结算页优惠券重复抵扣的问题；补充对应单元测试，并在 iOS 模拟器上回归结算流程。要求：不改动对外接口，最后给出变更文件与验证结论。")
	ui.attr("launch-goal", "rows", "5")
	ui.attr("launch-goal", "aria-label", "任务目标描述")
	ui.bind("launch-goal", "input")

	ui.el("ln-path-grid", "ln-brief-card", "div")
	ui.classes("ln-path-grid", "workstation-form-grid-2")

	ui.el("ln-cwd-field", "ln-path-grid", "div")
	ui.classes("ln-cwd-field", "workstation-field workstation-cwd-field")
	if sh and sh.labeledField then
		sh.labeledField(ui, {
			labelKey = "ln-cwd-label",
			labelParent = "ln-cwd-field",
			labelClass = "workstation-field-label",
			labelText = "工程目录 (cwd)",
			controlKey = "launch-cwd",
			parent = "ln-cwd-field",
			tag = "input",
			classes = "workstation-input",
			attrs = {
				type = "text",
				value = tostring(form.cwd or ""),
				placeholder = cwdPlaceholder,
			},
		})
	else
		ui.el("ln-cwd-label", "ln-cwd-field", "label")
		ui.classes("ln-cwd-label", "workstation-field-label")
		ui.attr("ln-cwd-label", "for", "launch-cwd")
		ui.text("ln-cwd-label", "工程目录 (cwd)")
		ui.el("launch-cwd", "ln-cwd-field", "input")
		ui.classes("launch-cwd", "workstation-input")
		ui.attr("launch-cwd", "id", "launch-cwd")
		ui.attr("launch-cwd", "type", "text")
		ui.attr("launch-cwd", "value", tostring(form.cwd or ""))
		ui.attr("launch-cwd", "placeholder", cwdPlaceholder)
		ui.bind("launch-cwd", "input")
	end

	ui.el("ln-driver-field", "ln-path-grid", "div")
	ui.classes("ln-driver-field", "workstation-field workstation-driver-field")
	if sh and sh.labeledField then
		sh.labeledField(ui, {
			labelKey = "ln-driver-label",
			labelParent = "ln-driver-field",
			labelClass = "workstation-field-label",
			labelText = "Harness / Driver",
			controlKey = "launch-driver",
			parent = "ln-driver-field",
			tag = "input",
			classes = "workstation-input",
			attrs = {
				type = "text",
				value = tostring(form.driverKind or "omp-rpc"),
				placeholder = "omp-rpc",
			},
		})
	else
		ui.el("ln-driver-label", "ln-driver-field", "label")
		ui.classes("ln-driver-label", "workstation-field-label")
		ui.attr("ln-driver-label", "for", "launch-driver")
		ui.text("ln-driver-label", "Harness / Driver")
		ui.el("launch-driver", "ln-driver-field", "input")
		ui.classes("launch-driver", "workstation-input")
		ui.attr("launch-driver", "id", "launch-driver")
		ui.attr("launch-driver", "type", "text")
		ui.attr("launch-driver", "value", tostring(form.driverKind or "omp-rpc"))
		ui.attr("launch-driver", "placeholder", "omp-rpc")
		ui.bind("launch-driver", "input")
	end

	ui.el("ln-verify-field", "ln-brief-card", "div")
	ui.classes("ln-verify-field", "workstation-field")
	if sh and sh.labeledField then
		sh.labeledField(ui, {
			labelKey = "ln-verify-label",
			labelParent = "ln-verify-field",
			labelClass = "workstation-field-label",
			labelText = "独立验收命令（可选，每行一条）",
			controlKey = "launch-verify",
			parent = "ln-verify-field",
			tag = "textarea",
			classes = "workstation-textarea workstation-verify-textarea",
			attrs = {
				value = tostring(form.verifyText or ""),
				placeholder = "例如：pnpm test\n不填时自动探测工程默认 test 脚本（Core 独立运行，不信 agent 自报）",
				rows = "2",
			},
		})
	else
		ui.el("ln-verify-label", "ln-verify-field", "label")
		ui.classes("ln-verify-label", "workstation-field-label")
		ui.attr("ln-verify-label", "for", "launch-verify")
		ui.text("ln-verify-label", "独立验收命令（可选，每行一条）")
		ui.el("launch-verify", "ln-verify-field", "textarea")
		ui.classes("launch-verify", "workstation-textarea workstation-verify-textarea")
		ui.attr("launch-verify", "id", "launch-verify")
		ui.attr("launch-verify", "value", tostring(form.verifyText or ""))
		ui.attr("launch-verify", "placeholder", "例如：pnpm test\n不填时自动探测工程默认 test 脚本（Core 独立运行，不信 agent 自报）")
		ui.attr("launch-verify", "rows", "2")
		ui.bind("launch-verify", "input")
	end

	ui.el("ln-action-bar", "ln-brief-card", "div")
	ui.classes("ln-action-bar", "workstation-action-bar")
	if sh and sh.busyButton then
		sh.busyButton(ui, "launch-submit", "ln-action-bar", busy and "正在启动任务…" or "开始执行任务", busy, {
			baseClass = "workstation-btn workstation-btn-primary workstation-btn-lg",
		})
	else
		ui.el("launch-submit", "ln-action-bar", "button")
		ui.attr("launch-submit", "type", "button")
		ui.classes("launch-submit", busy and "workstation-btn workstation-btn-primary workstation-btn-lg is-disabled" or "workstation-btn workstation-btn-primary workstation-btn-lg")
		if busy then
			ui.attr("launch-submit", "disabled", "true")
			ui.attr("launch-submit", "aria-disabled", "true")
		end
		ui.text("launch-submit", busy and "正在启动任务…" or "开始执行任务")
		ui.bind("launch-submit", "click")
	end

	ui.el("launch-clear", "ln-action-bar", "button")
	ui.attr("launch-clear", "type", "button")
	ui.classes("launch-clear", "workstation-btn workstation-btn-quiet")
	ui.text("launch-clear", "清空")
	ui.bind("launch-clear", "click")

	ui.el("ln-cost-note", "ln-action-bar", "span")
	ui.classes("ln-cost-note", "workstation-cost-note")
	ui.text("ln-cost-note", "执行会调用模型并产生费用")

	if m.lastError ~= nil and tostring(m.lastError) ~= "" then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "ln-error", "ln-left-col", tostring(m.lastError), "alert", "workstation-alert workstation-alert-bad")
		else
			ui.el("ln-error", "ln-left-col", "p")
			ui.classes("ln-error", "workstation-alert workstation-alert-bad")
			ui.attr("ln-error", "role", "alert")
			ui.text("ln-error", tostring(m.lastError))
		end
	end

	ui.el("ln-config-card", "ln-grid", "section")
	ui.classes("ln-config-card", "workstation-card workstation-launch-right")
	ui.el("ln-config-head", "ln-config-card", "div")
	ui.classes("ln-config-head", "workstation-card-head")
	ui.el("ln-config-title", "ln-config-head", "h3")
	ui.classes("ln-config-title", "workstation-card-title")
	ui.text("ln-config-title", "执行契约")

	local rMode = contractSection(ui, "ln-c-mode", "ln-config-card", sectionLabels.mode or "执行方式", modeDescMap[mode])
	pillBtn(ui, "launch-mode:autonomy", rMode, "自主闭环 (默认)", mode == "autonomy", sh)
	pillBtn(ui, "launch-mode:workflow", rMode, "阶段流水线", mode == "workflow", sh)
	pillBtn(ui, "launch-mode:session", rMode, "交互直跑(无验收)", mode == "session", sh)

	local rIso = contractSection(ui, "ln-c-iso", "ln-config-card", sectionLabels.isolation or "工作区隔离策略", isoDescMap[iso])
	pillBtn(ui, "launch-iso:auto", rIso, "auto", iso == "auto", sh)
	pillBtn(ui, "launch-iso:worktree", rIso, "worktree", iso == "worktree", sh)
	pillBtn(ui, "launch-iso:pool", rIso, "pool 多目录池", iso == "pool", sh)
	pillBtn(ui, "launch-iso:in-place", rIso, "in-place 原地锁", iso == "in-place", sh)

	local rAuto = contractSection(ui, "ln-c-auto", "ln-config-card", sectionLabels.autonomy or "自治级别", autoDescMap[autonomy])
	pillBtn(ui, "launch-auto:A2", rAuto, "A2", autonomy == "A2", sh)
	pillBtn(ui, "launch-auto:A3", rAuto, "A3", autonomy == "A3", sh)
	pillBtn(ui, "launch-auto:A4", rAuto, "A4", autonomy == "A4", sh)

	local driverHint = buildDriverHint(m, drivers, driverKind)
	local rDrv = contractSection(ui, "ln-c-driver", "ln-config-card", "执行驱动 (Driver)", driverHint)
	local hasLiveDrivers = (m.capabilitiesLoaded == true) or (type(m.availableDrivers) == "table" and #m.availableDrivers > 0)
	for _, drv in drivers do
		if type(drv) == "table" and drv.id ~= nil and tostring(drv.id) ~= "" then
			local drvId = tostring(drv.id)
			local drvLabel = tostring(drv.label or drvId)
			local isUnavail = hasLiveDrivers and drv.available == false
			local btnLabel = if isUnavail then (drvLabel .. " (未就绪)") else drvLabel
			local isActive = isDriverSelected(drv, driverKind)
			pillBtn(ui, "launch-driver-opt:" .. drvId, rDrv, btnLabel, isActive, sh, {
				baseClass = isUnavail and "workstation-seg-btn is-unavailable" or "workstation-seg-btn",
				attrs = {
					["data-driver-id"] = drvId,
					["data-driver-available"] = drv.available == true and "true" or "false",
				},
			})
		end
	end

	local lr = m.launchResult
	if type(lr) == "table" and lr.taskId ~= nil then
		ui.el("ln-result", "ln-root", "section")
		ui.classes("ln-result", "workstation-card")
		ui.el("ln-result-head", "ln-result", "div")
		ui.classes("ln-result-head", "workstation-card-head")
		ui.el("ln-result-title", "ln-result-head", "h3")
		ui.classes("ln-result-title", "workstation-card-title")
		ui.text("ln-result-title", "最近一次发起已受理")
		ui.el("ln-result-badge", "ln-result-head", "span")
		ui.classes("ln-result-badge", "workstation-badge tone-accent")
		ui.text("ln-result-badge", (deps and deps.shared and deps.shared.statusTextCn and deps.shared.statusTextCn(lr.status or "running")) or tostring(lr.status or "已创建"))

		ui.el("ln-result-kv", "ln-result", "div")
		ui.classes("ln-result-kv", "workstation-kv-list")
		local kvRows = {
			{ k = "任务 ID", v = tostring(lr.taskId) },
		}
		if lr.workflowRunId ~= nil then
			table.insert(kvRows, { k = "工作流 ID", v = tostring(lr.workflowRunId) })
		end
		if lr.threadId ~= nil then
			table.insert(kvRows, { k = "会话 ID", v = tostring(lr.threadId) })
		end
		for i, kv in ipairs(kvRows) do
			local rk = "ln-rkv-" .. tostring(i)
			ui.el(rk, "ln-result-kv", "div")
			ui.classes(rk, "workstation-kv-row")
			ui.el(rk .. "-k", rk, "span")
			ui.classes(rk .. "-k", "workstation-kv-k")
			ui.text(rk .. "-k", kv.k)
			ui.el(rk .. "-v", rk, "span")
			ui.classes(rk .. "-v", "workstation-kv-v workstation-mono")
			ui.text(rk .. "-v", kv.v)
		end

		ui.el("ln-result-btns", "ln-result", "div")
		ui.classes("ln-result-btns", "workstation-btn-row")
		ui.el("task-chat:" .. tostring(lr.taskId), "ln-result-btns", "button")
		ui.attr("task-chat:" .. tostring(lr.taskId), "type", "button")
		ui.classes("task-chat:" .. tostring(lr.taskId), "workstation-btn workstation-btn-primary")
		ui.text("task-chat:" .. tostring(lr.taskId), "打开会话")
		ui.bind("task-chat:" .. tostring(lr.taskId), "click")

		local dKey = "launch-detail:" .. tostring(lr.taskId)
		ui.el(dKey, "ln-result-btns", "button")
		ui.attr(dKey, "type", "button")
		ui.classes(dKey, "workstation-btn")
		ui.text(dKey, "查看详情")
		ui.bind(dKey, "click")
	end
end

return M
