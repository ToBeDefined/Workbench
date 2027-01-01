--!nonstrict
-- Backwards-compatible facade re-exporting encapsulated UI kit primitives,
-- domain formatting/status helpers, and the keyed tree reconciler.
-- Supports dual-mode loading: Tern bundle stem require(...) and standalone relative require(...).

local function requireOr(stemFn, relFn)
	local ok, mod = pcall(stemFn)
	if ok then
		return mod
	end
	return relFn()
end

local uiFormat = requireOr(function() return require("ui-format") end, function() return require("./ui/ui-format") end)
local uiPrimitives = requireOr(function() return require("ui-primitives") end, function() return require("./ui/ui-primitives") end)
local uiReconciler = requireOr(function() return require("ui-reconciler") end, function() return require("./ui/ui-reconciler") end)
local uiContract = requireOr(function() return require("ui-contract") end, function() return require("./ui/ui-contract") end)

local M = {
	format = uiFormat,
	primitives = uiPrimitives,
	reconciler = uiReconciler,
	contract = uiContract,
}

-- Domain formatting, status mappings, and model detection helpers
M.statusLabel = uiFormat.statusLabel
M.statusClass = uiFormat.statusClass
M.taskGroup = uiFormat.taskGroup
M.riskLabel = uiFormat.riskLabel
M.truncateBytes = uiFormat.truncateBytes
M.isBlockModel = uiFormat.isBlockModel
M.isStatusbarModel = uiFormat.isStatusbarModel
M.toneForStatus = uiFormat.toneForStatus
M.statusTextCn = uiFormat.statusTextCn

-- Reusable UI kit primitives
M.el = uiPrimitives.el
M.text = uiPrimitives.text
M.elText = uiPrimitives.elText
M.button = uiPrimitives.button
M.badge = uiPrimitives.badge
M.labeledField = uiPrimitives.labeledField
M.toggleButton = uiPrimitives.toggleButton
M.busyButton = uiPrimitives.busyButton
M.disclosureButton = uiPrimitives.disclosureButton
M.liveBanner = uiPrimitives.liveBanner
M.banner = uiPrimitives.banner
M.card = uiPrimitives.card
M.emptyState = uiPrimitives.emptyState
M.kvRow = uiPrimitives.kvRow

-- Keyed declarative reconciler & fake UI test recorder
M.createFakeUi = uiReconciler.createFakeUi
M.beginTree = uiReconciler.beginTree
M.applyTree = uiReconciler.applyTree

return M
