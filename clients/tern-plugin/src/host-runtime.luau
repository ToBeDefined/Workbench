--!nonstrict
-- Pure testable wiring factory for the Workstation Mission Control block host service.
-- host.luau stays a thin entrypoint wrapper around this module.

local defaultHostStore = require("./host-store")
local defaultBridgeClient = require("./bridge-client")
local defaultViewModel = require("./view-model")
local defaultMrModel = require("../mr/model-mr")
local defaultMrController = require("../mr/controller-mr")

export type MissionState = { [string]: any }

local M = {}

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

function M.create(deps: { [string]: any }?): { [string]: any }
	local d = type(deps) == "table" and deps or {}
	local ternApi = d.tern or tern
	local hostStore = d.hostStore or defaultHostStore
	local bridgeClient = d.bridgeClient or defaultBridgeClient
	local viewModel = d.viewModel or defaultViewModel
	local mrModel = d.mrModel or defaultMrModel
	local mrController = d.mrController or defaultMrController

	local getenvFn = d.getenv or function(name: string): string?
		if ternApi ~= nil and type(ternApi.getenv) == "function" then
			return ternApi.getenv(name)
		end
		return nil
	end

	local kvApi = d.kv or (ternApi ~= nil and ternApi.kv or nil)
	local processApi = d.process or (ternApi ~= nil and ternApi.process or nil)
	local processRunFn = d.processRun
		or (isObj(processApi) and type(processApi.run) == "function" and processApi.run)
		or function(_argv, _opts, _cb) end

	local store: any = nil
	local sharedBridge: any = nil
	local SUMMARY_CACHE_TTL_MS = 5000
	local summaryCache: { payload: { [string]: any }, fetchedAt: number }? = nil
	local summaryInFlight = false
	local summaryWaiters: { { ev: any, replyState: { done: boolean } } } = {}

	local nowFn = d.now or function(): number
		if ternApi ~= nil and type(ternApi.now) == "function" then
			return ternApi.now()
		end
		return os.clock() * 1000
	end

	local function readLocalBridgeConfig(): { [string]: any }?
		if not isObj(kvApi) or type(kvApi.get) ~= "function" then
			return nil
		end
		local ok, cfg = pcall(function()
			return kvApi.get("localBridge")
		end)
		if ok and type(cfg) == "table" then
			return cfg
		end
		return nil
	end

	local function resolveSocketPath(): string?
		local coreSocket = getenvFn("WORKSTATION_CORE_SOCKET")
		if type(coreSocket) == "string" and coreSocket ~= "" then
			return coreSocket
		end
		local legacySocket = getenvFn("WORKSTATION_SOCKET")
		if type(legacySocket) == "string" and legacySocket ~= "" then
			return legacySocket
		end
		local kvCfg = readLocalBridgeConfig()
		if kvCfg ~= nil and type(kvCfg.socketPath) == "string" and kvCfg.socketPath ~= "" then
			return kvCfg.socketPath
		end
		local home = getenvFn("HOME")
		if type(home) == "string" and home ~= "" then
			return home .. "/.workstation/workstation.sock"
		end
		return nil
	end

	local function resolveBuildRouteUrl(): any
		if type(d.buildRouteUrl) == "function" then
			return d.buildRouteUrl
		end
		local okRoute, urlRoute = pcall(require, "./url-route")
		return (okRoute and type(urlRoute) == "table" and urlRoute.buildRouteUrl) or nil
	end

	local function ensureRuntime()
		if store ~= nil then
			return
		end
		store = hostStore.create({
			decodeIntent = viewModel.decodeIntent,
			applyEvent = viewModel.applyEvent,
			throttleMs = d.throttleMs or 50,
			buildRouteUrl = resolveBuildRouteUrl(),
			setTimer = d.setTimer,
			cancelTimer = d.cancelTimer,
			now = d.now,
			getenv = getenvFn,
			processRun = processRunFn,
		})

		local socketPath = resolveSocketPath()
		local autostart = getenvFn("WORKSTATION_BRIDGE_AUTOSTART") == "1"
		if socketPath ~= nil or autostart then
			local bOpts: { [string]: any } = {
				getenv = getenvFn,
				timer = d.timer,
				now = d.now,
				json = d.json,
				log = d.log,
				process = processApi,
				processSpawn = d.processSpawn,
				onPush = function(channel: string, data: any)
					if store ~= nil then
						store:handlePush(channel, data)
					end
				end,
				onStatus = function(connected: boolean, info: any)
					if store ~= nil then
						store:setBridgeConnected(connected, info)
					end
				end,
			}
			if socketPath ~= nil then
				bOpts.socketPath = socketPath
			end
			local kvCfg = readLocalBridgeConfig()
			local bridgeBin = getenvFn("WORKSTATION_STDIO_BRIDGE_BIN")
			if (type(bridgeBin) ~= "string" or bridgeBin == "") and kvCfg ~= nil then
				bridgeBin = kvCfg.bridgeBinary
			end
			if type(bridgeBin) == "string" and bridgeBin ~= "" then
				bOpts.bridgeBinary = bridgeBin
			else
				local explicitBridgePath = getenvFn("WORKSTATION_STDIO_BRIDGE_PATH")
				if type(explicitBridgePath) == "string" and explicitBridgePath ~= "" then
					bOpts.bridgePath = explicitBridgePath
				else
					bOpts.bridgeBinary = "workstation-stdio-bridge"
				end
			end
			local nodePath = getenvFn("WORKSTATION_BRIDGE_NODE")
			if (type(nodePath) ~= "string" or nodePath == "") and kvCfg ~= nil then
				nodePath = kvCfg.nodePath
			end
			if type(nodePath) == "string" and nodePath ~= "" then
				bOpts.nodePath = nodePath
			end
			sharedBridge = bridgeClient.create(bOpts)
			store.bridge = sharedBridge
			sharedBridge:connect()
		else
			store:setBridgeConnected(false)
		end
	end

	local function freshState(): MissionState
		return {
			launchForm = { goal = "", cwd = "", mode = "autonomy", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2", verifyText = "" },
			launchResult = nil,
			launchBusy = false,
			taskActivity = nil,
			missionLedger = nil,
			attentionItems = {},
			overviewMissions = {},
			resourcesData = nil,
			steerDraft = "",
			steerMode = "auto",
			steerNotice = nil,
			activeTab = "attention",
			selectedTab = "attention",
			selectedTaskId = nil,
			selectedGateId = nil,
			lastSeq = 0,
			viewMode = "default",
			snapshotVersion = 0,
			tasks = {},
			gates = {},
			evidence = {},
			failures = {},
			plan = {},
			timeline = {},
			cost = {},
			treeHash = "",
			treeHashStatus = "",
			mobile = { ios = {}, android = {} },
			filter = "",
			offline = true,
			bridgeConnected = false,
			pendingGateIds = {},
			gateNotes = {},
			loading = true,
			lastError = nil,
			capabilities = {},
			availableDrivers = {},
			capabilitiesLoaded = false,
			capabilityManifest = nil,
			capabilitiesError = nil,
			mrPanel = mrModel.init({}),
			mrData = { projects = {}, config = nil, mrs = {}, files = {}, nativeLeaves = {}, ciJobs = {}, discussions = {}, findings = {} },
			mrNotice = "",
			mrError = nil,
			mrLoading = false,
		}
	end

	local function scheduleHostRender(cx: any)
		if isObj(cx) and type(cx.render) == "function" then
			pcall(function()
				cx:render()
			end)
		end
	end

	local function makeMrControllerDeps(): { [string]: any }
		return {
			bridge = sharedBridge,
			scheduleRender = scheduleHostRender,
			getKv = function(k: string)
				if not isObj(kvApi) or type(kvApi.get) ~= "function" then
					return nil
				end
				local ok, val = pcall(function()
					return kvApi.get(k)
				end)
				return ok and val or nil
			end,
			setKv = function(k: string, v: any)
				if not isObj(kvApi) or type(kvApi.set) ~= "function" then
					return
				end
				pcall(function()
					kvApi.set(k, v)
				end)
			end,
			openUrl = function(url: string, cx: any)
				if isObj(cx) and type(cx.open) == "function" then
					cx:open(url)
					return
				end
				processRunFn({ "open", url }, { timeout_ms = 5000 }, function() end)
			end,
		}
	end

	local function buildMrModelFields(state: MissionState): { [string]: any }
		return mrController.buildMrModelFields(state)
	end

	local function refreshMrFromCore(state: MissionState, cx: BlockCx)
		mrController.refreshMrFromCore(state, cx, makeMrControllerDeps())
	end

	local function handleMrHostEvent(state: MissionState, key: string, name: string, value: any, cx: BlockCx): boolean
		return mrController.handleMrHostEvent(state, key, name, value, cx, makeMrControllerDeps())
	end

	local blockDef: BlockDef<MissionState> = {
		init = function(cx: BlockCx, args: { string }, saved: any): MissionState
			ensureRuntime()
			local state = freshState()
			if type(saved) == "table" and saved.selectedProjectId ~= nil then
				state.mrPanel.selectedProjectId = tostring(saved.selectedProjectId)
			end
			store:initBlock(state, cx, args, saved)
			if state.activeTab == "mr" and (type(viewModel.hasCapability) ~= "function" or viewModel.hasCapability(state, "gitops")) then
				refreshMrFromCore(state, cx)
			end
			return state
		end,

		model = function(state: MissionState, _cx: BlockCx): { [string]: any }
			local tasks = state.tasks or {}
			local summary = if state.loading then "Loading Mission Control…" elseif state.offline then "Offline · showing cached state" else ("Mission Control · " .. tostring(#tasks) .. " tasks")
			local activeTab = state.activeTab or state.selectedTab or "overview"
			local baseNativeLeaves: { [string]: any } = {}
			if type(state.nativeLeaves) == "table" then
				for k, v in pairs(state.nativeLeaves) do
					baseNativeLeaves[k] = v
				end
			end

			local out: { [string]: any } = {
				mountKind = "block",
				activeTab = activeTab,
				selectedTab = state.selectedTab or state.activeTab or "overview",
				selectedTaskId = state.selectedTaskId,
				selectedGateId = state.selectedGateId,
				lastSeq = tonumber(state.lastSeq) or 0,
				viewMode = state.viewMode or "default",
				snapshotVersion = tonumber(state.snapshotVersion) or 0,
				summary = summary,
				loading = state.loading == true,
				offline = state.offline == true,
				bridgeConnected = state.bridgeConnected == true,
				lastError = state.lastError,
				capabilities = state.capabilities or {},
				capabilitiesLoaded = state.capabilitiesLoaded == true,
				capabilityManifest = state.capabilityManifest,
				capabilitiesError = state.capabilitiesError,
				availableDrivers = state.availableDrivers or {},
				tasks = tasks,
				gates = state.gates or {},
				attentionItems = state.attentionItems or {},
				nativeLeaves = baseNativeLeaves,
			}

			if activeTab == "mr" then
				local mrFields = buildMrModelFields(state)
				out.projects = mrFields.projects
				out.selectedProjectId = mrFields.selectedProjectId
				out.mrConfig = mrFields.mrConfig
				out.mrError = mrFields.mrError
				out.mrLoading = mrFields.mrLoading
				out.mrWebUrl = mrFields.mrWebUrl
				out.mrs = mrFields.mrs
				out.mr = mrFields.mr
				out.files = mrFields.files
				out.ciJobs = mrFields.ciJobs
				out.pipelines = mrFields.pipelines
				out.discussions = mrFields.discussions
				out.findings = mrFields.findings
				out.selectedMrIid = mrFields.selectedMrIid
				out.selectedDiffFile = mrFields.selectedDiffFile
				out.ciExpanded = mrFields.ciExpanded
				out.findingActionMenuFor = mrFields.findingActionMenuFor
				out.mrNotice = mrFields.mrNotice
				out.mrBaseSha = mrFields.mrBaseSha
				out.mrHeadSha = mrFields.mrHeadSha
				out.nativeLeaves = mrFields.nativeLeaves
			elseif activeTab == "overview" then
				out.filter = tostring(state.filter or "")
				out.overviewMissions = state.overviewMissions or {}
			elseif activeTab == "launch" then
				out.launchForm = state.launchForm or { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" }
				out.launchResult = state.launchResult
				out.launchBusy = state.launchBusy == true
			elseif activeTab == "detail" then
				out.taskActivity = state.taskActivity
				out.missionLedger = state.missionLedger
				out.plan = state.plan or {}
				out.timeline = state.timeline or {}
				out.cost = state.cost or {}
				out.treeHash = tostring(state.treeHash or "")
				out.treeHashStatus = tostring(state.treeHashStatus or "")
				out.steerDraft = state.steerDraft or ""
				out.steerMode = state.steerMode or "auto"
				out.steerNotice = state.steerNotice
			elseif activeTab == "gates" then
				out.pendingGateIds = state.pendingGateIds or {}
				out.gateNotes = state.gateNotes or {}
			elseif activeTab == "evidence" then
				out.evidence = state.evidence or {}
				out.failures = state.failures or {}
				out.mobile = state.mobile or { ios = {}, android = {} }
			elseif activeTab == "pool" then
				out.resourcesData = state.resourcesData
			end

			return out
		end,

		event = function(state: MissionState, ev: UiEvent, cx: BlockCx)
			local evAny: any = ev
			local key = tostring(evAny and evAny.key or "")
			local name = tostring(evAny and (evAny.ev or evAny.name) or "")
			local value = evAny and evAny.value or nil

			if handleMrHostEvent(state, key, name, value, cx) then
				return
			end

			local prevTab = state.activeTab
			if store ~= nil then
				store:event(state, ev, cx)
			end
			if state.activeTab == "mr" and (prevTab ~= "mr" or name == "refresh") and (type(viewModel.hasCapability) ~= "function" or viewModel.hasCapability(state, "gitops")) then
				refreshMrFromCore(state, cx)
			end
		end,

		save = function(state: MissionState): { [string]: any }
			local out = {
				selectedTab = state.selectedTab or state.activeTab or "overview",
				lastSeq = tonumber(state.lastSeq) or 0,
				viewMode = state.viewMode or "default",
			}
			if state.selectedTaskId ~= nil then
				out.selectedTaskId = state.selectedTaskId
			end
			if type(state.mrPanel) == "table" and state.mrPanel.selectedProjectId ~= nil then
				out.selectedProjectId = tostring(state.mrPanel.selectedProjectId)
			end
			return out
		end,

		title = function(state: MissionState): string?
			local openCount = 0
			for _, g in state.gates or {} do
				if type(g) == "table" then
					local s = tostring(g.status or "open"):lower()
					if s == "open" or s == "pending" or s == "waiting" then
						openCount += 1
					end
				end
			end
			if openCount > 0 then
				return "Mission Control (" .. tostring(openCount) .. ")"
			end
			return "Mission Control"
		end,

		unmount = function(state: MissionState, cx: BlockCx)
			if store == nil then
				return
			end
			store:unmountBlock(state, cx)
			if next(store.instances) == nil and sharedBridge ~= nil then
				pcall(function()
					sharedBridge:stop()
				end)
				sharedBridge = nil
				summaryCache = nil
				store:setBridgeConnected(false)
			end
		end,
	}

	local function safeReplyOnce(ev: any, state: { done: boolean }, value: any)
		if state.done then
			return
		end
		state.done = true
		pcall(function()
			ev:reply(value)
		end)
	end

	local function requestBridgeRpc(method: string, params: any, cb: (any, any) -> ())
		if sharedBridge == nil or type(sharedBridge.request) ~= "function" then
			cb(nil, { message = "bridge not initialized", code = "BRIDGE_UNAVAILABLE" })
			return
		end
		local ok, err = pcall(function()
			sharedBridge:request(method, params or {}, cb, 5000)
		end)
		if not ok then
			cb(nil, { message = tostring(err), code = "BRIDGE_CALL_FAILED" })
		end
	end

	local function findActiveMrInstance(data: { [string]: any }): any
		if store == nil or type(store.instances) ~= "table" then
			return nil
		end
		local wantedPane = data.pane
		local preferredMr: any = nil
		local fallbackInst: any = nil
		for _, inst in pairs(store.instances) do
			if type(inst) == "table" and not inst.closed and type(inst.state) == "table" then
				if wantedPane ~= nil and isObj(inst.cx) and inst.cx.pane == wantedPane then
					return inst
				end
				local st = inst.state
				local md = type(st.mrData) == "table" and st.mrData or {}
				local hasMrData = (type(md.findings) == "table" and #md.findings > 0)
					or (type(md.discussions) == "table" and #md.discussions > 0)
					or type(md.mr) == "table"
					or st.activeTab == "mr"
				if hasMrData and preferredMr == nil then
					preferredMr = inst
				end
				if fallbackInst == nil then
					fallbackInst = inst
				end
			end
		end
		return preferredMr or fallbackInst
	end

	local function handleMessage(ev: any, _cx: any): any
		local data = type(ev) == "table" and ev.data or nil
		if type(data) ~= "table" then
			return nil
		end
		local op = data.op
		if op == "workstation.review_findings" then
			local inst = findActiveMrInstance(data)
			if inst == nil then
				return { active = false, reason = "no_active_mr_block", findings = {} }
			end
			if type(mrController.collectReviewFindings) == "function" then
				return mrController.collectReviewFindings(inst.state)
			end
			local md = type(inst.state.mrData) == "table" and inst.state.mrData or {}
			return { active = true, findings = type(md.findings) == "table" and md.findings or {} }
		end
		if op == "workstation.finding_action" or op == "workstation.mr_annotation_intent" then
			local inst = findActiveMrInstance(data)
			if inst == nil then
				return { handled = false, active = false, reason = "no_active_mr_block", op = op }
			end
			if type(mrController.handleReviewIpcAction) == "function" then
				return mrController.handleReviewIpcAction(inst.state, data, inst.cx, makeMrControllerDeps())
			end
			return { handled = false, active = true, reason = "handler_unavailable", op = op }
		end
		if op ~= "workstation.mission_summary" and op ~= "workstation.core_rpc" then
			return nil
		end

		ensureRuntime()
		if sharedBridge == nil then
			return { error = { message = "Core bridge is not configured", code = "BRIDGE_UNAVAILABLE" } }
		end

		if op == "workstation.mission_summary" then
			local connectedNow = sharedBridge ~= nil and type(sharedBridge.isConnected) == "function" and sharedBridge:isConnected() == true
			if store ~= nil and not store.closed and store.bridgeConnected == true and connectedNow then
				for _, inst in pairs(store.instances) do
					if not inst.closed and type(inst.state) == "table" and next(inst.channels) ~= nil and inst.state.loading ~= true then
						safeReplyOnce(ev, { done = false }, {
							tasks = inst.state.tasks or {},
							gates = inst.state.gates or {},
							bridgeConnected = true,
							offline = false,
							lastError = inst.state.lastError,
						})
						return nil
					end
				end
			end

			local now = nowFn()
			if summaryCache ~= nil and (now - summaryCache.fetchedAt) < SUMMARY_CACHE_TTL_MS and summaryCache.payload.bridgeConnected == connectedNow then
				safeReplyOnce(ev, { done = false }, summaryCache.payload)
				return nil
			end

			table.insert(summaryWaiters, { ev = ev, replyState = { done = false } })
			if summaryInFlight then
				return nil
			end
			summaryInFlight = true

			local function flushSummary(payload: { [string]: any }, shouldCache: boolean)
				summaryInFlight = false
				if shouldCache then
					summaryCache = { payload = payload, fetchedAt = nowFn() }
				end
				local waiters = summaryWaiters
				summaryWaiters = {}
				for _, w in ipairs(waiters) do
					safeReplyOnce(w.ev, w.replyState, payload)
				end
			end

			requestBridgeRpc("task.list", { limit = 50 }, function(res: any, err: any)
				local connected = sharedBridge ~= nil and type(sharedBridge.isConnected) == "function" and sharedBridge:isConnected() == true
				local tasksOut: { [string]: any } = {}
				local lastErrOut: string? = nil
				if type(res) == "table" then
					if type(res.tasks) == "table" then
						tasksOut = res.tasks
					end
					if type(res.gates) == "table" then
						flushSummary({
							tasks = tasksOut,
							gates = res.gates,
							bridgeConnected = connected,
							offline = not connected,
							lastError = nil,
						}, connected)
						return
					end
					requestBridgeRpc("gate.list", { limit = 100 }, function(gRes: any, gErr: any)
						local gConnected = sharedBridge ~= nil and type(sharedBridge.isConnected) == "function" and sharedBridge:isConnected() == true
						local gatesOut: { [string]: any } = {}
						if type(gRes) == "table" and type(gRes.gates) == "table" then
							gatesOut = gRes.gates
						elseif gErr ~= nil then
							lastErrOut = tostring(type(gErr) == "table" and (gErr.message or gErr.code) or gErr)
						end
						flushSummary({
							tasks = tasksOut,
							gates = gatesOut,
							bridgeConnected = gConnected,
							offline = not gConnected,
							lastError = lastErrOut,
						}, gConnected and lastErrOut == nil)
					end)
					return
				end

				if err ~= nil then
					lastErrOut = tostring(type(err) == "table" and (err.message or err.code) or err)
				end
				flushSummary({
					tasks = tasksOut,
					gates = {},
					bridgeConnected = connected,
					offline = not connected,
					lastError = lastErrOut,
				}, false)
			end)
			return nil
		end

		local method = data.method
		if type(method) ~= "string" or method == "" or string.sub(method, 1, 7) == "bridge." then
			return { error = { message = "invalid or forbidden rpc method", code = "INVALID_METHOD" } }
		end
		local params = type(data.params) == "table" and data.params or {}
		local replyState = { done = false }
		requestBridgeRpc(method, params, function(res: any, err: any)
			if err ~= nil then
				safeReplyOnce(ev, replyState, {
					error = {
						message = tostring(type(err) == "table" and (err.message or err.domainCode or err.code) or err),
						code = type(err) == "table" and err.code or nil,
					},
				})
			elseif type(res) == "table" then
				safeReplyOnce(ev, replyState, res)
			else
				safeReplyOnce(ev, replyState, { result = res })
			end
		end)
		return nil
	end

	local function register()
		if isObj(ternApi) and isObj(ternApi.block) and type(ternApi.block.define) == "function" then
			ternApi.block.define("mission", blockDef)
		end
		if isObj(ternApi) and type(ternApi.on) == "function" then
			pcall(ternApi.on, "message", handleMessage)
		end
	end

	return {
		readLocalBridgeConfig = readLocalBridgeConfig,
		resolveSocketPath = resolveSocketPath,
		ensureRuntime = ensureRuntime,
		freshState = freshState,
		blockDef = blockDef,
		handleMessage = handleMessage,
		register = register,
		getStore = function()
			return store
		end,
		getBridge = function()
			return sharedBridge
		end,
	}
end

return M
