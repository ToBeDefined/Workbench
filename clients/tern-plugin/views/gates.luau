--!nonstrict
-- Gates tab: question, risk label, recommendation, note field, approve/reject buttons. Pure Luau.

local M = {}

local function fallbackRiskLabel(risk): string
	local r = tostring(risk or ""):upper()
	if r == "A0" or r == "A1" then
		return "Low risk"
	elseif r == "A2" then
		return "Medium risk"
	elseif r == "A3" then
		return "Elevated risk"
	elseif r == "A4" then
		return "High risk · human required"
	end
	return "Risk " .. r
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local gates = m.gates or {}

	ui.el("gt-root", "", "section")
	ui.classes("gt-root", "wb-view wb-view-gates")

	if m.offline == true or m.bridgeConnected == false then
		ui.el("gt-offline", "gt-root", "p")
		ui.classes("gt-offline", "wb-banner wb-offline")
		ui.text("gt-offline", "Offline: gate decisions will queue only after Core reconnects.")
	end

	ui.el("gt-title", "gt-root", "h2")
	ui.text("gt-title", "Approval gates (" .. tostring(#gates) .. ")")

	if #gates == 0 then
		ui.el("gt-empty", "gt-root", "p")
		ui.classes("gt-empty", "wb-muted wb-empty")
		ui.text("gt-empty", "No gates waiting for review.")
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

			local rowKey = "gate-row-" .. id
			ui.el(rowKey, "gt-root", "section")
			ui.classes(rowKey, pending and "wb-gate-row pending" or "wb-gate-row")
			ui.attr(rowKey, "data-gate-id", id)
			ui.attr(rowKey, "data-status", status)

			local qKey = "gate-q-" .. id
			ui.el(qKey, rowKey, "p")
			ui.classes(qKey, "wb-gate-question")
			ui.text(qKey, tostring(g.question or g.summary or g.title or "Approval required"))

			local riskValue = g.riskClass or g.risk or (g.payload and g.payload.riskClass) or "A1"
			local riskLabel = sh and sh.riskLabel and sh.riskLabel(riskValue) or fallbackRiskLabel(riskValue)
			ui.el("gate-risk-" .. id, rowKey, "span")
			ui.classes("gate-risk-" .. id, "wb-badge wb-gate-risk")
			ui.attr("gate-risk-" .. id, "data-risk", tostring(riskValue))
			ui.text("gate-risk-" .. id, tostring(riskLabel))

			local rec = g.recommendedOption or g.recommended or g.recommendedId
			if rec ~= nil and tostring(rec) ~= "" then
				ui.el("gate-rec-" .. id, rowKey, "span")
				ui.classes("gate-rec-" .. id, "wb-muted wb-gate-recommended")
				ui.text("gate-rec-" .. id, "Recommended option: " .. tostring(rec))
			end

			if pending then
				local choice = tostring(g.optimisticChoice or (type(m.pendingGateIds) == "table" and m.pendingGateIds[id]) or "")
				ui.el("gate-pending-" .. id, rowKey, "p")
				ui.classes("gate-pending-" .. id, "wb-muted wb-gate-pending")
				ui.text("gate-pending-" .. id, "Pending server confirmation (" .. choice .. ")")
			end

			local noteKey = "gate-note-" .. id
			ui.el(noteKey, rowKey, "input")
			ui.classes(noteKey, "wb-gate-note")
			ui.attr(noteKey, "type", "text")
			ui.attr(noteKey, "placeholder", "Optional note for this decision")
			ui.attr(noteKey, "aria-label", "Decision note for gate " .. id)
			local noteVal = type(m.gateNotes) == "table" and m.gateNotes[id] or nil
			ui.attr(noteKey, "value", noteVal ~= nil and tostring(noteVal) or "")
			ui.bind(noteKey, "input")

			if not resolved then
				local approveKey = "gate:" .. id .. "-approve"
				ui.el(approveKey, rowKey, "button")
				ui.classes(approveKey, "wb-btn wb-btn-approve")
				ui.attr(approveKey, "type", "button")
				ui.attr(approveKey, "aria-label", "Approve gate " .. id)
				ui.text(approveKey, "Approve")
				ui.bind(approveKey, "click")

				local rejectKey = "gate:" .. id .. "-reject"
				ui.el(rejectKey, rowKey, "button")
				ui.classes(rejectKey, "wb-btn wb-btn-reject")
				ui.attr(rejectKey, "type", "button")
				ui.attr(rejectKey, "aria-label", "Reject gate " .. id)
				ui.text(rejectKey, "Reject")
				ui.bind(rejectKey, "click")
			end
		end
	end
end

return M
