--!nonstrict
-- Attention Inbox: shows only items needing human judgment (gates, anti-cheat, pauses, stagnation, budget).

local M = {}

local KIND_LABEL = {
	gate = "门禁审批",
	anti_cheat = "防篡改拦截",
	infra_paused = "暂停待介入",
	budget = "预算耗尽",
	stagnation = "语义停滞",
	mr_ready = "可交付 MR",
}

local SEV_TONE = {
	critical = "bad",
	high = "warn",
	medium = "accent",
	low = "muted",
}

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local items = type(m.attentionItems) == "table" and m.attentionItems or {}

	ui.el("att-root", "", "section")
	ui.classes("att-root", "wb-view wb-attention")

	ui.el("att-head", "att-root", "div")
	ui.classes("att-head", "wb-page-head")
	ui.el("att-head-titles", "att-head", "div")
	ui.classes("att-head-titles", "wb-head-titles")
	ui.el("att-title", "att-head-titles", "h2")
	ui.classes("att-title", "wb-page-title")
	ui.text("att-title", "待你处理")
	ui.el("att-sub", "att-head-titles", "p")
	ui.classes("att-sub", "wb-page-sub")
	ui.text("att-sub", "只呈现需要你判断的事项：其余任务由 Super-agent 自主验收、分诊与自修复推进。")

	local isOffline = m.offline == true or m.bridgeConnected == false
	local errDetail = (type(m.lastError) == "string" and m.lastError ~= "") and ("（" .. m.lastError .. "）") or ""

	ui.el("att-right", "att-head", "div")
	ui.classes("att-right", "wb-btn-row")
	ui.el("att-count-badge", "att-right", "span")
	if isOffline and #items == 0 then
		ui.classes("att-count-badge", "wb-badge tone-warn")
		ui.text("att-count-badge", "离线")
	else
		ui.classes("att-count-badge", #items > 0 and "wb-badge tone-warn" or "wb-badge tone-ok")
		ui.text("att-count-badge", tostring(#items) .. " 项待办")
	end
	ui.el("wb-refresh", "att-right", "button")
	ui.attr("wb-refresh", "type", "button")
	ui.classes("wb-refresh", "wb-btn wb-btn-quiet")
	ui.text("wb-refresh", isOffline and "重连" or "刷新")
	ui.bind("wb-refresh", "click")

	if isOffline then
		ui.el("att-offline", "att-root", "p")
		ui.classes("att-offline", "wb-alert wb-alert-warn")
		ui.text("att-offline", "Core 当前未连接，以下可能是上一次同步的缓存结果。" .. errDetail)
	end

	if #items == 0 then
		ui.el("att-empty", "att-root", "div")
		ui.classes("att-empty", "wb-empty-box")
		ui.el("att-empty-title", "att-empty", "div")
		ui.classes("att-empty-title", "wb-empty-title")
		if isOffline then
			ui.text("att-empty-title", "Core 未连接，无法获取待办事项")
		else
			ui.text("att-empty-title", "一切顺利，当前没有需要你介入的事项")
		end
		ui.el("att-empty-desc", "att-empty", "p")
		ui.classes("att-empty-desc", "wb-empty-desc")
		if isOffline then
			ui.text("att-empty-desc", "当前与 wb-server 断开，可能存在未同步的待审批门禁或运行中任务。请确认 wb-server 已启动后重试。" .. errDetail)
			ui.el("att-empty-retry", "att-empty", "button")
			ui.attr("att-empty-retry", "type", "button")
			ui.classes("att-empty-retry", "wb-btn wb-btn-primary")
			ui.text("att-empty-retry", "重试连接")
			ui.bind("att-empty-retry", "click")
		else
			ui.text("att-empty-desc", "下达一个目标后，Super-agent 会自动完成分析与实现；只有遇到风险门禁或需要你决策的情况才会出现在这里。")
			ui.el("att-go-new", "att-empty", "button")
			ui.attr("att-go-new", "type", "button")
			ui.classes("att-go-new", "wb-btn wb-btn-primary")
			ui.text("att-go-new", "下达新任务")
			ui.bind("att-go-new", "click")
		end
		return
	end

	local shown = 0
	for i, item in ipairs(items) do
		if type(item) == "table" and shown < 60 then
			shown += 1
			local kind = tostring(item.kind or "gate")
			local sev = tostring(item.severity or "medium")
			local tone = SEV_TONE[sev] or "accent"
			local key = "att-card-" .. tostring(i)
			ui.el(key, "att-root", "section")
			ui.classes(key, "wb-gate-card " .. ((sev == "critical" or sev == "high") and "risk-high" or "risk-med"))

			ui.el(key .. "-head", key, "div")
			ui.classes(key .. "-head", "wb-gate-head")
			ui.el(key .. "-title", key .. "-head", "h3")
			ui.classes(key .. "-title", "wb-gate-q")
			ui.text(key .. "-title", tostring(item.title or "待处理事项"))

			ui.el(key .. "-badges", key .. "-head", "div")
			ui.classes(key .. "-badges", "wb-btn-row")
			ui.el(key .. "-k", key .. "-badges", "span")
			ui.classes(key .. "-k", "wb-badge tone-" .. tone)
			ui.text(key .. "-k", KIND_LABEL[kind] or kind)
			ui.el(key .. "-sev", key .. "-badges", "span")
			ui.classes(key .. "-sev", "wb-badge tone-muted")
			ui.text(key .. "-sev", string.upper(sev))

			local summary = tostring(item.summary or "")
			if summary ~= "" then
				ui.el(key .. "-sum", key, "p")
				ui.classes(key .. "-sum", "wb-gate-summary")
				ui.text(key .. "-sum", summary)
			end

			if type(item.actionDigest) == "string" and #item.actionDigest >= 8 then
				ui.el(key .. "-digest", key, "p")
				ui.classes(key .. "-digest", "wb-card-meta wb-mono")
				ui.text(key .. "-digest", "TOCTOU 动作指纹 actionDigest: " .. string.sub(item.actionDigest, 1, 18) .. "…（批准将严格绑定此快照）")
			end

			ui.el(key .. "-btns", key, "div")
			ui.classes(key .. "-btns", "wb-btn-row")

			local gateId = item.gateId ~= nil and tostring(item.gateId) or nil
			if kind == "gate" and gateId ~= nil then
				local ak = "gate:" .. gateId .. "-approve"
				ui.el(ak, key .. "-btns", "button")
				ui.attr(ak, "type", "button")
				ui.classes(ak, "wb-btn wb-btn-ok")
				ui.text(ak, "批准")
				ui.bind(ak, "click")

				local rk = "gate:" .. gateId .. "-reject"
				ui.el(rk, key .. "-btns", "button")
				ui.attr(rk, "type", "button")
				ui.classes(rk, "wb-btn wb-btn-danger-quiet")
				ui.text(rk, "拒绝")
				ui.bind(rk, "click")
			end

			local taskId = item.taskId ~= nil and tostring(item.taskId) or nil
			if taskId ~= nil and taskId ~= "" then
				local dk = "launch-detail:" .. taskId
				ui.el(dk, key .. "-btns", "button")
				ui.attr(dk, "type", "button")
				ui.classes(dk, "wb-btn")
				ui.text(dk, "详情")
				ui.bind(dk, "click")

				local splitK = "winact:open_split:" .. taskId .. ":right"
				ui.el(splitK, key .. "-btns", "button")
				ui.attr(splitK, "type", "button")
				ui.classes(splitK, "wb-btn wb-btn-quiet")
				ui.text(splitK, "分屏打开")
				ui.bind(splitK, "click")

				local warK = "winact:open_warroom:" .. taskId
				ui.el(warK, key .. "-btns", "button")
				ui.attr(warK, "type", "button")
				ui.classes(warK, "wb-btn wb-btn-quiet")
				ui.text(warK, "作战室")
				ui.bind(warK, "click")
			end
		end
	end
end

return M
