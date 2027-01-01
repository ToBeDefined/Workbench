--!nonstrict
-- Gates tab: risk-striped approval cards with summary, decision note and approve/reject actions.

local M = {}

local function fallbackRiskLabel(risk): string
	local r = tostring(risk or ""):upper()
	if r == "A0" or r == "A1" then
		return "低风险"
	elseif r == "A2" then
		return "中风险"
	elseif r == "A3" then
		return "较高风险"
	elseif r == "A4" then
		return "高风险"
	end
	return "风险 " .. r
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local gates = m.gates or {}

	ui.el("gt-root", "", "section")
	ui.classes("gt-root", "workstation-view workstation-gates")

	ui.el("gt-head", "gt-root", "div")
	ui.classes("gt-head", "workstation-page-head")
	ui.el("gt-head-titles", "gt-head", "div")
	ui.classes("gt-head-titles", "workstation-head-titles")
	ui.el("gt-page-title", "gt-head-titles", "h2")
	ui.classes("gt-page-title", "workstation-page-title")
	ui.text("gt-page-title", "审批中心")
	ui.el("gt-page-sub", "gt-head-titles", "p")
	ui.classes("gt-page-sub", "workstation-page-sub")
	ui.text("gt-page-sub", "以下操作被策略判定为需要人工裁决；你的决定会直接唤醒等待中的 agent。")

	ui.el("gt-title", "gt-head", "span")
	ui.classes("gt-title", "workstation-badge tone-warn")
	ui.text("gt-title", tostring(#gates) .. " 项")

	if m.offline == true or m.bridgeConnected == false then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "gt-offline", "gt-root", "Core 当前离线：恢复连接后再提交审批决定。", "status", "workstation-alert workstation-alert-warn")
		else
			ui.el("gt-offline", "gt-root", "p")
			ui.classes("gt-offline", "workstation-alert workstation-alert-warn")
			ui.attr("gt-offline", "role", "status")
			ui.attr("gt-offline", "aria-live", "polite")
			ui.text("gt-offline", "Core 当前离线：恢复连接后再提交审批决定。")
		end
	end

	if #gates == 0 then
		ui.el("gt-empty", "gt-root", "div")
		ui.classes("gt-empty", "workstation-empty-box")
		ui.el("gt-empty-title", "gt-empty", "div")
		ui.classes("gt-empty-title", "workstation-empty-title")
		ui.text("gt-empty-title", "没有等待你裁决的事项")
		ui.el("gt-empty-desc", "gt-empty", "p")
		ui.classes("gt-empty-desc", "workstation-empty-desc")
		ui.text("gt-empty-desc", "符合当前自治级别的操作已被自动放行；需要人工确认的权限或方案会出现在这里。")
		return
	end

	local shown = 0
	for i, g in gates do
		if type(g) == "table" and (g.id ~= nil or g.gateId ~= nil) and shown < 100 then
			shown += 1
			local id = tostring(g.id or g.gateId)
			local status = tostring(g.status or "open")
			local s = status:lower()
			local resolved = s == "resolved" or s == "approved" or s == "rejected" or s == "expired" or s == "cancelled" or g.resolution ~= nil
			local pending = g.pending == true or (type(m.pendingGateIds) == "table" and m.pendingGateIds[id] ~= nil)

			local riskValue = tostring(g.riskClass or g.risk or (g.payload and g.payload.riskClass) or "A1"):upper()
			local riskTone = "warn"
			local cardTone = "workstation-gate-card risk-med"
			if riskValue == "A3" or riskValue == "A4" or riskValue == "HIGH" then
				riskTone = "bad"
				cardTone = "workstation-gate-card risk-high"
			elseif riskValue == "A0" or riskValue == "A1" or riskValue == "LOW" then
				riskTone = "accent"
				cardTone = "workstation-gate-card risk-low"
			end
			if resolved then
				cardTone = "workstation-gate-card"
			end

			local rowKey = "gate-row-" .. id
			ui.el(rowKey, "gt-root", "section")
			ui.classes(rowKey, cardTone)
			ui.attr(rowKey, "data-gate-id", id)
			ui.attr(rowKey, "data-status", status)

			local headKey = rowKey .. "-head"
			ui.el(headKey, rowKey, "div")
			ui.classes(headKey, "workstation-gate-head")
			ui.el("gate-q-" .. id, headKey, "h3")
			ui.classes("gate-q-" .. id, "workstation-gate-q")
			ui.text("gate-q-" .. id, tostring(g.title or g.question or g.summary or "需要人工确认的操作"))

			ui.el("gate-risk-" .. id, headKey, "span")
			ui.classes("gate-risk-" .. id, "workstation-badge tone-" .. (resolved and "muted" or riskTone))
			ui.attr("gate-risk-" .. id, "data-risk", riskValue)
			local riskLabel = string.sub(riskValue, 1, 1) == "A" and fallbackRiskLabel(riskValue) or riskValue
			ui.text("gate-risk-" .. id, tostring(riskLabel))

			local summary = tostring(g.summary or "")
			if summary ~= "" and summary ~= tostring(g.title or "") then
				ui.el("gate-sum-" .. id, rowKey, "p")
				ui.classes("gate-sum-" .. id, "workstation-gate-summary")
				ui.text("gate-sum-" .. id, summary)
			end

			local rec = g.recommendedOption or g.recommended or g.recommendedId
			if rec ~= nil and tostring(rec) ~= "" then
				ui.el("gate-rec-" .. id, rowKey, "p")
				ui.classes("gate-rec-" .. id, "workstation-field-hint")
				ui.text("gate-rec-" .. id, "建议选项：" .. tostring(rec))
			end

			if pending then
				local choice = tostring(g.optimisticChoice or (type(m.pendingGateIds) == "table" and m.pendingGateIds[id]) or "")
				local pendingText = "已提交「" .. choice .. "」，等待 Core 确认…"
				if sh and sh.liveBanner then
					sh.liveBanner(ui, "gate-pending-" .. id, rowKey, pendingText, "status", "workstation-alert workstation-alert-info")
				else
					ui.el("gate-pending-" .. id, rowKey, "p")
					ui.classes("gate-pending-" .. id, "workstation-alert workstation-alert-info")
					ui.attr("gate-pending-" .. id, "role", "status")
					ui.attr("gate-pending-" .. id, "aria-live", "polite")
					ui.text("gate-pending-" .. id, pendingText)
				end
			end

			if not resolved then
				ui.el("gate-note-" .. id, rowKey, "input")
				ui.classes("gate-note-" .. id, "workstation-input")
				ui.attr("gate-note-" .. id, "type", "text")
				ui.attr("gate-note-" .. id, "placeholder", "备注（可选）：补充你的处理意见…")
				ui.attr("gate-note-" .. id, "aria-label", "审批备注 " .. id)
				local noteVal = type(m.gateNotes) == "table" and m.gateNotes[id] or nil
				ui.attr("gate-note-" .. id, "value", noteVal ~= nil and tostring(noteVal) or "")
				ui.bind("gate-note-" .. id, "input")

				local btnsKey = rowKey .. "-btns"
				ui.el(btnsKey, rowKey, "div")
				ui.classes(btnsKey, "workstation-btn-row")

				local approveKey = "gate:" .. id .. "-approve"
				ui.el(approveKey, btnsKey, "button")
				ui.classes(approveKey, "workstation-btn workstation-btn-ok")
				ui.attr(approveKey, "type", "button")
				ui.attr(approveKey, "aria-label", "批准 " .. id)
				ui.text(approveKey, "批准")
				ui.bind(approveKey, "click")

				local rejectKey = "gate:" .. id .. "-reject"
				ui.el(rejectKey, btnsKey, "button")
				ui.classes(rejectKey, "workstation-btn workstation-btn-danger-quiet")
				ui.attr(rejectKey, "type", "button")
				ui.attr(rejectKey, "aria-label", "拒绝 " .. id)
				ui.text(rejectKey, "拒绝")
				ui.bind(rejectKey, "click")
			else
				ui.el("gate-done-" .. id, rowKey, "span")
				ui.classes("gate-done-" .. id, "workstation-badge tone-muted")
				ui.text("gate-done-" .. id, "已处理")
			end
		end
	end
end

return M
