--!nonstrict
-- Workbench restricted UI bundle: unified native shell (topbar + left rail + content host).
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
	{ id = "mr", label = "合并请求" },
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
		local p = (parent == nil or parent == "") and "wb-main" or parent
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
	rec.el("wb-topbar", "wb-root", "header")
	rec.classes("wb-topbar", "wb-topbar")

	rec.el("wb-brand", "wb-topbar", "div")
	rec.classes("wb-brand", "wb-brand")
	rec.el("wb-brand-mark", "wb-brand", "span")
	rec.classes("wb-brand-mark", "wb-brand-mark")
	rec.text("wb-brand-mark", "W")
	rec.el("wb-brand-title", "wb-brand", "h1")
	rec.classes("wb-brand-title", "wb-brand-title")
	rec.text("wb-brand-title", "Workbench")
	rec.el("wb-brand-divider", "wb-brand", "div")
	rec.classes("wb-brand-divider", "wb-brand-divider")
	rec.el("wb-brand-sub", "wb-brand", "span")
	rec.classes("wb-brand-sub", "wb-brand-sub")
	rec.text("wb-brand-sub", "多仓智能开发工作台")

	rec.el("wb-topbar-right", "wb-topbar", "div")
	rec.classes("wb-topbar-right", "wb-topbar-right")

	rec.el("wb-conn-pill", "wb-topbar-right", "div")
	rec.classes("wb-conn-pill", offline and "wb-conn-pill is-offline" or "wb-conn-pill")
	rec.el("wb-conn-dot", "wb-conn-pill", "span")
	rec.classes("wb-conn-dot", "wb-conn-dot")
	rec.el("wb-conn-text", "wb-conn-pill", "span")
	rec.classes("wb-conn-text", "wb-conn-text")
	rec.text("wb-conn-text", offline and "Core 未连接" or "Core 已连接")

	rec.el("wb-refresh", "wb-topbar-right", "button")
	rec.attr("wb-refresh", "type", "button")
	rec.classes("wb-refresh", "wb-btn wb-btn-quiet")
	rec.text("wb-refresh", "刷新")
	rec.bind("wb-refresh", "click")
end

local function drawRail(rec, m, tab)
	local openGates = countOpenGates(m.gates)
	local attCount = type(m.attentionItems) == "table" and #m.attentionItems or openGates
	local runningCount = countRunningTasks(m.tasks)

	rec.el("wb-rail", "wb-body", "nav")
	rec.classes("wb-rail", "wb-rail")
	rec.attr("wb-rail", "aria-label", "工作台导航")
	rec.el("wb-rail-label", "wb-rail", "div")
	rec.classes("wb-rail-label", "wb-rail-label")
	rec.text("wb-rail-label", "工作台导航")

	for _, item in ipairs(NAV_ITEMS) do
		local key = "tab-" .. item.id
		local cls = "wb-nav-item"
		local isActive = tab == item.id
		if isActive then
			cls = cls .. " is-active"
		end
		if item.isCta then
			cls = cls .. " wb-nav-cta"
		end
		rec.el(key, "wb-rail", "button")
		rec.attr(key, "type", "button")
		rec.classes(key, cls)
		rec.attr(key, "data-nav-tab", item.id)
		if isActive then
			rec.attr(key, "aria-current", "page")
		end
		rec.bind(key, "click")

		rec.el(key .. "-label", key, "span")
		rec.classes(key .. "-label", "wb-nav-text")
		rec.text(key .. "-label", item.label)

		if item.showGates then
			local ck = key .. "-count"
			rec.el(ck, key, "span")
			rec.classes(ck, openGates > 0 and "wb-nav-count" or "wb-nav-count muted")
			rec.text(ck, tostring(openGates))
		end
		if item.showAttention and attCount > 0 then
			local ck = key .. "-att-count"
			rec.el(ck, key, "span")
			rec.classes(ck, "wb-nav-count")
			rec.text(ck, tostring(attCount))
		end
	end

	rec.el("wb-rail-spacer", "wb-rail", "div")
	rec.classes("wb-rail-spacer", "wb-rail-spacer")
	rec.el("wb-rail-foot", "wb-rail", "div")
	rec.classes("wb-rail-foot", "wb-rail-foot")

	rec.el("wb-rail-stat-run", "wb-rail-foot", "div")
	rec.classes("wb-rail-stat-run", "wb-rail-stat")
	rec.el("wb-rail-stat-run-k", "wb-rail-stat-run", "span")
	rec.text("wb-rail-stat-run-k", "进行中")
	rec.el("wb-rail-stat-run-v", "wb-rail-stat-run", "span")
	rec.classes("wb-rail-stat-run-v", "wb-rail-stat-val")
	rec.text("wb-rail-stat-run-v", tostring(runningCount))

	rec.el("wb-rail-stat-gate", "wb-rail-foot", "div")
	rec.classes("wb-rail-stat-gate", "wb-rail-stat")
	rec.el("wb-rail-stat-gate-k", "wb-rail-stat-gate", "span")
	rec.text("wb-rail-stat-gate-k", "待审批")
	rec.el("wb-rail-stat-gate-v", "wb-rail-stat-gate", "span")
	rec.classes("wb-rail-stat-gate-v", "wb-rail-stat-val")
	rec.text("wb-rail-stat-gate-v", tostring(attCount))
end

local function drawStatusbar(rec, m)
	rec.el("wb-statusbar-widget", "", "span")
	rec.classes("wb-statusbar-widget", "wb-statusbar-widget")
	rec.text("wb-statusbar-widget", tostring(m.text or "WB"))
end

local function drawSidebar(rec, m)
	rec.el("wb-sidebar-root", "", "section")
	rec.classes("wb-sidebar-root", "wb-sidebar-root")

	rec.el("wb-sb-head", "wb-sidebar-root", "div")
	rec.classes("wb-sb-head", "wb-sb-head")
	rec.el("wb-sb-title", "wb-sb-head", "span")
	rec.classes("wb-sb-title", "wb-sb-title")
	rec.text("wb-sb-title", "Workbench 任务")
	local activeTasks = type(m.tasks) == "table" and #m.tasks or 0
	rec.el("wb-sb-badge", "wb-sb-head", "span")
	rec.classes("wb-sb-badge", "wb-sb-badge")
	rec.text("wb-sb-badge", tostring(activeTasks))

	rec.el("wb-sb-list", "wb-sidebar-root", "div")
	rec.classes("wb-sb-list", "wb-sb-list")
	local shown = 0
	for _, task in m.tasks or {} do
		if type(task) == "table" and task.id ~= nil and shown < 8 then
			shown += 1
			local id = tostring(task.id)
			local key = "sb-task-" .. id
			rec.el(key, "wb-sb-list", "button")
			rec.attr(key, "type", "button")
			rec.classes(key, "wb-sb-row")

			local tone = shared.toneForStatus(task.status)
			local dotCls = "wb-sb-dot"
			if tone == "ok" then dotCls = dotCls .. " ok" elseif tone == "warn" then dotCls = dotCls .. " warn" end
			rec.el(key .. "-dot", key, "span")
			rec.classes(key .. "-dot", dotCls)

			rec.el(key .. "-text", key, "span")
			rec.classes(key .. "-text", "wb-sb-title-text")
			rec.text(key .. "-text", tostring(task.title or id))
			rec.bind(key, "click")
		end
	end

	local gatesPending = tonumber(m.pendingGateCount) or 0
	rec.el("wb-sb-foot", "wb-sidebar-root", "p")
	rec.classes("wb-sb-foot", "wb-sb-foot")
	rec.text("wb-sb-foot", "待审批 " .. tostring(gatesPending) .. " 项")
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
		rec.el("wb-root", "", "section")
		rec.classes("wb-root", "wb-mission-root wb-shell")
		drawTopbar(rec, m)
		rec.el("wb-body", "wb-root", "div")
		rec.classes("wb-body", "wb-body")
		drawRail(rec, m, tab)
		rec.el("wb-main", "wb-body", "main")
		rec.classes("wb-main", "wb-main")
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
