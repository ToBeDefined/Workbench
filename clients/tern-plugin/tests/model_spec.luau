--!nonstrict
-- Unit spec for view-model reducer and the four Mission Control Luau views.
-- Executed in host test VM via: node clients/tern-plugin/scripts/verify.mjs --unit tests/model_spec.luau

local vm = require("../src/view-model")
local shared = require("../views/shared")
local fakeUi = require("./helpers/fake-ui")
local overview = require("../views/overview")
local detail = require("../views/detail")
local gates = require("../views/gates")
local evidence = require("../views/evidence")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("ASSERT_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("ASSERT_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

local deps = { shared = shared }

-- 1. Out-of-order snapshot must not overwrite newer state, and pure reducer must not mutate input.
local s0 = vm.init({ activeTab = "overview" })
local s1 = vm.applySnapshot(s0, {
	version = 5,
	activeTab = "gates",
	tasks = { { id = "task-new", title = "Newer task", status = "running" } },
	gates = { { id = "g1", status = "open", question = "Allow deploy?" } },
	selectedTaskId = "task-new",
})
eq(s0.snapshotVersion, 0, "s0 input not mutated")
eq(s1.snapshotVersion, 5, "snapshot version applied")
local sStale = vm.applySnapshot(s1, {
	version = 4,
	tasks = { { id = "task-stale", title = "Stale task", status = "done" } },
})
eq(sStale, s1, "stale snapshot returns same state reference")
eq(sStale.tasks[1].id, "task-new", "stale snapshot did not overwrite tasks")

-- applySnapshot preserves active tab and selected row even if snapshot carries other activeTab.
local sPreserved = vm.applySnapshot(s1, { version = 6, activeTab = "detail", tasks = s1.tasks, gates = s1.gates })
eq(sPreserved.activeTab, "overview", "applySnapshot preserves activeTab from state")
eq(sPreserved.selectedTaskId, "task-new", "applySnapshot preserves selectedTaskId")

-- 2. Reducer actions: tab_changed, task_selected, gate_resolved_locally, bridge_disconnected.
local sTab = vm.applyEvent(sPreserved, { type = "tab_changed", tab = "gates" })
eq(sTab.activeTab, "gates", "tab_changed updates activeTab")
eq(sTab.selectedTab, "gates", "tab_changed syncs selectedTab")
eq(sTab.selectedTaskId, "task-new", "tab_changed keeps selectedTaskId")

local sSel = vm.applyEvent(sTab, { type = "task_selected", taskId = "task-2" })
eq(sSel.selectedTaskId, "task-2", "task_selected updates selectedTaskId")

local sOpt = vm.applyEvent(sSel, { type = "gate_resolved_locally", gateId = "g1", choice = "approve" })
eq(sOpt.pendingGateIds.g1, "approve", "optimistic pending choice recorded")
eq(sOpt.gates[1].pending, true, "optimistic gate row marked pending")
local sOptMerged = vm.applySnapshot(sOpt, {
	version = 7,
	gates = { { id = "g1", status = "open", question = "Allow deploy?" } },
})
eq(sOptMerged.gates[1].pending, true, "pending optimistic state preserved while server gate still open")
local sServerConfirmed = vm.applyEvent(sOptMerged, {
	type = "gate.upsert",
	gate = { id = "g1", status = "resolved", resolution = { choice = "approve" } },
})
eq(sServerConfirmed.pendingGateIds.g1, nil, "server authoritative resolution clears optimistic pending")
eq(sServerConfirmed.gates[1].pending, false, "resolved gate no longer pending")

local sOffline = vm.applyEvent(sServerConfirmed, { type = "bridge_disconnected" })
eq(sOffline.offline, true, "bridge_disconnected sets offline")
eq(sOffline.bridgeConnected, false, "bridge_disconnected sets bridgeConnected false")
local sSnapOffline = vm.applySnapshot(sOffline, { version = 8, bridgeConnected = false, tasks = s1.tasks })
eq(sSnapOffline.offline, true, "snapshot with bridgeConnected=false keeps offline")

-- 3. Card-specified click roundtrip: {key='gate:g1-approve', ev='click'} -> encodeUiEvent -> ui.send -> decodeIntent.
local evKey, evName, evVal = vm.encodeUiEvent({ key = "gate:g1-approve", ev = "click" })
eq(evKey, "gate:g1", "encodeUiEvent approve sends gate:<id> key")
eq(evName, "resolve", "encodeUiEvent approve sends resolve event name")
eq(evVal, "approve", "encodeUiEvent approve sends approve choice value")
local roundtrip = vm.decodeIntent(evKey, evName, evVal)
eq(roundtrip.kind, "resolve_gate", "decoded intent kind")
eq(roundtrip.gateId, "g1", "decoded intent gateId")
eq(roundtrip.choice, "approve", "decoded intent choice")
local keyCount = 0
for _ in roundtrip do
	keyCount += 1
end
eq(keyCount, 3, "resolve intent has only structured fields and no shell command string")

-- Also verify hyphenated gate ids roundtrip cleanly.
local hk, hn, hv = vm.encodeUiEvent({ key = "gate:gate-12-x-approve", ev = "click" })
local hIntent = vm.decodeIntent(hk, hn, hv)
eq(hIntent.gateId, "gate-12-x", "hyphenated gate id preserved")
eq(hIntent.choice, "approve", "hyphenated gate choice preserved")

-- 4. Rich render across all 4 views using fake ui recorder: unique keys, bound buttons, intent roundtrips.
local model = vm.applySnapshot(vm.init({ activeTab = "overview", selectedTaskId = "t1" }), {
	version = 10,
	tasks = {
		{ id = "t1", title = "Fix login ; rm -rf $()", status = "running", repo = "FutuClient1", plan = {} },
		{ id = "t2", title = 'Approve "release" path', status = "waiting_gate", repo = "FutuClient2" },
		{ id = "t3", title = "Completed task", status = "done", repo = "SingleRepo" },
	},
	gates = {
		{ id = "g1", taskId = "t2", status = "open", question = "Approve release push?", riskClass = "A3", recommendedOption = "approve" },
	},
	plan = {
		{ id = "p1", title = "Inspect", status = "done" },
		{ id = "p2", title = "Patch & test", status = "running" },
	},
	cost = { usd = 1.25, tokens = 42000 },
	treeHash = "abcdef0123456789",
	treeHashStatus = "matched",
	timeline = { { id = "e1", summary = "Plan created" }, { id = "e2", summary = "Build started" } },
	mobile = {
		ios = { status = "passed", checks = { build = "passed", launch = "passed" } },
		android = { status = "failed", checks = { { name = "install", status = "failed" } } },
	},
	failures = { "Android install failed: signature mismatch" },
	evidence = { { id = "art-1", kind = "screenshot", label = "Launch screenshot", status = "available", artifactId = "sha256:abc" } },
})

local recOv = fakeUi.createFakeUi()
overview.render(recOv.ui, model, deps)
recOv.ui.assertUniqueKeys()

local recDt = fakeUi.createFakeUi()
detail.render(recDt.ui, model, deps)
recDt.ui.assertUniqueKeys()
truthy(recDt.nodes["dt-treehash"] ~= nil, "detail renders treeHash row")
truthy(recDt.nodes["dt-plan-p1"] ~= nil, "detail renders plan step")

local recGt = fakeUi.createFakeUi()
gates.render(recGt.ui, model, deps)
recGt.ui.assertUniqueKeys()
truthy(recGt.nodes["gate-row-g1"] ~= nil, "gates renders gate row")
truthy(recGt.nodes["gate:g1-approve"].binds.click == true, "approve button bound to click")
truthy(recGt.nodes["gate:g1-reject"].binds.click == true, "reject button bound to click")

-- Simulate a real button click on the rendered view: ev -> encodeUiEvent -> ui.send -> decodeIntent.
recGt.ui.send(evKey, evName, evVal)
eq(#recGt.sent, 1, "ui.send recorded one message")
local sentMsg = recGt.sent[1]
local clickIntent = vm.decodeIntent(sentMsg.key, sentMsg.name, sentMsg.value)
eq(clickIntent.kind, "resolve_gate", "click through fake ui.send yields resolve_gate")
eq(clickIntent.gateId, "g1", "click intent gateId")
eq(clickIntent.choice, "approve", "click intent choice")

local recEv = fakeUi.createFakeUi()
evidence.render(recEv.ui, model, deps)
recEv.ui.assertUniqueKeys()
truthy(recEv.nodes["evidence-open-art-1"] ~= nil, "evidence renders open report button")
local ek, en, evv = vm.encodeUiEvent({ key = "evidence-open-art-1", ev = "click" })
local eIntent = vm.decodeIntent(ek, en, evv)
eq(eIntent.kind, "open_evidence_report", "evidence open intent kind")
eq(eIntent.evidenceId, "art-1", "evidence open intent id")

-- Filter and note input encoding.
local fk, fn, fv = vm.encodeUiEvent({ key = "overview-filter", ev = "input", value = "release" })
local fIntent = vm.decodeIntent(fk, fn, fv)
eq(fIntent.kind, "set_filter", "filter intent kind")
eq(fIntent.value, "release", "filter intent value")
local nk, nn, nv = vm.encodeUiEvent({ key = "gate-note-g1", ev = "input", value = "ship it" })
local nIntent = vm.decodeIntent(nk, nn, nv)
eq(nIntent.kind, "set_gate_note", "note intent kind")
eq(nIntent.note, "ship it", "note intent value")

-- Offline banner appears in overview when bridge disconnected.
local recOff = fakeUi.createFakeUi()
overview.render(recOff.ui, sOffline, deps)
truthy(recOff.nodes["ov-offline"] ~= nil, "overview renders offline banner when offline")

-- 5. Dynamic capability discovery: hasCapability, supportsMethod, resolveDrivers, findDriver, graceful fallback.
do
	local sCap0 = vm.init({ activeTab = "overview" })
	eq(sCap0.capabilitiesLoaded, false, "capabilitiesLoaded defaults to false")
	eq(vm.hasCapability(sCap0, "gitops"), true, "graceful fallback allows gitops before manifest loads")
	eq(vm.isTabEnabled(sCap0, "mr"), true, "mr tab enabled before manifest loads")
	local defaultDrivers = vm.resolveDrivers(sCap0)
	truthy(#defaultDrivers >= 2, "resolveDrivers falls back to DEFAULT_DRIVERS")
	eq(defaultDrivers[1].id, "omp-rpc", "first fallback driver is omp-rpc")

	local sLoaded = vm.applyEvent(sCap0, {
		type = "capabilities_loaded",
		manifest = {
			schemaVersion = 1,
			engine = "rust-workstation-server",
			capabilities = {
				{ id = "system", methods = { "system.health", "system.capabilities" } },
				{ id = "task", methods = { "task.list" } },
			},
			drivers = {
				{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming" }, supportsCustomCommand = true },
				{ id = "acp", label = "ACP Agent", aliases = { "acp-v1" }, available = false, capabilities = { "stdio" }, supportsCustomCommand = true },
			},
		},
	})
	eq(sLoaded.capabilitiesLoaded, true, "capabilities_loaded sets capabilitiesLoaded")
	eq(vm.hasCapability(sLoaded, "system"), true, "hasCapability true for present capability")
	eq(vm.hasCapability(sLoaded, "gitops"), false, "hasCapability false for absent capability when loaded")
	eq(vm.isTabEnabled(sLoaded, "mr"), false, "mr tab disabled when gitops absent from loaded manifest")
	eq(vm.supportsMethod(sLoaded, "system.capabilities"), true, "supportsMethod true for registered method")
	eq(vm.supportsMethod(sLoaded, "gitlab.listMrs"), false, "supportsMethod false for unregistered method")

	local foundAlias = vm.findDriver(sLoaded, "acp-v1")
	truthy(foundAlias ~= nil, "findDriver resolves driver alias")
	eq(foundAlias.id, "acp", "alias resolves to canonical driver id")
	local foundCustom = vm.findDriver(sLoaded, "acp:my-agent")
	truthy(foundCustom ~= nil, "findDriver resolves custom command prefix")
	eq(foundCustom.id, "acp", "custom command resolves to acp driver")

	-- Offline fallback re-enables capability checks gracefully.
	local sLoadedOffline = vm.applyEvent(sLoaded, { type = "bridge_disconnected" })
	eq(vm.hasCapability(sLoadedOffline, "gitops"), true, "offline preserves graceful capability fallback")
	eq(vm.isTabEnabled(sLoadedOffline, "mr"), true, "mr tab remains accessible offline")

	-- launch-driver-opt click decodes into launch_choice driverKind intent.
	local drvIntent = vm.decodeIntent("launch-driver-opt:acp", "click", "")
	truthy(drvIntent ~= nil, "launch-driver-opt click decoded")
	eq(drvIntent.kind, "launch_choice", "launch-driver-opt intent kind")
	eq(drvIntent.field, "driverKind", "launch-driver-opt intent field")
	eq(drvIntent.value, "acp", "launch-driver-opt intent value")
end

return { ok = true }
