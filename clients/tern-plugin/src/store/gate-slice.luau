--!nonstrict
-- Gate & checkpoint approval store slice.
-- Handles gate notes, permission option mapping, optimistic resolution, and rollback on RPC error.

local helpers = require("./helpers")

local M = {}

local function optionIdOf(c)
	if type(c) == "table" then
		local v = c.id or c.optionId or c.value
		return v ~= nil and tostring(v) or nil
	end
	if type(c) == "string" then
		return c
	end
	return nil
end

local function isRejectOpt(id): boolean
	local l = tostring(id or ""):lower()
	return string.find(l, "reject", 1, true) ~= nil or string.find(l, "deny", 1, true) ~= nil
end

function M.resolveChoiceForGate(gate, rawChoice): string
	local choiceStr = tostring(rawChoice or "")
	if type(gate) ~= "table" then
		return choiceStr
	end
	local choices = type(gate.choices) == "table" and gate.choices or {}
	for _, c in choices do
		local cid = optionIdOf(c)
		if cid ~= nil and cid == choiceStr then
			return cid
		end
	end
	if choiceStr == "approve" or choiceStr == "reject" then
		local picked = nil
		for _, c in choices do
			local cid = optionIdOf(c)
			if cid ~= nil then
				local rej = isRejectOpt(cid)
				if (choiceStr == "reject" and rej) or (choiceStr == "approve" and not rej) then
					picked = cid
					break
				end
			end
		end
		if picked ~= nil then
			return picked
		elseif choiceStr == "approve" and type(gate.recommended) == "string" and gate.recommended ~= "" then
			return gate.recommended
		elseif choiceStr == "reject" then
			return "reject_once"
		end
	end
	return choiceStr
end

function M.create(ctx)
	local store = ctx.store
	local slice = {}

	function slice.handleIntent(state, inst, intent): boolean
		if intent.kind == "set_gate_note" then
			local notes = helpers.shallowCopy(state.gateNotes)
			notes[intent.gateId] = intent.note
			state.gateNotes = notes
			ctx.scheduleRender(inst)
			return true
		end

		if intent.kind == "resolve_gate" then
			store.rpcSeq = store.rpcSeq + 1
			local expectedRev = nil
			for _, g in state.gates or {} do
				if type(g) == "table" and tostring(g.id or g.gateId) == tostring(intent.gateId) then
					if type(g.revision) == "number" then
						expectedRev = g.revision
					end
					if type(g.actionDigest) == "string" and #g.actionDigest >= 8 then
						intent.actionDigest = g.actionDigest
					end
					intent.choice = M.resolveChoiceForGate(g, intent.choice)
					break
				end
			end
			local note = type(state.gateNotes) == "table" and state.gateNotes[intent.gateId] or nil
			if expectedRev ~= nil then
				intent.expectedRevision = expectedRev
			end
			if note ~= nil then
				intent.note = note
			end

			ctx.applyReducerToState(state, {
				type = "gate_resolved_locally",
				gateId = intent.gateId,
				choice = intent.choice,
			})
			ctx.renderNow(inst)

			local method, params = helpers.buildRpcForIntent(intent, store.rpcSeq, ctx.nowFn())
			if not method then
				return true
			end
			ctx.bridgeRequest(method, params, function(result, err)
				if inst.closed or store.closed then
					return
				end
				local pending = helpers.shallowCopy(state.pendingGateIds)
				pending[tostring(intent.gateId)] = nil
				state.pendingGateIds = pending

				if err then
					for _, g in state.gates or {} do
						if type(g) == "table" and tostring(g.id) == tostring(intent.gateId) then
							g.pending = false
						end
					end
					state.lastError = tostring(err.message or "gate resolve failed")
					if helpers.isDisconnectError(err) then
						store.bridgeConnected = false
						state.offline = true
						state.bridgeConnected = false
					end
					ctx.safeToast(inst, "error", "Gate resolve failed", state.lastError)
					ctx.scheduleRender(inst)
					return
				end

				for _, g in state.gates or {} do
					if type(g) == "table" and tostring(g.id) == tostring(intent.gateId) then
						g.pending = false
						if type(result) == "table" and result.status then
							g.status = result.status
						end
					end
				end
				state.lastError = nil
				ctx.scheduleRender(inst)
				store:requestSnapshot(state, nil)
			end)
			return true
		end

		return false
	end

	return slice
end

return M
