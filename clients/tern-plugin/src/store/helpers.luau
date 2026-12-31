--!nonstrict
-- Shared helpers, model field copy utilities, and RPC payload builders for host-store slices.

local M = {}

M.MODEL_FIELDS = {
	"activeTab",
	"selectedTab",
	"selectedTaskId",
	"selectedGateId",
	"lastSeq",
	"viewMode",
	"snapshotVersion",
	"tasks",
	"gates",
	"evidence",
	"failures",
	"plan",
	"timeline",
	"cost",
	"treeHash",
	"treeHashStatus",
	"mobile",
	"filter",
	"offline",
	"bridgeConnected",
	"pendingGateIds",
	"gateNotes",
	"loading",
	"lastError",
	"launchForm",
	"launchResult",
	"launchBusy",
	"taskActivity",
	"missionLedger",
	"attentionItems",
	"overviewMissions",
	"resourcesData",
	"steerDraft",
	"steerMode",
	"steerNotice",
	"capabilities",
	"availableDrivers",
	"capabilitiesLoaded",
	"capabilityManifest",
	"capabilitiesError",
}

function M.shallowCopy(t)
	local out = {}
	if type(t) == "table" then
		for k, v in t do
			out[k] = v
		end
	end
	return out
end

function M.copyModelFields(target, source)
	for _, k in M.MODEL_FIELDS do
		if source[k] ~= nil then
			target[k] = source[k]
		end
	end
end

function M.asArray(v)
	if type(v) ~= "table" then
		return {}
	end
	if #v > 0 or next(v) == nil then
		return v
	end
	local out = {}
	for _, item in v do
		table.insert(out, item)
	end
	return out
end

function M.channelForScope(taskId, threadId)
	if taskId ~= nil and tostring(taskId) ~= "" then
		return "mission:task=" .. tostring(taskId)
	end
	if threadId ~= nil and tostring(threadId) ~= "" then
		return "mission:thread=" .. tostring(threadId)
	end
	return "mission"
end

function M.isDisconnectError(err): boolean
	if type(err) ~= "table" then
		return false
	end
	local code = err.code
	return code == "BRIDGE_UNAVAILABLE"
		or code == "BRIDGE_EXIT"
		or code == "TIMEOUT"
		or code == "BRIDGE_DISCONNECTED"
end

function M.buildRpcForIntent(intent, sequence, nowMs)
	if intent.kind == "resolve_gate" then
		local req = {
			gateId = tostring(intent.gateId),
			choice = tostring(intent.choice),
			idempotencyKey = "workstation-gate-" .. tostring(intent.gateId) .. "-" .. tostring(sequence) .. "-" .. tostring(math.floor(nowMs or 0)),
		}
		if type(intent.note) == "string" and intent.note ~= "" then
			req.note = string.sub(intent.note, 1, 4096)
		end
		if type(intent.expectedRevision) == "number" and intent.expectedRevision >= 0 then
			req.expectedRevision = math.floor(intent.expectedRevision)
		end
		if type(intent.actionDigest) == "string" and #intent.actionDigest >= 8 then
			req.actionDigest = intent.actionDigest
		end
		return "gate.resolve", req
	end
	if intent.kind == "pause_run" and intent.runId ~= nil then
		return "run.cancel", { runId = tostring(intent.runId), reason = "Paused from Mission Control" }
	end
	if intent.kind == "cancel_task" and intent.taskId ~= nil then
		return "task.cancel", { taskId = tostring(intent.taskId), reason = "Cancelled from Mission Control" }
	end
	if intent.kind == "start_task" and type(intent.params) == "table" then
		return "task.create", intent.params
	end
	return nil, nil
end

function M.mergeActionDigestGates(state, newGates)
	if type(newGates) ~= "table" then
		return
	end
	local byId = {}
	local merged = {}
	for _, g in state.gates or {} do
		if type(g) == "table" then
			local id = tostring(g.id or g.gateId or "")
			if id ~= "" then
				byId[id] = true
				local copy = M.shallowCopy(g)
				for _, ng in newGates do
					if type(ng) == "table" and tostring(ng.id or ng.gateId or "") == id and type(ng.actionDigest) == "string" then
						copy.actionDigest = ng.actionDigest
					end
				end
				table.insert(merged, copy)
			else
				table.insert(merged, g)
			end
		end
	end
	for _, ng in newGates do
		if type(ng) == "table" then
			local id = tostring(ng.id or ng.gateId or "")
			if id ~= "" and not byId[id] then
				table.insert(merged, ng)
			end
		end
	end
	state.gates = merged
end

return M
