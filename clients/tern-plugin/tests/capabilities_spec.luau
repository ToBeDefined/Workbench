--!nonstrict
-- Comprehensive unit spec for Stage 1 (Phase 5a) Dynamic Capability Discovery:
-- 1. Capability manifest parsing & driver list normalization
-- 2. View-model capability helpers (hasCapability, supportsMethod, resolveDrivers, findDriver, isTabEnabled)
-- 3. Host-store connect, reconnect, manual refresh, and older-daemon graceful fallback
-- 4. Dynamic UI gating (ui.luau MR tab gating, views/launch.luau driver pills, views/overview.luau capability strip, mr/views-mr.luau & mr/controller-mr.luau)

local hostStore = require("../src/host-store")
local capabilitiesSlice = require("../src/store/capabilities-slice")
local vm = require("../src/view-model")
local shared = require("../views/shared")
local fakeUi = require("./helpers/fake-ui")
local shellUi = require("../ui")
local launchView = require("../views/launch")
local overviewView = require("../views/overview")
local viewsMr = require("../mr/views-mr")
local controllerMr = require("../mr/controller-mr")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("CAP_SPEC_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("CAP_SPEC_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

local function makeFakeTimers()
	local t = { now = 0, items = {} }
	function t.setTimer(ms, fn)
		local h = { at = t.now + ms, fn = fn, cancelled = false, done = false }
		table.insert(t.items, h)
		return h
	end
	function t.cancelTimer(h)
		if h then
			h.cancelled = true
		end
	end
	function t.advance(ms)
		local target = t.now + ms
		while true do
			local best = nil
			for _, item in t.items do
				if not item.cancelled and not item.done and item.at <= target then
					if best == nil or item.at < best.at then
						best = item
					end
				end
			end
			if best == nil then
				break
			end
			best.done = true
			t.now = math.max(t.now, best.at)
			best.fn()
		end
		t.now = target
	end
	return t
end

local function makeCx(pane)
	return {
		pane = pane,
		renderCalls = 0,
		render = function(self)
			self.renderCalls += 1
		end,
		toast = function() end,
	}
end

local SAMPLE_MANIFEST_WITH_GITOPS = {
	schemaVersion = 1,
	engine = "rust-workstation-server",
	serverVersion = "1.0.0",
	protocolVersion = 1,
	capabilities = {
		{ id = "system", name = "System", methods = { "system.health", "system.capabilities", "driver.list" } },
		{ id = "task", name = "Task", methods = { "task.list", "workstation.launch" } },
		{ id = "workflow", name = "Workflow", methods = { "workflow.applySpec" } },
		{ id = "mobile", name = "Mobile", methods = { "mobile.runs", "mobile.devices" } },
		{ id = "gitops", name = "GitOps", methods = { "gitlab.getConfig", "gitlab.listProjects", "gitlab.listMrs" } },
	},
	drivers = {
		{
			id = "omp-rpc",
			label = "omp RPC",
			aliases = {},
			available = true,
			binaryPath = "/usr/local/bin/omp",
			capabilities = { "streaming", "steer", "workflow" },
			supportsCustomCommand = true,
		},
		{
			id = "acp",
			label = "ACP Agent",
			aliases = { "acp-v1" },
			available = false,
			capabilities = { "stdio" },
			supportsCustomCommand = true,
		},
	},
}

local SAMPLE_MANIFEST_NO_GITOPS = {
	schemaVersion = 1,
	engine = "rust-workstation-server",
	serverVersion = "1.0.0",
	protocolVersion = 1,
	capabilities = {
		{ id = "system", name = "System", methods = { "system.health", "system.capabilities" } },
		{ id = "task", name = "Task", methods = { "task.list" } },
	},
	drivers = {
		{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming" }, supportsCustomCommand = true },
	},
}

-- 1. Manifest parsing & normalization edge cases.
do
	local parsed = capabilitiesSlice.parseCapabilityManifest(SAMPLE_MANIFEST_WITH_GITOPS)
	truthy(parsed ~= nil, "valid manifest parsed")
	eq(parsed.schemaVersion, 1, "schemaVersion preserved")
	eq(parsed.engine, "rust-workstation-server", "engine preserved")
	eq(#parsed.capabilities, 5, "all 5 capabilities parsed")
	eq(#parsed.drivers, 2, "both drivers parsed")
	eq(parsed.drivers[1].available, true, "omp-rpc available true")
	eq(parsed.drivers[2].available, false, "acp available false")
	eq(parsed.drivers[2].aliases[1], "acp-v1", "acp alias preserved")

	eq(capabilitiesSlice.parseCapabilityManifest(nil), nil, "nil manifest returns nil")
	eq(capabilitiesSlice.parseCapabilityManifest({ ok = true }), nil, "non-manifest table returns nil")

	local parsedDrivers = capabilitiesSlice.parseDriverList({
		drivers = {
			{ kind = "omp-rpc", label = "omp RPC", available = true },
			{ id = "omp-rpc", label = "Duplicate", available = false },
			{ id = "acp", kind = "acp-v1", available = false },
		},
	})
	eq(#parsedDrivers, 2, "duplicate driver IDs deduplicated")
	eq(parsedDrivers[1].id, "omp-rpc", "kind-only driver normalized to id")
	eq(parsedDrivers[2].aliases[1], "acp-v1", "distinct kind preserved as alias")
end

-- 2. Host store queries system.capabilities on init, reconnect, and manual refresh.
do
	local timers = makeFakeTimers()
	local manifestMode = "with_gitops"
	local capCalls = 0
	local driverListCalls = 0
	local bridge = {
		request = function(_self, method, _params, cb)
			if method == "system.capabilities" then
				capCalls += 1
				if manifestMode == "with_gitops" then
					cb(SAMPLE_MANIFEST_WITH_GITOPS, nil)
				elseif manifestMode == "no_gitops" then
					cb(SAMPLE_MANIFEST_NO_GITOPS, nil)
				elseif manifestMode == "older_daemon" then
					cb(nil, { code = "METHOD_NOT_FOUND", message = "unknown method 'system.capabilities'" })
				end
			elseif method == "driver.list" then
				driverListCalls += 1
				cb({
					drivers = {
						{ id = "omp-rpc", label = "omp RPC", available = true, capabilities = { "streaming" } },
					},
				}, nil)
			elseif method == "task.list" then
				cb({ tasks = {} }, nil)
			else
				cb({ ok = true }, nil)
			end
		end,
	}

	local store = hostStore.create({
		bridge = bridge,
		setTimer = timers.setTimer,
		cancelTimer = timers.cancelTimer,
		now = function() return timers.now end,
		decodeIntent = vm.decodeIntent,
		applyEvent = vm.applyEvent,
		throttleMs = 50,
	})

	local cx = makeCx(701)
	local state = {
		activeTab = "overview",
		selectedTab = "overview",
		launchForm = { goal = "", cwd = "", mode = "autonomy", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" },
		tasks = {},
		gates = {},
		offline = false,
		bridgeConnected = true,
	}
	store:initBlock(state, cx, {}, nil)
	eq(capCalls, 1, "initBlock queries system.capabilities")
	eq(state.capabilitiesLoaded, true, "capabilitiesLoaded true after init")
	eq(vm.hasCapability(state, "gitops"), true, "gitops present initially")
	eq(#state.availableDrivers, 2, "2 drivers discovered on init")

	-- Switch to manifest without gitops and trigger manual refresh.
	manifestMode = "no_gitops"
	timers.advance(2000)
	store:event(state, { key = "workstation-refresh", ev = "click", value = "" }, cx)
	eq(capCalls, 2, "manual refresh re-queries system.capabilities")
	eq(vm.hasCapability(state, "gitops"), false, "gitops absent after refresh")
	eq(#state.availableDrivers, 1, "driver list updated after refresh")

	-- Reconnect re-queries system.capabilities.
	manifestMode = "with_gitops"
	store:setBridgeConnected(false)
	eq(state.offline, true, "disconnected marks state offline")
	eq(vm.hasCapability(state, "gitops"), true, "offline falls back gracefully to allow capabilities")
	timers.advance(2000)
	store:setBridgeConnected(true)
	eq(capCalls, 3, "reconnect re-queries system.capabilities")
	eq(vm.hasCapability(state, "gitops"), true, "gitops restored after reconnect")

	-- Older daemon without system.capabilities falls back gracefully to driver.list without breaking state.
	manifestMode = "older_daemon"
	timers.advance(2000)
	store:refreshCapabilities(state, true)
	eq(capCalls, 4, "refreshCapabilities invoked system.capabilities")
	eq(driverListCalls, 1, "older daemon triggered driver.list fallback")
	eq(state.capabilitiesLoaded, false, "older daemon sets capabilitiesLoaded false")
	eq(vm.hasCapability(state, "gitops"), true, "older daemon keeps gitops enabled via fallback")
	eq(#state.availableDrivers, 1, "driver.list populated availableDrivers")

	-- Selecting a driver pill via event updates launchForm.driverKind.
	store:event(state, { key = "launch-driver-opt:acp", ev = "click", value = "" }, cx)
	eq(state.launchForm.driverKind, "acp", "clicking driver pill updates launchForm.driverKind")
	store:event(state, { key = "launch-clear", ev = "click", value = "" }, cx)
	eq(state.launchForm.driverKind, "omp-rpc", "launch_reset selects first available driver")

	store:closeAll()
end

-- 3. UI gating in shell (ui.luau): MR tab hidden when gitops absent, shown when present or offline/unloaded.
do
	local fakeNoGitops = fakeUi.createFakeUi()
	shellUi.mount(fakeNoGitops.ui, {
		mountKind = "block",
		activeTab = "mr",
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = true,
		capabilities = SAMPLE_MANIFEST_NO_GITOPS.capabilities,
		availableDrivers = SAMPLE_MANIFEST_NO_GITOPS.drivers,
		tasks = {},
		gates = {},
	})
	eq(fakeNoGitops.nodes["tab-mr"], nil, "tab-mr hidden when gitops missing from loaded manifest")
	truthy(fakeNoGitops.nodes["ov-root"] ~= nil, "activeTab='mr' falls back to overview when gitops missing")
	truthy(fakeNoGitops.nodes["ov-cap-strip"] ~= nil, "overview renders capability strip when loaded")
	truthy(fakeNoGitops.nodes["ov-cap-badge-system"] ~= nil, "overview renders system capability badge")

	local fakeWithGitops = fakeUi.createFakeUi()
	shellUi.mount(fakeWithGitops.ui, {
		mountKind = "block",
		activeTab = "mr",
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = true,
		capabilities = SAMPLE_MANIFEST_WITH_GITOPS.capabilities,
		availableDrivers = SAMPLE_MANIFEST_WITH_GITOPS.drivers,
		tasks = {},
		gates = {},
	})
	truthy(fakeWithGitops.nodes["tab-mr"] ~= nil, "tab-mr visible when gitops present")
	truthy(fakeWithGitops.nodes["mr-root"] ~= nil, "mr view renders when gitops present")

	local fakeUnloaded = fakeUi.createFakeUi()
	shellUi.mount(fakeUnloaded.ui, {
		mountKind = "block",
		activeTab = "overview",
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = false,
		capabilities = {},
		tasks = {},
		gates = {},
	})
	truthy(fakeUnloaded.nodes["tab-mr"] ~= nil, "tab-mr visible before manifest loads (graceful fallback)")
	eq(fakeUnloaded.nodes["ov-cap-strip"], nil, "overview omits capability strip before manifest loads")
end

-- 4. Launch view dynamic driver pills and fallback drivers.
do
	local deps = { shared = shared, viewModel = vm }

	local fakeLive = fakeUi.createFakeUi()
	launchView.render(fakeLive.ui, {
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = true,
		availableDrivers = SAMPLE_MANIFEST_WITH_GITOPS.drivers,
		launchForm = { goal = "", cwd = "", mode = "autonomy", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" },
	}, deps)
	fakeLive.ui.assertUniqueKeys()
	truthy(fakeLive.nodes["launch-driver-opt:omp-rpc"] ~= nil, "omp-rpc driver pill rendered")
	truthy(fakeLive.nodes["launch-driver-opt:acp"] ~= nil, "acp driver pill rendered")
	eq(fakeLive.nodes["launch-driver-opt:omp-rpc"].attrs["aria-pressed"], "true", "omp-rpc pill active")
	eq(fakeLive.nodes["launch-driver-opt:omp-rpc"].attrs["data-driver-available"], "true", "omp-rpc marked available")
	eq(fakeLive.nodes["launch-driver-opt:acp"].attrs["data-driver-available"], "false", "acp marked unavailable")
	truthy(string.find(fakeLive.nodes["launch-driver-opt:acp"].text or "", "未就绪", 1, true) ~= nil, "unavailable driver shows status hint")

	local fakeFallback = fakeUi.createFakeUi()
	launchView.render(fakeFallback.ui, {
		offline = true,
		bridgeConnected = false,
		capabilitiesLoaded = false,
		availableDrivers = {},
		launchForm = { goal = "", cwd = "", mode = "autonomy", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" },
	}, deps)
	fakeFallback.ui.assertUniqueKeys()
	truthy(fakeFallback.nodes["launch-driver-opt:omp-rpc"] ~= nil, "fallback renders omp-rpc driver pill")
	truthy(fakeFallback.nodes["launch-driver-opt:acp"] ~= nil, "fallback renders acp driver pill")
end

-- 5. MR view & controller gracefully gate when gitops is unavailable.
do
	local fakeMr = fakeUi.createFakeUi()
	viewsMr.render(fakeMr.ui, {
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = true,
		capabilities = SAMPLE_MANIFEST_NO_GITOPS.capabilities,
	}, { shared = shared, viewModel = vm })
	truthy(fakeMr.nodes["mr-cap-unavailable"] ~= nil, "views-mr renders unavailable banner without gitops")
	eq(fakeMr.nodes["mr-refresh"], nil, "views-mr omits refresh button without gitops")

	local rpcCalled = false
	local st = {
		offline = false,
		bridgeConnected = true,
		capabilitiesLoaded = true,
		capabilities = SAMPLE_MANIFEST_NO_GITOPS.capabilities,
	}
	controllerMr.refreshMrFromCore(st, nil, {
		bridge = {
			request = function()
				rpcCalled = true
			end,
		},
		scheduleRender = function() end,
	})
	eq(rpcCalled, false, "controller-mr skips gitlab RPCs when gitops capability is absent")
	truthy(type(st.mrNotice) == "string" and st.mrNotice ~= "", "controller-mr sets explanatory notice")
end

return { ok = true }
