--!nonstrict
-- Workbench Mission Control block host skeleton (extended by M2-PLG-04).

local bridgeClient = require("./src/bridge-client")

type MissionState = {
	selectedTab: string,
	selectedTaskId: string?,
	lastSeq: number,
	viewMode: string,
	summary: string,
	bridgeModuleLoaded: boolean,
}

local function initialState(args: { string }, saved: any): MissionState
	local st: MissionState = {
		selectedTab = "overview",
		selectedTaskId = nil,
		lastSeq = 0,
		viewMode = "default",
		summary = "Workbench Mission Control",
		bridgeModuleLoaded = type(bridgeClient.create) == "function",
	}
	if type(saved) == "table" then
		if type(saved.selectedTab) == "string" then
			st.selectedTab = saved.selectedTab
		end
		if type(saved.selectedTaskId) == "string" then
			st.selectedTaskId = saved.selectedTaskId
		end
		if type(saved.lastSeq) == "number" then
			st.lastSeq = saved.lastSeq
		end
		if type(saved.viewMode) == "string" then
			st.viewMode = saved.viewMode
		end
	end
	if #args > 0 and args[1] ~= "" then
		st.selectedTaskId = args[1]
	end
	return st
end

local def: BlockDef<MissionState> = {
	init = function(cx: BlockCx, args: { string }, saved: any): MissionState
		local st = initialState(args, saved)
		if st.selectedTaskId then
			st.summary = "Task " .. tostring(st.selectedTaskId)
		else
			st.summary = "Mission Control · pane " .. tostring(cx.pane)
		end
		return st
	end,

	model = function(state: MissionState, _cx: BlockCx): { [string]: any }
		return {
			activeTab = state.selectedTab,
			selectedTaskId = state.selectedTaskId,
			lastSeq = state.lastSeq,
			viewMode = state.viewMode,
			summary = state.summary,
			bridgeLoaded = state.bridgeModuleLoaded,
			nativeLeaves = {},
		}
	end,

	event = function(state: MissionState, ev: UiEvent, cx: BlockCx)
		if ev.ev == "tab" or ev.key == "tab" then
			if type(ev.value) == "string" and ev.value ~= "" then
				state.selectedTab = ev.value
				cx:render()
			end
		end
	end,

	save = function(state: MissionState): { [string]: any }
		return {
			selectedTab = state.selectedTab,
			selectedTaskId = state.selectedTaskId,
			lastSeq = state.lastSeq,
			viewMode = state.viewMode,
		}
	end,

	title = function(_state: MissionState): string?
		return "Mission Control"
	end,

	unmount = function(state: MissionState, _cx: BlockCx)
		state.summary = "Mission Control closed"
	end,
}

tern.block.define("mission", def)
