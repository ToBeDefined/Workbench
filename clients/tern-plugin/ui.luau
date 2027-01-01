--!nonstrict
-- Workstation restricted UI bundle: unified native shell (topbar + left rail + content host).
-- Runs on the window replica via stencil-ui DOM/CSS; zero process/network APIs here.

local function requireOr(stemFn, relFn)
	local ok, mod = pcall(stemFn)
	if ok then
		return mod
	end
	return relFn()
end

local launch = requireOr(function() return require("launch") end, function() return require("./views/launch") end)
local attention = requireOr(function() return require("attention") end, function() return require("./views/attention") end)
local pool = requireOr(function() return require("pool") end, function() return require("./views/pool") end)
local viewModel = requireOr(function() return require("view-model") end, function() return require("./src/view-model") end)
local shared = requireOr(function() return require("shared") end, function() return require("./views/shared") end)
local overview = requireOr(function() return require("overview") end, function() return require("./views/overview") end)
local detail = requireOr(function() return require("detail") end, function() return require("./views/detail") end)
local gates = requireOr(function() return require("gates") end, function() return require("./views/gates") end)
local evidence = requireOr(function() return require("evidence") end, function() return require("./views/evidence") end)
local mrModel = requireOr(function() return require("model-mr") end, function() return require("./mr/model-mr") end)
local viewsMr = requireOr(function() return require("views-mr") end, function() return require("./mr/views-mr") end)

local TAB_VIEWS = {
	attention = attention,
	pool = pool,
	launch = launch,
	overview = overview,
	detail = detail,
	gates = gates,
	evidence = evidence,
	mr = viewsMr,
}

local NAV_ITEMS = {
	{ id = "attention", label = "待你处理", showAttention = true },
	{ id = "overview", label = "任务矩阵" },
	{ id = "launch", label = "新建任务", isCta = true },
	{ id = "detail", label = "单任务驾驶舱" },
	{ id = "pool", label = "工作区与池" },
	{ id = "gates", label = "门禁列表", showGates = true },
	{ id = "evidence", label = "验证证据" },
	{ id = "mr", label = "合并请求", capability = "gitops" },
}

local deps = { shared = shared, viewsMr = viewsMr, viewModel = viewModel, mrModel = mrModel }
local prevState = nil
local prevEmbedTokens = {}
local lastMrSelection = { mrIid = nil, path = nil }

local function currentTab(model)
	local tab = "overview"
	if type(model) == "table" then
		local raw = model.activeTab or model.selectedTab
		if type(raw) == "string" and TAB_VIEWS[raw] ~= nil and viewModel.isTabEnabled(model, raw) then
			tab = raw
		end
	end
	return tab
end

local function countOpenGates(gatesList)
	if type(gatesList) ~= "table" then
		return 0
	end
	local n = 0
	for _, g in gatesList do
		if type(g) == "table" then
			local s = tostring(g.status or "open"):lower()
			if s == "open" or s == "pending" or s == "waiting" then
				n += 1
			end
		end
	end
	return n
end

local function countRunningTasks(tasks)
	if type(tasks) ~= "table" then
		return 0
	end
	local n = 0
	for _, t in tasks do
		if type(t) == "table" and shared.taskGroup(t) == "running" then
			n += 1
		end
	end
	return n
end

local function makeViewUi(rec)
	local proxy = {}
	function proxy.el(key, parent, tag)
		local p = (parent == nil or parent == "") and "workstation-main" or parent
		rec.el(key, p, tag)
	end
	function proxy.text(key, text)
		rec.text(key, text)
	end
	function proxy.classes(key, cls)
		rec.classes(key, cls)
	end
	function proxy.attr(key, name, value)
		rec.attr(key, name, value)
	end
	function proxy.bind(key, ev)
		rec.bind(key, ev)
	end
	function proxy.embed(key, kind, token)
		rec.embed(key, kind, token)
	end
	function proxy.send(k, n, v)
		rec.send(k, n, v)
	end
	return proxy
end

local function drawTopbar(rec, m)
	local offline = m.offline == true or m.bridgeConnected == false
	rec.el("workstation-topbar", "workstation-root", "header")
	rec.classes("workstation-topbar", "workstation-topbar")

	rec.el("workstation-brand", "workstation-topbar", "div")
	rec.classes("workstation-brand", "workstation-brand")
	rec.el("workstation-brand-mark", "workstation-brand", "span")
	rec.classes("workstation-brand-mark", "workstation-brand-mark")
	rec.text("workstation-brand-mark", "W")
	rec.el("workstation-brand-title", "workstation-brand", "h1")
	rec.classes("workstation-brand-title", "workstation-brand-title")
	rec.text("workstation-brand-title", "Workstation")
	rec.el("workstation-brand-divider", "workstation-brand", "div")
	rec.classes("workstation-brand-divider", "workstation-brand-divider")
	rec.el("workstation-brand-sub", "workstation-brand", "span")
	rec.classes("workstation-brand-sub", "workstation-brand-sub")
	rec.text("workstation-brand-sub", "多仓智能开发工作台")

	rec.el("workstation-topbar-right", "workstation-topbar", "div")
	rec.classes("workstation-topbar-right", "workstation-topbar-right")

	rec.el("workstation-conn-pill", "workstation-topbar-right", "div")
	rec.classes("workstation-conn-pill", offline and "workstation-conn-pill is-offline" or "workstation-conn-pill")
	if offline and type(m.lastError) == "string" and m.lastError ~= "" then
		rec.attr("workstation-conn-pill", "title", m.lastError)
	end
	rec.el("workstation-conn-dot", "workstation-conn-pill", "span")
	rec.classes("workstation-conn-dot", "workstation-conn-dot")
	rec.el("workstation-conn-text", "workstation-conn-pill", "span")
	rec.classes("workstation-conn-text", "workstation-conn-text")
	rec.text("workstation-conn-text", offline and "Core 未连接" or "Core 已连接")

	rec.el("workstation-refresh", "workstation-topbar-right", "button")
	rec.attr("workstation-refresh", "type", "button")
	rec.classes("workstation-refresh", "workstation-btn workstation-btn-quiet")
	rec.text("workstation-refresh", offline and "重连" or "刷新")
	rec.bind("workstation-refresh", "click")
end

local function drawRail(rec, m, tab)
	local openGates = countOpenGates(m.gates)
	local attCount = type(m.attentionItems) == "table" and #m.attentionItems or openGates
	local runningCount = countRunningTasks(m.tasks)

	rec.el("workstation-rail", "workstation-body", "nav")
	rec.classes("workstation-rail", "workstation-rail")
	rec.attr("workstation-rail", "aria-label", "工作台导航")
	rec.el("workstation-rail-label", "workstation-rail", "div")
	rec.classes("workstation-rail-label", "workstation-rail-label")
	rec.text("workstation-rail-label", "工作台导航")

	for _, item in ipairs(NAV_ITEMS) do
		if item.capability == nil or viewModel.hasCapability(m, item.capability) then
			local key = "tab-" .. item.id
			local cls = "workstation-nav-item"
			local isActive = tab == item.id
			if isActive then
				cls = cls .. " is-active"
			end
			if item.isCta then
				cls = cls .. " workstation-nav-cta"
			end
			rec.el(key, "workstation-rail", "button")
			rec.attr(key, "type", "button")
			rec.classes(key, cls)
			rec.attr(key, "data-nav-tab", item.id)
			if isActive then
				rec.attr(key, "aria-current", "page")
			end
			rec.bind(key, "click")

			rec.el(key .. "-label", key, "span")
			rec.classes(key .. "-label", "workstation-nav-text")
			rec.text(key .. "-label", item.label)

			if item.showGates then
				local ck = key .. "-count"
				rec.el(ck, key, "span")
				rec.classes(ck, openGates > 0 and "workstation-nav-count" or "workstation-nav-count muted")
				rec.text(ck, tostring(openGates))
			end
			if item.showAttention and attCount > 0 then
				local ck = key .. "-att-count"
				rec.el(ck, key, "span")
				rec.classes(ck, "workstation-nav-count")
				rec.text(ck, tostring(attCount))
			end
		end
	end

	rec.el("workstation-rail-spacer", "workstation-rail", "div")
	rec.classes("workstation-rail-spacer", "workstation-rail-spacer")
	rec.el("workstation-rail-foot", "workstation-rail", "div")
	rec.classes("workstation-rail-foot", "workstation-rail-foot")

	rec.el("workstation-rail-stat-run", "workstation-rail-foot", "div")
	rec.classes("workstation-rail-stat-run", "workstation-rail-stat")
	rec.el("workstation-rail-stat-run-k", "workstation-rail-stat-run", "span")
	rec.text("workstation-rail-stat-run-k", "进行中")
	rec.el("workstation-rail-stat-run-v", "workstation-rail-stat-run", "span")
	rec.classes("workstation-rail-stat-run-v", "workstation-rail-stat-val")
	rec.text("workstation-rail-stat-run-v", tostring(runningCount))

	rec.el("workstation-rail-stat-gate", "workstation-rail-foot", "div")
	rec.classes("workstation-rail-stat-gate", "workstation-rail-stat")
	rec.el("workstation-rail-stat-gate-k", "workstation-rail-stat-gate", "span")
	rec.text("workstation-rail-stat-gate-k", "待审批")
	rec.el("workstation-rail-stat-gate-v", "workstation-rail-stat-gate", "span")
	rec.classes("workstation-rail-stat-gate-v", "workstation-rail-stat-val")
	rec.text("workstation-rail-stat-gate-v", tostring(attCount))
end

local function drawStatusbar(rec, m)
	rec.el("workstation-statusbar-widget", "", "span")
	rec.classes("workstation-statusbar-widget", "workstation-statusbar-widget")
	rec.text("workstation-statusbar-widget", tostring(m.text or "WS"))
end

local function drawSidebar(rec, m)
	rec.el("workstation-sidebar-root", "", "section")
	rec.classes("workstation-sidebar-root", "workstation-sidebar-root")

	rec.el("workstation-sb-head", "workstation-sidebar-root", "div")
	rec.classes("workstation-sb-head", "workstation-sb-head")
	rec.el("workstation-sb-title", "workstation-sb-head", "span")
	rec.classes("workstation-sb-title", "workstation-sb-title")
	rec.text("workstation-sb-title", "Workstation 任务")
	local activeTasks = type(m.tasks) == "table" and #m.tasks or 0
	rec.el("workstation-sb-badge", "workstation-sb-head", "span")
	rec.classes("workstation-sb-badge", "workstation-sb-badge")
	rec.text("workstation-sb-badge", tostring(activeTasks))

	rec.el("workstation-sb-list", "workstation-sidebar-root", "div")
	rec.classes("workstation-sb-list", "workstation-sb-list")
	local shown = 0
	for _, task in m.tasks or {} do
		if type(task) == "table" and task.id ~= nil and shown < 8 then
			shown += 1
			local id = tostring(task.id)
			local key = "sb-task-" .. id
			rec.el(key, "workstation-sb-list", "button")
			rec.attr(key, "type", "button")
			rec.classes(key, "workstation-sb-row")

			local tone = shared.toneForStatus(task.status)
			local dotCls = "workstation-sb-dot"
			if tone == "ok" then dotCls = dotCls .. " ok" elseif tone == "warn" then dotCls = dotCls .. " warn" end
			rec.el(key .. "-dot", key, "span")
			rec.classes(key .. "-dot", dotCls)

			rec.el(key .. "-text", key, "span")
			rec.classes(key .. "-text", "workstation-sb-title-text")
			rec.text(key .. "-text", tostring(task.title or id))
			rec.bind(key, "click")
		end
	end

	local offline = m.offline == true or m.bridgeConnected == false
	local gatesPending = tonumber(m.pendingGateCount) or 0
	rec.el("workstation-sb-foot", "workstation-sidebar-root", "p")
	rec.classes("workstation-sb-foot", "workstation-sb-foot")
	rec.text("workstation-sb-foot", offline and "Core 未连接 · 离线" or ("待审批 " .. tostring(gatesPending) .. " 项"))
end

local function renderInstance(ui, model)
	local m = type(model) == "table" and model or {}
	local rec, ctx = shared.beginTree()
	if m.mountKind == "statusbar" or shared.isStatusbarModel(m) then
		drawStatusbar(rec, m)
	elseif m.mountKind == "sidebar" then
		drawSidebar(rec, m)
	elseif m.mountKind == "block" or shared.isBlockModel(m) then
		local tab = currentTab(m)
		rec.el("workstation-root", "", "section")
		rec.classes("workstation-root", "workstation-mission-root workstation-shell")
		drawTopbar(rec, m)
		rec.el("workstation-body", "workstation-root", "div")
		rec.classes("workstation-body", "workstation-body")
		drawRail(rec, m, tab)
		rec.el("workstation-main", "workstation-body", "main")
		rec.classes("workstation-main", "workstation-main")
		TAB_VIEWS[tab].render(makeViewUi(rec), m, deps)
	else
		drawSidebar(rec, m)
	end

	local oldPrev = prevState
	prevState = shared.applyTree(ui, prevState, ctx)

	if type(ui.embed) == "function" then
		local nextEmbedTokens = {}
		local ctxNodes = (type(ctx) == "table" and type(ctx.nodes) == "table") and ctx.nodes or {}
		local ctxOrder = (type(ctx) == "table" and type(ctx.order) == "table") and ctx.order or {}
		for _, k in ipairs(ctxOrder) do
			local node = ctxNodes[k]
			if type(node) == "table" and type(node.attrs) == "table" and node.attrs["data-embed-kind"] ~= nil then
				local key = tostring(k)
				local token = tostring(node.attrs["data-embed-token"] or "")
				nextEmbedTokens[key] = token
				local oldToken = prevEmbedTokens[key]
				if oldToken ~= token or (type(oldPrev) == "table" and type(oldPrev.nodes) == "table" and oldPrev.nodes[key] == nil) then
					pcall(function()
						ui.embed(key, tostring(node.attrs["data-embed-kind"] or "native"), token)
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

	if key == "mr-refresh" and evName == "click" then
		ui.send("mr-panel", "refresh", "")
		return true
	end

	if key == "mr-open-browser" and evName == "click" then
		ui.send("mr-panel", "open_browser", tostring(ev.value or ""))
		return true
	end

	local projectId = string.match(key, "^mr%-project:(.+)$")
	if projectId and evName == "click" then
		ui.send("mr-panel", "select_project", projectId)
		return true
	end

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
		local rawKey = tostring(ev.key or "")
		local rawEv = tostring(ev.ev or "")
		-- Sidebar rows stay on the window mount's native key contract.
		if string.match(rawKey, "^sb%-task%-(.+)$") ~= nil and rawEv == "click" then
			local taskId = string.match(rawKey, "^sb%-task%-(.+)$")
			ui.send("task-row-" .. tostring(taskId), "click", ev.value ~= nil and tostring(ev.value) or "")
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
		if rawEv == "click" or rawEv == "input" or rawEv == "submit" then
			ui.send(rawKey, rawEv, ev.value ~= nil and tostring(ev.value) or "")
		end
	end,
}
