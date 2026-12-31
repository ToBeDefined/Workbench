--!nonstrict
-- Pure Mission Control view-model reducer for the restricted ui bundle.
-- Zero requires so host test VMs can load it directly via require('../src/view-model').

local M = {}

local VALID_TABS = {
	attention = true,
	pool = true,
	launch = true,
	overview = true,
	detail = true,
	gates = true,
	evidence = true,
	mr = true,
}

local TAB_CAPABILITIES = {
	mr = "gitops",
}

M.DEFAULT_DRIVERS = {
	{
		id = "omp-rpc",
		label = "omp RPC",
		aliases = {},
		available = true,
		capabilities = { "streaming", "steer", "workflow" },
		supportsCustomCommand = true,
		isFallback = true,
	},
	{
		id = "acp",
		label = "ACP Agent",
		aliases = { "acp-v1" },
		available = true,
		capabilities = { "stdio" },
		supportsCustomCommand = true,
		isFallback = true,
	},
}

local function shallowCopy(t)
	local out = {}
	if type(t) == "table" then
		for k, v in t do
			out[k] = v
		end
	end
	return out
end

local function normalizeList(raw)
	local out = {}
	if type(raw) ~= "table" then
		return out
	end
	local isArray = (#raw > 0) or (next(raw) == nil)
	if isArray then
		for _, item in raw do
			if type(item) == "table" then
				table.insert(out, shallowCopy(item))
			else
				table.insert(out, item)
			end
		end
		return out
	end
	for k, item in raw do
		if type(item) == "table" then
			local copy = shallowCopy(item)
			if copy.id == nil then
				copy.id = tostring(k)
			end
			table.insert(out, copy)
		end
	end
	table.sort(out, function(a, b)
		return tostring(a.id or "") < tostring(b.id or "")
	end)
	return out
end

local function isResolvedGate(g)
	if type(g) ~= "table" then
		return false
	end
	if g.resolution ~= nil or g.resolvedAt ~= nil then
		return true
	end
	local s = tostring(g.status or ""):lower()
	return s == "resolved" or s == "approved" or s == "rejected" or s == "expired" or s == "cancelled" or s == "closed"
end

local function reconcileGates(gates, pendingMap)
	local nextPending = shallowCopy(pendingMap)
	local seen = {}
	local outGates = {}
	for i, g in gates do
		local copy = shallowCopy(g)
		local id = tostring(copy.id or i)
		seen[id] = true
		if isResolvedGate(copy) then
			nextPending[id] = nil
			copy.pending = false
		elseif nextPending[id] ~= nil then
			copy.pending = true
			copy.optimisticChoice = nextPending[id]
		else
			copy.pending = false
		end
		outGates[i] = copy
	end
	for pendingId in nextPending do
		if not seen[pendingId] then
			nextPending[pendingId] = nil
		end
	end
	return outGates, nextPending
end

function M.init(opts)
	local o = opts or {}
	local activeTab = tostring(o.activeTab or o.selectedTab or "overview")
	if not VALID_TABS[activeTab] then
		activeTab = "overview"
	end
	return {
		activeTab = activeTab,
		selectedTab = activeTab,
		selectedTaskId = o.selectedTaskId,
		selectedGateId = o.selectedGateId,
		snapshotVersion = tonumber(o.snapshotVersion or 0) or 0,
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
		filter = tostring(o.filter or ""),
		offline = o.offline == true,
		bridgeConnected = o.bridgeConnected ~= false and o.offline ~= true,
		pendingGateIds = {},
		gateNotes = {},
		viewMode = tostring(o.viewMode or "default"),
		capabilities = if type(o.capabilities) == "table" then normalizeList(o.capabilities) else {},
		availableDrivers = if type(o.availableDrivers) == "table" then normalizeList(o.availableDrivers) else {},
		capabilitiesLoaded = o.capabilitiesLoaded == true,
		capabilityManifest = if type(o.capabilityManifest) == "table" then shallowCopy(o.capabilityManifest) else nil,
	}
end

local function syncTab(state, tab)
	state.activeTab = tab
	state.selectedTab = tab
end

function M.applySnapshot(state, snapshot)
	if type(state) ~= "table" or type(snapshot) ~= "table" then
		return state
	end
	local version = tonumber(snapshot.version or snapshot.rev or snapshot.seq or 0) or 0
	if version < (tonumber(state.snapshotVersion) or 0) then
		return state
	end

	local nextState = shallowCopy(state)
	nextState.snapshotVersion = version

	if snapshot.tasks ~= nil then
		nextState.tasks = normalizeList(snapshot.tasks)
	end
	if snapshot.gates ~= nil or snapshot.pendingGateIds ~= nil then
		local baseGates = if snapshot.gates ~= nil then normalizeList(snapshot.gates) else state.gates or {}
		local pendingSource = if type(snapshot.pendingGateIds) == "table" then snapshot.pendingGateIds else state.pendingGateIds
		local mergedGates, mergedPending = reconcileGates(baseGates, pendingSource)
		nextState.gates = mergedGates
		nextState.pendingGateIds = mergedPending
	else
		nextState.pendingGateIds = shallowCopy(state.pendingGateIds)
	end

	local listFields = { "evidence", "failures", "plan", "timeline" }
	for _, field in listFields do
		if snapshot[field] ~= nil then
			nextState[field] = normalizeList(snapshot[field])
		end
	end

	if type(snapshot.cost) == "table" then
		nextState.cost = shallowCopy(snapshot.cost)
	end
	if snapshot.treeHash ~= nil or snapshot.tree_hash ~= nil then
		nextState.treeHash = tostring(snapshot.treeHash or snapshot.tree_hash or "")
	end
	if snapshot.treeHashStatus ~= nil or snapshot.treeHashGateStatus ~= nil then
		nextState.treeHashStatus = tostring(snapshot.treeHashStatus or snapshot.treeHashGateStatus)
	end
	if type(snapshot.mobile) == "table" then
		nextState.mobile = {
			ios = shallowCopy(snapshot.mobile.ios or {}),
			android = shallowCopy(snapshot.mobile.android or {}),
		}
	end

	if snapshot.selectedTaskId ~= nil then
		nextState.selectedTaskId = snapshot.selectedTaskId
	end
	if snapshot.selectedGateId ~= nil then
		nextState.selectedGateId = snapshot.selectedGateId
	end
	if snapshot.filter ~= nil then
		nextState.filter = tostring(snapshot.filter)
	end
	if snapshot.viewMode ~= nil then
		nextState.viewMode = tostring(snapshot.viewMode)
	end
	if snapshot.bridgeConnected ~= nil then
		nextState.bridgeConnected = not not snapshot.bridgeConnected
		nextState.offline = not nextState.bridgeConnected
	elseif snapshot.offline ~= nil then
		nextState.offline = not not snapshot.offline
		nextState.bridgeConnected = not nextState.offline
	end

	if type(snapshot.gateNotes) == "table" then
		local notes = shallowCopy(state.gateNotes)
		for k, v in snapshot.gateNotes do
			notes[tostring(k)] = tostring(v)
		end
		nextState.gateNotes = notes
	else
		nextState.gateNotes = shallowCopy(state.gateNotes)
	end

	if snapshot.capabilities ~= nil then
		nextState.capabilities = normalizeList(snapshot.capabilities)
	end
	if snapshot.availableDrivers ~= nil then
		nextState.availableDrivers = normalizeList(snapshot.availableDrivers)
	end
	if snapshot.capabilitiesLoaded ~= nil then
		nextState.capabilitiesLoaded = snapshot.capabilitiesLoaded == true
	end
	if type(snapshot.capabilityManifest) == "table" then
		nextState.capabilityManifest = shallowCopy(snapshot.capabilityManifest)
	end

	local tab = tostring(state.activeTab or state.selectedTab or "overview")
	syncTab(nextState, tab)
	return nextState
end

local function upsertById(list, item)
	if type(item) ~= "table" or item.id == nil then
		return list
	end
	local out = {}
	local found = false
	local idStr = tostring(item.id)
	for _, existing in list or {} do
		if type(existing) == "table" and tostring(existing.id) == idStr then
			local merged = shallowCopy(existing)
			for k, v in item do
				merged[k] = v
			end
			table.insert(out, merged)
			found = true
		else
			table.insert(out, existing)
		end
	end
	if not found then
		table.insert(out, shallowCopy(item))
	end
	return out
end

local function removeById(list, id)
	local out = {}
	local idStr = tostring(id)
	for _, item in list or {} do
		if not (type(item) == "table" and tostring(item.id) == idStr) then
			table.insert(out, item)
		end
	end
	return out
end

function M.applyEvent(state, actionEvent)
	if type(state) ~= "table" or type(actionEvent) ~= "table" then
		return state
	end
	local kind = tostring(actionEvent.type or actionEvent.kind or "")

	if kind == "server_snapshot" then
		return M.applySnapshot(state, actionEvent.snapshot or actionEvent.payload or actionEvent)
	end

	if kind == "task_selected" then
		local nextState = shallowCopy(state)
		nextState.selectedTaskId = actionEvent.taskId or actionEvent.id
		return nextState
	end

	if kind == "tab_changed" then
		local tab = tostring(actionEvent.tab or actionEvent.value or "")
		if not VALID_TABS[tab] then
			return state
		end
		local nextState = shallowCopy(state)
		syncTab(nextState, tab)
		return nextState
	end

	if kind == "gate_resolved_locally" then
		local gateId = actionEvent.gateId or actionEvent.id
		local choice = tostring(actionEvent.choice or actionEvent.value or "approve")
		if gateId == nil then
			return state
		end
		local idStr = tostring(gateId)
		local nextState = shallowCopy(state)
		local pending = shallowCopy(state.pendingGateIds)
		pending[idStr] = choice
		nextState.pendingGateIds = pending
		nextState.gates, nextState.pendingGateIds = reconcileGates(state.gates or {}, pending)
		return nextState
	end

	if kind == "bridge_disconnected" then
		local nextState = shallowCopy(state)
		nextState.offline = true
		nextState.bridgeConnected = false
		return nextState
	end

	if kind == "bridge_connected" then
		local nextState = shallowCopy(state)
		nextState.offline = false
		nextState.bridgeConnected = true
		return nextState
	end

	if kind == "capabilities_loaded" then
		local nextState = shallowCopy(state)
		local manifest = if type(actionEvent.manifest) == "table" then actionEvent.manifest elseif type(actionEvent.capabilityManifest) == "table" then actionEvent.capabilityManifest else nil
		local rawCaps = actionEvent.capabilities or (manifest and manifest.capabilities)
		local rawDrivers = actionEvent.availableDrivers or actionEvent.drivers or (manifest and manifest.drivers)
		if type(rawCaps) == "table" then
			nextState.capabilities = normalizeList(rawCaps)
			nextState.capabilitiesLoaded = true
		end
		if type(rawDrivers) == "table" then
			nextState.availableDrivers = normalizeList(rawDrivers)
		end
		if manifest ~= nil then
			nextState.capabilityManifest = shallowCopy(manifest)
		end
		return nextState
	end

	if kind == "capabilities_reset" then
		local nextState = shallowCopy(state)
		nextState.capabilitiesLoaded = false
		return nextState
	end

	if kind == "task.upsert" or kind == "task.upserted" or kind == "task.updated" then
		local nextState = shallowCopy(state)
		nextState.tasks = upsertById(state.tasks, actionEvent.task or actionEvent.data)
		return nextState
	end

	if kind == "task.removed" or kind == "task.deleted" then
		local nextState = shallowCopy(state)
		nextState.tasks = removeById(state.tasks, actionEvent.taskId or actionEvent.id)
		return nextState
	end

	if kind == "gate.upsert" or kind == "gate.opened" or kind == "gate.updated" or kind == "gate.resolved" then
		local gate = actionEvent.gate or actionEvent.data or actionEvent
		if gate.id == nil and actionEvent.gateId ~= nil then
			gate = shallowCopy(gate)
			gate.id = actionEvent.gateId
		end
		if kind == "gate.resolved" and gate.status == nil then
			gate = shallowCopy(gate)
			gate.status = "resolved"
		end
		local nextState = shallowCopy(state)
		local nextGates = upsertById(state.gates, gate)
		nextState.gates, nextState.pendingGateIds = reconcileGates(nextGates, state.pendingGateIds)
		return nextState
	end

	if kind == "timeline.append" then
		local nextState = shallowCopy(state)
		local timeline = {}
		for _, item in state.timeline or {} do
			table.insert(timeline, item)
		end
		table.insert(timeline, actionEvent.entry or actionEvent.data or actionEvent)
		while #timeline > 200 do
			table.remove(timeline, 1)
		end
		nextState.timeline = timeline
		return nextState
	end

	return state
end

local function triple(key, name, value): (string, string, string)
	return key, name, value
end

function M.encodeUiEvent(ev)
	if type(ev) ~= "table" then
		return nil
	end
	local key = tostring(ev.key or "")
	local name = tostring(ev.ev or ev.name or "")
	local value = ev.value

	if name == "click" then
		local id = string.match(key, "^gate:(.+)%-approve$") or string.match(key, "^gate%-(.+)%-approve$")
		if id and id ~= "" then
			return triple("gate:" .. id, "resolve", "approve")
		end
		id = string.match(key, "^gate:(.+)%-reject$") or string.match(key, "^gate%-(.+)%-reject$")
		if id and id ~= "" then
			return triple("gate:" .. id, "resolve", "reject")
		end

		local tab = string.match(key, "^tab%-([a-z]+)$")
		if tab and VALID_TABS[tab] then
			return triple("tab", "change", tab)
		end

		id = string.match(key, "^task%-row%-(.+)$") or string.match(key, "^task:(.+)$")
		if id and id ~= "" then
			return triple("task:" .. id, "select", id)
		end

		id = string.match(key, "^evidence%-open%-(.+)$")
		if id and id ~= "" then
			return triple("evidence:" .. id, "open_report", id)
		end

		if key == "workstation-refresh" or key == "refresh" or key == "ov-empty-retry" or key == "att-empty-retry" then
			return triple("workstation-refresh", "refresh", "")
		end
		if key == "ov-new-task-btn" or key == "ov-empty-cta" then
			return triple("tab", "change", "launch")
		end
		if key == "dt-back-btn" or key == "dt-empty-go" then
			return triple("tab", "change", "overview")
		end
	end

	if string.match(key, "^gate:[^\n]+$") and (name == "resolve" or name == "note") then
		return triple(key, name, tostring(value or ""))
	end
	if string.match(key, "^task:.+$") and name == "select" then
		return triple(key, "select", tostring(value or string.match(key, "^task:(.+)$")))
	end
	if string.match(key, "^evidence:.+$") and name == "open_report" then
		return triple(key, "open_report", tostring(value or string.match(key, "^evidence:(.+)$")))
	end

	if key == "overview-filter" and name == "input" then
		return triple("overview-filter", "input", tostring(value or ""))
	end
	local noteGateId = string.match(key, "^gate%-note%-(.+)$")
	if noteGateId and noteGateId ~= "" and name == "input" then
		return triple("gate:" .. noteGateId, "note", tostring(value or ""))
	end

	return nil
end

function M.decodeIntent(key, evName, value)
	if type(key) ~= "string" or key == "" then
		return nil
	end
	local name = tostring(evName or "")
	local v = if value ~= nil then tostring(value) else ""

	if key == "tab" and name == "change" and v ~= "" then
		if VALID_TABS[v] then
			return { kind = "select_tab", tab = v }
		end
		return nil
	end

	if key == "overview-filter" and name == "input" then
		return { kind = "set_filter", value = v }
	end

	local taskId = string.match(key, "^task:(.+)$")
	if taskId and name == "select" then
		return { kind = "select_task", taskId = taskId }
	end

	local gateId = string.match(key, "^gate:(.+)$")
	if gateId and gateId ~= "" then
		if name == "resolve" and v ~= "" then
			return { kind = "resolve_gate", gateId = gateId, choice = v }
		end
		if name == "note" then
			return { kind = "set_gate_note", gateId = gateId, note = v }
		end
	end

	local evidenceId = string.match(key, "^evidence:(.+)$")
	if evidenceId and name == "open_report" then
		return { kind = "open_evidence_report", evidenceId = evidenceId }
	end

	if key == "launch-goal" and name == "input" then
		return { kind = "launch_field", field = "goal", value = v }
	end
	if key == "launch-cwd" and name == "input" then
		return { kind = "launch_field", field = "cwd", value = v }
	end
	if key == "launch-driver" and name == "input" then
		return { kind = "launch_field", field = "driverKind", value = v }
	end
	local drvOpt = string.match(key, "^launch%-driver%-opt:(.+)$")
	if drvOpt and drvOpt ~= "" and name == "click" then
		return { kind = "launch_choice", field = "driverKind", value = drvOpt }
	end
	if key == "launch-verify" and name == "input" then
		return { kind = "launch_field", field = "verifyText", value = v }
	end
	local modeVal = string.match(key, "^launch%-mode:(.+)$")
	if modeVal and name == "click" and (modeVal == "autonomy" or modeVal == "workflow" or modeVal == "session") then
		return { kind = "launch_choice", field = "mode", value = modeVal }
	end
	local isoVal = string.match(key, "^launch%-iso:(.+)$")
	if isoVal and name == "click" and (isoVal == "auto" or isoVal == "worktree" or isoVal == "pool" or isoVal == "in-place") then
		return { kind = "launch_choice", field = "isolationMode", value = isoVal }
	end
	local autoVal = string.match(key, "^launch%-auto:(A[0-4])$")
	if autoVal and name == "click" then
		return { kind = "launch_choice", field = "autonomyProfile", value = autoVal }
	end
	if key == "launch-submit" and name == "click" then
		return { kind = "launch_submit" }
	end
	if key == "launch-clear" and name == "click" then
		return { kind = "launch_reset" }
	end
	local chatTaskId = string.match(key, "^task%-chat:(.+)$")
	if chatTaskId and name == "click" then
		return { kind = "open_chat", taskId = chatTaskId }
	end
	local detailTaskId = string.match(key, "^launch%-detail:(.+)$")
	if detailTaskId and name == "click" then
		return { kind = "select_task", taskId = detailTaskId }
	end

	local openEvId = string.match(key, "^evidence%-open%-(.+)$")
	if openEvId and name == "click" then
		return { kind = "open_evidence_report", evidenceId = openEvId }
	end
	local sbTaskId = string.match(key, "^sb%-task%-(.+)$")
	if sbTaskId and name == "click" then
		return { kind = "select_task", taskId = sbTaskId }
	end
	if name == "click" then
		if key == "ov-new-task-btn" or key == "ov-empty-cta" then
			return { kind = "select_tab", tab = "launch" }
		end
		if key == "dt-back-btn" or key == "dt-empty-go" then
			return { kind = "select_tab", tab = "overview" }
		end
		local rawRowId = string.match(key, "^task%-row%-(.+)$")
		if rawRowId and rawRowId ~= "" then
			return { kind = "select_task", taskId = rawRowId }
		end
		local rawApproveId = string.match(key, "^gate:(.+)%-approve$") or string.match(key, "^gate%-(.+)%-approve$")
		if rawApproveId and rawApproveId ~= "" then
			return { kind = "resolve_gate", gateId = rawApproveId, choice = "approve" }
		end
		local rawRejectId = string.match(key, "^gate:(.+)%-reject$") or string.match(key, "^gate%-(.+)%-reject$")
		if rawRejectId and rawRejectId ~= "" then
			return { kind = "resolve_gate", gateId = rawRejectId, choice = "reject" }
		end
	end
	local rawNoteGateId = string.match(key, "^gate%-note%-(.+)$")
	if rawNoteGateId and rawNoteGateId ~= "" and name == "input" then
		return { kind = "set_gate_note", gateId = rawNoteGateId, note = v }
	end

	local winAct, idPart, subPart = string.match(key, "^winact:([a-z_]+):([^:]*):?([^:]*)$")
	if winAct and name == "click" then
		local p = {}
		if idPart ~= "" then p.idPart = idPart end
		if subPart and subPart ~= "" then p.subPart = subPart end
		return { kind = "route_action", action = winAct, rawParams = p }
	end
	if key == "steer-text" and name == "input" then
		return { kind = "steer_field", value = v }
	end
	local steerM = string.match(key, "^steer%-mode:([a-z]+)$")
	if steerM and name == "click" and (steerM == "auto" or steerM == "steer" or steerM == "interrupt") then
		return { kind = "steer_mode", mode = steerM }
	end
	if key == "steer-send" and name == "click" then
		return { kind = "steer_send" }
	end
	if key == "pool-refresh" and name == "click" then
		return { kind = "refresh_resources" }
	end
	if key == "detail-refresh-ledger" and name == "click" then
		return { kind = "refresh_ledger" }
	end
	if key == "evidence-refresh" and name == "click" then
		return { kind = "refresh_evidence" }
	end
	if key == "att-go-new" and name == "click" then
		return { kind = "select_tab", tab = "launch" }
	end

	if (key == "ov-empty-retry" or key == "att-empty-retry" or key == "workstation-refresh") and name == "click" then
		return { kind = "refresh" }
	end
	if name == "refresh" then
		return { kind = "refresh" }
	end

	return nil
end

function M.hasCapability(stateOrModel, capabilityId): boolean
	if type(capabilityId) ~= "string" or capabilityId == "" then
		return true
	end
	if type(stateOrModel) ~= "table" then
		return true
	end
	if stateOrModel.offline == true or stateOrModel.bridgeConnected == false then
		return true
	end
	if stateOrModel.capabilitiesLoaded ~= true then
		return true
	end
	local caps = stateOrModel.capabilities
	if type(caps) ~= "table" then
		return false
	end
	if caps[capabilityId] == true then
		return true
	end
	for _, cap in caps do
		if type(cap) == "string" and cap == capabilityId then
			return true
		elseif type(cap) == "table" and tostring(cap.id or "") == capabilityId then
			return true
		end
	end
	return false
end

function M.supportsMethod(stateOrModel, methodName): boolean
	if type(methodName) ~= "string" or methodName == "" then
		return true
	end
	if type(stateOrModel) ~= "table" then
		return true
	end
	if stateOrModel.offline == true or stateOrModel.bridgeConnected == false then
		return true
	end
	if stateOrModel.capabilitiesLoaded ~= true then
		return true
	end
	local caps = stateOrModel.capabilities
	if type(caps) ~= "table" then
		return false
	end
	for _, cap in caps do
		if type(cap) == "table" and type(cap.methods) == "table" then
			for _, mName in cap.methods do
				if tostring(mName) == methodName then
					return true
				end
			end
		end
	end
	return false
end

function M.resolveDrivers(stateOrModel): { { [string]: any } }
	local source = nil
	if type(stateOrModel) == "table" then
		if type(stateOrModel.availableDrivers) == "table" and #stateOrModel.availableDrivers > 0 then
			source = stateOrModel.availableDrivers
		elseif type(stateOrModel.capabilityManifest) == "table"
			and type(stateOrModel.capabilityManifest.drivers) == "table"
			and #stateOrModel.capabilityManifest.drivers > 0
		then
			source = stateOrModel.capabilityManifest.drivers
		end
	end
	local list = source or M.DEFAULT_DRIVERS
	local out = {}
	local seen = {}
	for _, item in list do
		if type(item) == "table" then
			local id = item.id or item.kind
			if id ~= nil and tostring(id) ~= "" then
				local idStr = tostring(id)
				if not seen[idStr] then
					seen[idStr] = true
					local copy = shallowCopy(item)
					copy.id = idStr
					if type(copy.label) ~= "string" or copy.label == "" then
						copy.label = idStr
					end
					if type(copy.aliases) ~= "table" then
						copy.aliases = {}
					end
					if type(copy.capabilities) ~= "table" then
						copy.capabilities = {}
					end
					copy.available = copy.available == true
					copy.supportsCustomCommand = copy.supportsCustomCommand == true
					table.insert(out, copy)
				end
			end
		end
	end
	if #out == 0 then
		for _, item in M.DEFAULT_DRIVERS do
			table.insert(out, shallowCopy(item))
		end
	end
	return out
end

function M.findDriver(stateOrModel, driverIdOrAlias): { [string]: any }?
	if type(driverIdOrAlias) ~= "string" or driverIdOrAlias == "" then
		return nil
	end
	local drivers = M.resolveDrivers(stateOrModel)
	for _, drv in drivers do
		if drv.id == driverIdOrAlias then
			return drv
		end
		if type(drv.aliases) == "table" then
			for _, alias in drv.aliases do
				if tostring(alias) == driverIdOrAlias then
					return drv
				end
			end
		end
	end
	-- Match custom command prefixes like "acp:<cmd>"
	local prefix = string.match(driverIdOrAlias, "^([^:]+):.+$")
	if prefix and prefix ~= "" then
		for _, drv in drivers do
			if drv.supportsCustomCommand == true and drv.id == prefix then
				return drv
			end
		end
	end
	return nil
end

function M.isTabEnabled(stateOrModel, tabId): boolean
	if type(tabId) ~= "string" or not VALID_TABS[tabId] then
		return false
	end
	local reqCap = TAB_CAPABILITIES[tabId]
	if reqCap == nil then
		return true
	end
	return M.hasCapability(stateOrModel, reqCap)
end

M.tabs = { "overview", "detail", "gates", "evidence" }

return M
