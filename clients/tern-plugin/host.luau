--!nonstrict
-- Workbench Mission Control block host service.

local hostStore = require("./src/host-store")
local bridgeClient = require("./src/bridge-client")
local viewModel = require("./src/view-model")

type MissionState = { [string]: any }

local store: any = nil
local sharedBridge: any = nil

local function resolveSocketPath(): string?
	local candidates = {
		tern.getenv("WORKBENCH_CORE_SOCKET"),
		tern.getenv("WB_CORE_SOCKET"),
		tern.getenv("WORKBENCH_SOCKET"),
	}
	for _, v in candidates do
		if type(v) == "string" and v ~= "" then
			return v
		end
	end
	return nil
end

local function ensureRuntime()
	if store ~= nil then
		return
	end
	store = hostStore.create({
		decodeIntent = viewModel.decodeIntent,
		applyEvent = viewModel.applyEvent,
		throttleMs = 50,
	})

	local socketPath = resolveSocketPath()
	local autostart = tern.getenv("WB_BRIDGE_AUTOSTART") == "1"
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
		local bridgePath = tern.getenv("WB_STDIO_BRIDGE_PATH")
		if type(bridgePath) == "string" and bridgePath ~= "" then
			bOpts.bridgePath = bridgePath
		end
		local nodePath = tern.getenv("WB_BRIDGE_NODE")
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
		activeTab = "overview",
		selectedTab = "overview",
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
		offline = false,
		bridgeConnected = true,
		pendingGateIds = {},
		gateNotes = {},
		loading = true,
		lastError = nil,
	}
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
		return {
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
			bridgeConnected = state.bridgeConnected ~= false,
			pendingGateIds = state.pendingGateIds or {},
			gateNotes = state.gateNotes or {},
			loading = state.loading == true,
			lastError = state.lastError,
			summary = summary,
			nativeLeaves = {},
		}
	end,

	event = function(state: MissionState, ev: UiEvent, cx: BlockCx)
		if store ~= nil then
			store:event(state, ev, cx)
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
