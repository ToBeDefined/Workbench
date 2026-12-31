--!nonstrict
-- Workstation Mission Control block host service.

local hostStore = require("./src/host-store")
local bridgeClient = require("./src/bridge-client")
local viewModel = require("./src/view-model")
local mrModel = require("./mr/model-mr")
local mrActions = require("./mr/actions-mr")

type MissionState = { [string]: any }

local store: any = nil
local sharedBridge: any = nil

local function readLocalBridgeConfig(): { [string]: any }?
	local ok, cfg = pcall(function()
		return tern.kv.get("localBridge")
	end)
	if ok and type(cfg) == "table" then
		return cfg
	end
	return nil
end

local function resolveSocketPath(): string?
	local candidates = {
		tern.getenv("WORKSTATION_CORE_SOCKET"),
		tern.getenv("WORKSTATION_SOCKET"),
	}
	local kvCfg = readLocalBridgeConfig()
	if kvCfg ~= nil then
		table.insert(candidates, kvCfg.socketPath)
	end
	for _, v in candidates do
		if type(v) == "string" and v ~= "" then
			return v
		end
	end
	local home = tern.getenv("HOME")
	if type(home) == "string" and home ~= "" then
		return home .. "/.workstation/workstation.sock"
	end
	return nil
end

local function ensureRuntime()
	if store ~= nil then
		return
	end
	local okRoute, urlRoute = pcall(require, "./src/url-route")
	store = hostStore.create({
		decodeIntent = viewModel.decodeIntent,
		applyEvent = viewModel.applyEvent,
		throttleMs = 50,
		buildRouteUrl = (okRoute and type(urlRoute) == "table" and urlRoute.buildRouteUrl) or nil,
	})

	local socketPath = resolveSocketPath()
	local autostart = tern.getenv("WORKSTATION_BRIDGE_AUTOSTART") == "1"
	if socketPath ~= nil or autostart then
		local bOpts: { [string]: any } = {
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
		local bridgeBin = tern.getenv("WORKSTATION_STDIO_BRIDGE_BIN")
		if (type(bridgeBin) ~= "string" or bridgeBin == "") and kvCfg ~= nil then
			bridgeBin = kvCfg.bridgeBinary
		end
		if type(bridgeBin) == "string" and bridgeBin ~= "" then
			bOpts.bridgeBinary = bridgeBin
		else
			local explicitBridgePath = tern.getenv("WORKSTATION_STDIO_BRIDGE_PATH")
			if type(explicitBridgePath) == "string" and explicitBridgePath ~= "" then
				bOpts.bridgePath = explicitBridgePath
			else
				bOpts.bridgeBinary = "workstation-stdio-bridge"
			end
		end
		local nodePath = tern.getenv("WORKSTATION_BRIDGE_NODE")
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
		mrPanel = mrModel.init({}),
		mrData = { mrs = {}, files = {}, nativeLeaves = {}, ciJobs = {}, discussions = {}, findings = {} },
		mrNotice = "",
	}
end

local function scheduleHostRender(cx: any)
	if (type(cx) == "table" or type(cx) == "userdata") and type(cx.render) == "function" then
		pcall(function()
			cx:render()
		end)
	end
end

local function buildMrModelFields(state: MissionState): { [string]: any }
	local md = type(state.mrData) == "table" and state.mrData or {}
	local mp = type(state.mrPanel) == "table" and state.mrPanel or {}
	local nativeLeaves = {}
	if type(state.nativeLeaves) == "table" then
		for k, v in pairs(state.nativeLeaves) do
			nativeLeaves[k] = v
		end
	end
	if type(md.nativeLeaves) == "table" then
		for k, v in pairs(md.nativeLeaves) do
			nativeLeaves[k] = v
		end
	end
	return {
		mrs = md.mrs or {},
		mr = md.mr,
		files = md.files or {},
		ciJobs = md.ciJobs or {},
		pipelines = md.pipelines or {},
		discussions = md.discussions or {},
		findings = md.findings or state.findings or {},
		selectedMrIid = mp.selectedMrIid or md.selectedMrIid,
		selectedDiffFile = mp.selectedDiffFile,
		ciExpanded = mp.ciExpanded == true,
		findingActionMenuFor = mp.findingActionMenuFor,
		mrNotice = state.mrNotice or "",
		nativeLeaves = nativeLeaves,
		mrBaseSha = md.baseSha,
		mrHeadSha = md.headSha,
	}
end

local function requestMrCore(sharedBridgeAny: any, method: string, params: any, cb: any)
	if sharedBridgeAny == nil or type(sharedBridgeAny.request) ~= "function" then
		return
	end
	pcall(function()
		sharedBridgeAny:request(method, params, function(res: any, err: any)
			if err == nil and type(res) == "table" then
				pcall(cb, res)
			end
		end, 8000)
	end)
end

local function refreshMrFromCore(state: MissionState, cx: BlockCx)
	if sharedBridge == nil then
		return
	end
	local mp = type(state.mrPanel) == "table" and state.mrPanel or nil
	local mrIid = mp and mp.selectedMrIid or nil
	if mrIid == nil and type(state.mrData) == "table" and type(state.mrData.mrs) == "table" and type(state.mrData.mrs[1]) == "table" then
		mrIid = state.mrData.mrs[1].iid or state.mrData.mrs[1].mrIid
		if mrIid ~= nil and mp ~= nil then
			mp.selectedMrIid = mrIid
		end
	end
	if mrIid == nil then
		scheduleHostRender(cx)
		return
	end

	state.mrData = type(state.mrData) == "table" and state.mrData or {}
	local md = state.mrData

	requestMrCore(sharedBridge, "mr.get", { iid = tonumber(mrIid) or mrIid }, function(mrRes: any)
		md.mr = mrRes
		local found = false
		local list = type(md.mrs) == "table" and md.mrs or {}
		for i, m in ipairs(list) do
			if type(m) == "table" and tostring(m.iid) == tostring(mrRes.iid or mrIid) then
				list[i] = mrRes
				found = true
				break
			end
		end
		if not found then
			table.insert(list, mrRes)
		end
		md.mrs = list
		scheduleHostRender(cx)
	end)

	requestMrCore(sharedBridge, "mr.listDiff", { iid = tonumber(mrIid) or mrIid }, function(diffRes: any)
		local filesIn = type(diffRes.files) == "table" and diffRes.files or {}
		local filesOut = {}
		local leaves = {}
		for i, f in ipairs(filesIn) do
			if type(f) == "table" then
				local copy = {}
				for k, v in pairs(f) do
					copy[k] = v
				end
				local tok = type(f.nativeToken) == "string" and f.nativeToken or mrModel.nativeTokenForFile(f, i)
				copy.nativeToken = tok
				leaves[tok] = { kind = "diff", text = tostring(f.patch or ""), lang = "diff" }
				table.insert(filesOut, copy)
			end
		end
		md.files = filesOut
		md.nativeLeaves = leaves
		if diffRes.baseSha ~= nil then
			md.baseSha = diffRes.baseSha
		end
		if diffRes.headSha ~= nil then
			md.headSha = diffRes.headSha
		end
		if mp ~= nil and (mp.selectedDiffFile == nil or mp.selectedDiffFile == "") and type(filesOut[1]) == "table" then
			mp.selectedDiffFile = filesOut[1].newPath or filesOut[1].path
		end
		scheduleHostRender(cx)
	end)

	requestMrCore(sharedBridge, "mr.listPipelines", { iid = tonumber(mrIid) or mrIid }, function(pipeRes: any)
		local pipes = type(pipeRes.pipelines) == "table" and pipeRes.pipelines or {}
		md.pipelines = pipes
		local jobs = {}
		for _, p in ipairs(pipes) do
			if type(p) == "table" then
				if type(p.jobs) == "table" and #p.jobs > 0 then
					for _, j in ipairs(p.jobs) do
						if type(j) == "table" then
							table.insert(jobs, j)
						end
					end
				else
					table.insert(jobs, { id = p.id, name = "pipeline #" .. tostring(p.id or "?"), status = p.status, normalized = p.normalized })
				end
			end
		end
		md.ciJobs = jobs
		scheduleHostRender(cx)
	end)

	requestMrCore(sharedBridge, "mr.discussions", { iid = tonumber(mrIid) or mrIid }, function(discRes: any)
		if type(discRes.discussions) == "table" then
			md.discussions = discRes.discussions
		end
		scheduleHostRender(cx)
	end)
end

local function handleMrHostEvent(state: MissionState, key: string, name: string, value: any, cx: BlockCx): boolean
	if key == "mr-panel" then
		local panel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
		if name == "select_mr" then
			state.mrPanel = mrModel.reduce(panel, { type = "select_mr", mrIid = tonumber(value) or value })
			state.mrNotice = ""
			refreshMrFromCore(state, cx)
			return true
		elseif name == "select_diff_file" then
			state.mrPanel = mrModel.reduce(panel, { type = "select_diff_file", path = value })
			scheduleHostRender(cx)
			return true
		elseif name == "toggle_ci" then
			state.mrPanel = mrModel.reduce(panel, { type = "toggle_ci" })
			scheduleHostRender(cx)
			return true
		end
		return true
	end

	if string.sub(key, 1, 10) == "mr-intent:" then
		local kind = string.sub(key, 11)
		local itemId = tostring(name or "")
		local mrIid = tonumber(value) or (type(state.mrPanel) == "table" and state.mrPanel.selectedMrIid) or nil
		if kind == "open_native_review" then
			local intent = mrActions.openNativeReview({
				path = itemId,
				mrIid = mrIid,
				mergeBaseSha = type(state.mrData) == "table" and state.mrData.baseSha or nil,
				headSha = type(state.mrData) == "table" and state.mrData.headSha or nil,
			})
			state.mrNotice = "Native review intent: " .. tostring(intent.path or itemId)
			state.mrPendingNativeReview = intent
			scheduleHostRender(cx)
			return true
		elseif kind == "adopt_finding" then
			local intent = mrActions.adoptFinding(itemId, { mrIid = mrIid })
			if type(state.mrData) == "table" and type(state.mrData.findings) == "table" then
				for _, f in ipairs(state.mrData.findings) do
					if type(f) == "table" and tostring(f.findingId or f.id) == itemId then
						f.adopted = true
					end
				end
			end
			state.mrNotice = "Adopted finding " .. tostring(intent.findingId) .. " (queued for writer)"
			scheduleHostRender(cx)
			return true
		elseif kind == "dismiss_finding" then
			local intent = mrActions.dismissFinding(itemId, { mrIid = mrIid })
			state.mrNotice = "Dismissed finding " .. tostring(intent.findingId)
			scheduleHostRender(cx)
			return true
		elseif kind == "reply_mr_discussion" then
			local mp = type(state.mrPanel) == "table" and state.mrPanel or {}
			local pending = type(mp.pendingReply) == "table" and mp.pendingReply or nil
			if pending ~= nil and tostring(pending.discussionId) == itemId then
				mp.pendingReply = nil
				state.mrPanel = mp
				state.mrNotice = "Reply confirmed (sending to MR)…"
				if sharedBridge ~= nil and mrIid ~= nil then
					pcall(function()
						sharedBridge:request("mr.reply", {
							iid = tonumber(mrIid) or mrIid,
							discussionId = itemId,
							body = tostring(pending.body or "Acknowledged via Workstation Mission Control"),
						}, function(_res: any, err: any)
							if err == nil then
								state.mrNotice = "Reply posted to discussion " .. itemId
							else
								state.mrNotice = "Reply failed: " .. tostring(type(err) == "table" and err.message or err)
							end
							scheduleHostRender(cx)
						end, 10000)
					end)
				end
			else
				state.mrPanel = mp
				mp.pendingReply = { discussionId = itemId, mrIid = mrIid }
				state.mrNotice = "Confirm reply to " .. itemId .. " (click Reply again to confirm)"
			end
			scheduleHostRender(cx)
			return true
		end
		return false
	end

	return false
end

local def: BlockDef<MissionState> = {
	init = function(cx: BlockCx, args: { string }, saved: any): MissionState
		ensureRuntime()
		local state = freshState()
		store:initBlock(state, cx, args, saved)
		return state
	end,

	model = function(state: MissionState, _cx: BlockCx): { [string]: any }
		local tasks = state.tasks or {}
		local summary = if state.loading then "Loading Mission Control…" elseif state.offline then "Offline · showing cached state" else ("Mission Control · " .. tostring(#tasks) .. " tasks")
		local mrFields = buildMrModelFields(state)
		return {
			mrs = mrFields.mrs,
			mr = mrFields.mr,
			files = mrFields.files,
			ciJobs = mrFields.ciJobs,
			pipelines = mrFields.pipelines,
			discussions = mrFields.discussions,
			findings = mrFields.findings,
			selectedMrIid = mrFields.selectedMrIid,
			selectedDiffFile = mrFields.selectedDiffFile,
			ciExpanded = mrFields.ciExpanded,
			findingActionMenuFor = mrFields.findingActionMenuFor,
			mrNotice = mrFields.mrNotice,
			mrBaseSha = mrFields.mrBaseSha,
			mrHeadSha = mrFields.mrHeadSha,
			activeTab = state.activeTab or state.selectedTab or "overview",
			selectedTab = state.selectedTab or state.activeTab or "overview",
			selectedTaskId = state.selectedTaskId,
			selectedGateId = state.selectedGateId,
			lastSeq = tonumber(state.lastSeq) or 0,
			viewMode = state.viewMode or "default",
			snapshotVersion = tonumber(state.snapshotVersion) or 0,
			tasks = tasks,
			gates = state.gates or {},
			evidence = state.evidence or {},
			failures = state.failures or {},
			plan = state.plan or {},
			timeline = state.timeline or {},
			cost = state.cost or {},
			treeHash = tostring(state.treeHash or ""),
			treeHashStatus = tostring(state.treeHashStatus or ""),
			mobile = state.mobile or { ios = {}, android = {} },
			filter = tostring(state.filter or ""),
			offline = state.offline == true,
			bridgeConnected = state.bridgeConnected == true,
			pendingGateIds = state.pendingGateIds or {},
			gateNotes = state.gateNotes or {},
			loading = state.loading == true,
			lastError = state.lastError,
			summary = summary,
			launchForm = state.launchForm or { goal = "", cwd = "", mode = "workflow", driverKind = "omp-rpc", isolationMode = "auto", autonomyProfile = "A2" },
			launchResult = state.launchResult,
			launchBusy = state.launchBusy == true,
			taskActivity = state.taskActivity,
			missionLedger = state.missionLedger,
			attentionItems = state.attentionItems or {},
			overviewMissions = state.overviewMissions or {},
			resourcesData = state.resourcesData,
			steerDraft = state.steerDraft or "",
			steerMode = state.steerMode or "auto",
			steerNotice = state.steerNotice,
			mountKind = "block",
			nativeLeaves = mrFields.nativeLeaves,
		}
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
		if state.activeTab == "mr" and prevTab ~= "mr" then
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
			store:setBridgeConnected(false)
		end
	end,
}

tern.block.define("mission", def)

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

pcall(tern.on, "message", function(ev: any, _cx: any)
	local data = type(ev) == "table" and ev.data or nil
	if type(data) ~= "table" then
		return nil
	end
	local op = data.op
	if op == "workstation.review_findings" then
		return { findings = {} }
	end
	if op == "workstation.finding_action" or op == "workstation.mr_annotation_intent" then
		return { handled = false }
	end
	if op ~= "workstation.mission_summary" and op ~= "workstation.core_rpc" then
		return nil
	end

	ensureRuntime()
	if sharedBridge == nil then
		return { error = { message = "Core bridge is not configured", code = "BRIDGE_UNAVAILABLE" } }
	end

	if op == "workstation.mission_summary" then
		local replyState = { done = false }
		local tasksOut: { [string]: any } = {}
		local gatesOut: { [string]: any } = {}
		local lastErrOut: string? = nil
		local remaining = 2
		local function finishOne()
			remaining -= 1
			if remaining == 0 then
				local connected = sharedBridge ~= nil and sharedBridge:isConnected()
				safeReplyOnce(ev, replyState, {
					tasks = tasksOut,
					gates = gatesOut,
					bridgeConnected = connected,
					offline = not connected,
					lastError = lastErrOut,
				})
			end
		end
		requestBridgeRpc("task.list", { limit = 50 }, function(res: any, err: any)
			if type(res) == "table" and type(res.tasks) == "table" then
				tasksOut = res.tasks
			elseif err ~= nil and lastErrOut == nil then
				lastErrOut = tostring(type(err) == "table" and (err.message or err.code) or err)
			end
			finishOne()
		end)
		requestBridgeRpc("gate.list", { limit = 100 }, function(res: any, err: any)
			if type(res) == "table" and type(res.gates) == "table" then
				gatesOut = res.gates
			elseif err ~= nil and lastErrOut == nil then
				lastErrOut = tostring(type(err) == "table" and (err.message or err.code) or err)
			end
			finishOne()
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
end)
