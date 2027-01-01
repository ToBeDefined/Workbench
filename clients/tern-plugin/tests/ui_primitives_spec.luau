--!nonstrict
-- Unit spec for encapsulated UI kit modules (views/ui/ui-{format,primitives,reconciler}.luau)
-- and backwards-compatible re-exports on views/shared.luau.

local uiFormat = require("../views/ui/ui-format")
local uiPrimitives = require("../views/ui/ui-primitives")
local uiReconciler = require("../views/ui/ui-reconciler")
local uiContract = require("../views/ui/ui-contract")
local shared = require("../views/shared")
local fakeUi = require("./helpers/fake-ui")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("UI_PRIM_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("UI_PRIM_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

-- 1. Verify views/shared.luau backwards-compatible re-exports match encapsulated modules.
do
	local expectedFormatFns = {
		"statusLabel", "statusClass", "taskGroup", "riskLabel",
		"truncateBytes", "isBlockModel", "isStatusbarModel", "toneForStatus", "statusTextCn", "mrStatusTextCn",
	}
	for _, fn in ipairs(expectedFormatFns) do
		eq(shared[fn], uiFormat[fn], "shared." .. fn .. " re-exports uiFormat." .. fn)
	end

	local expectedPrimFns = {
		"el", "text", "elText", "button", "badge", "labeledField",
		"toggleButton", "busyButton", "disclosureButton", "liveBanner",
		"banner", "card", "emptyState", "kvRow",
	}
	for _, fn in ipairs(expectedPrimFns) do
		eq(shared[fn], uiPrimitives[fn], "shared." .. fn .. " re-exports uiPrimitives." .. fn)
	end

	local expectedRecFns = { "beginTree", "applyTree" }
	for _, fn in ipairs(expectedRecFns) do
		eq(shared[fn], uiReconciler[fn], "shared." .. fn .. " re-exports uiReconciler." .. fn)
	end
	eq(uiReconciler.createFakeUi, nil, "ui-reconciler does not export test-only createFakeUi")
	eq(shared.createFakeUi, nil, "views/shared does not export test-only createFakeUi")

	eq(shared.contract, uiContract, "shared.contract re-exports ui-contract")
	truthy(string.find(uiContract.CWD_PLACEHOLDER, "/path/to/repo", 1, true) ~= nil, "uiContract.CWD_PLACEHOLDER uses generic path")
	eq(string.find(uiContract.isoDesc("pool"), "FutuClient", 1, true), nil, "uiContract pool description omits private repo")
	eq(string.find(uiContract.modeDesc("autonomy"), "Super-agent", 1, true), nil, "uiContract autonomy description omits Super-agent jargon")
end

-- 2. Test ui-format helpers directly.
do
	eq(uiFormat.statusLabel("waiting_gate"), "Awaiting approval", "statusLabel waiting_gate")
	eq(uiFormat.statusClass("passed"), "ok", "statusClass passed")
	eq(uiFormat.toneForStatus("failed"), "bad", "toneForStatus failed")
	eq(uiFormat.toneForStatus("waiting_human"), "warn", "toneForStatus waiting_human")
	eq(uiFormat.statusTextCn("verifying"), "验证中", "statusTextCn verifying")
	eq(uiFormat.taskGroup({ status = "running", hasOpenGate = true }), "attention", "taskGroup with open gate -> attention")
	eq(uiFormat.riskLabel("A4"), "High risk · human required", "riskLabel A4")
	eq(uiFormat.truncateBytes("hello 世界", 8), "hello ", "truncateBytes preserves UTF-8 codepoint boundary")
end

-- 3. Test encapsulated UI primitives (card, emptyState, banner, badge, button, kvRow, toggleButton, busyButton).
do
	local fake = fakeUi.createFakeUi()
	local rec, ctx = uiReconciler.beginTree()

	uiPrimitives.card(rec, "demo-card", "", {
		title = "Mission Overview",
		meta = "3 tasks",
		classes = "extra-card",
	})
	uiPrimitives.badge(rec, "demo-badge", "demo-card-head", "Running", "tone-ok")
	uiPrimitives.banner(rec, "demo-banner-bad", "demo-card", "Connection lost", "bad")
	uiPrimitives.banner(rec, "demo-banner-ok", "demo-card", "Synced", "ok")
	uiPrimitives.kvRow(rec, "demo-kv", "demo-card", "Branch", "main", true)
	uiPrimitives.emptyState(rec, "demo-empty", "demo-card", {
		title = "No open gates",
		description = "All approvals are resolved.",
		action = { key = "demo-empty-cta", label = "Refresh" },
	})

	uiReconciler.applyTree(fake.ui, nil, ctx)
	fake.ui.assertUniqueKeys()

	eq(fake.nodes["demo-card"].tag, "section", "card default tag is section")
	eq(fake.nodes["demo-card"].classes, "workstation-card extra-card", "card combines base and extra classes")
	eq(fake.nodes["demo-card-title"].tag, "h2", "card title defaults to h2")
	eq(fake.nodes["demo-card-title"].text, "Mission Overview", "card title text")
	eq(fake.nodes["demo-card-meta"].text, "3 tasks", "card meta text")

	eq(fake.nodes["demo-badge"].attrs["data-tone"], "tone-ok", "badge sets data-tone")
	truthy(string.find(fake.nodes["demo-badge"].classes, "badge", 1, true) ~= nil, "applyTree appends badge class")

	eq(fake.nodes["demo-banner-bad"].attrs["role"], "alert", "bad banner uses role=alert")
	eq(fake.nodes["demo-banner-bad"].attrs["aria-live"], nil, "alert banner omits redundant aria-live=polite")
	eq(fake.nodes["demo-banner-bad"].attrs["data-tone"], "bad", "bad banner sets data-tone=bad")
	eq(fake.nodes["demo-banner-bad"].classes, "workstation-alert workstation-alert-bad", "bad banner classes")

	eq(fake.nodes["demo-banner-ok"].attrs["role"], "status", "ok banner uses role=status")
	eq(fake.nodes["demo-banner-ok"].attrs["aria-live"], "polite", "status banner sets aria-live=polite")
	eq(fake.nodes["demo-banner-ok"].classes, "workstation-alert workstation-alert-ok", "ok banner classes")

	eq(fake.nodes["demo-kv-k"].text, "Branch", "kvRow label")
	eq(fake.nodes["demo-kv-v"].classes, "workstation-kv-v workstation-mono", "kvRow mono class")

	eq(fake.nodes["demo-empty"].classes, "workstation-empty-box", "emptyState container class")
	eq(fake.nodes["demo-empty-title"].text, "No open gates", "emptyState title")
	eq(fake.nodes["demo-empty-desc"].text, "All approvals are resolved.", "emptyState description")
	eq(fake.nodes["demo-empty-cta"].tag, "button", "emptyState action renders button")
	eq(fake.nodes["demo-empty-cta"].binds.click, true, "emptyState action binds click")
end

return { ok = true }
