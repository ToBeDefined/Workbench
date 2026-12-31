--!nonstrict
-- Channel, bridge transport, snapshot, and push-event store slice.
-- Manages reference-counted bridge subscriptions, reconnect afterSeq replay, and live push delivery.

local helpers = require("./helpers")

local M = {}

function M.create(ctx)
	local store = ctx.store
	local slice = {}

	function slice.bridgeRequest(method, params, cb)
		local b = store.bridge
		if not b or type(b.request) ~= "function" then
			if cb then
				pcall(cb, nil, { message = "bridge is not connected to Core", code = "BRIDGE_UNAVAILABLE" })
			end
			return false
		end
		local ok, err = pcall(function()
			b:request(method, params or {}, cb, ctx.requestTimeoutMs)
		end)
		if not ok then
			if cb then
				pcall(cb, nil, { message = tostring(err), code = "BRIDGE_CALL_FAILED" })
			end
			return false
		end
		return true
	end

	local function sendBridgeSubscribe(channel)
		local spec = store.channelParams[channel] or {}
		local innerParams = helpers.shallowCopy(spec.params or {})
		store.channelSubscribed[channel] = true
		slice.bridgeRequest("bridge.subscribe", {
			channel = channel,
			method = spec.method or "events.subscribe",
			params = innerParams,
			snapshotMethod = spec.snapshotMethod or "task.list",
			snapshotParams = spec.snapshotParams or { limit = 50 },
		}, function(_r, err)
			if err then
				store.channelSubscribed[channel] = nil
			end
		end)
	end

	local function ensureChannel(channel, coreParams, taskFilter)
		if coreParams ~= nil then
			store.channelParams[channel] = coreParams
		elseif store.channelParams[channel] == nil then
			store.channelParams[channel] = {}
		end
		if taskFilter ~= nil then
			store.channelFilter[channel] = taskFilter
		elseif store.channelFilter[channel] == nil then
			store.channelFilter[channel] = {}
		end
		if store.channelSubscribed[channel] then
			return
		end
		sendBridgeSubscribe(channel)
	end

	function slice.releaseChannel(channel)
		local count = math.max(0, (store.channelRefs[channel] or 0) - 1)
		if count == 0 then
			store.channelRefs[channel] = nil
			store.channelFilter[channel] = nil
			if store.channelSubscribed[channel] then
				store.channelSubscribed[channel] = nil
				slice.bridgeRequest("bridge.unsubscribe", { channel = channel }, nil)
			end
		else
			store.channelRefs[channel] = count
		end
	end

	function slice.subscribeInstanceToChannel(inst, channel, coreParams, taskFilter)
		if inst.channels[channel] then
			return false
		end
		inst.channels[channel] = true
		store.channelRefs[channel] = (store.channelRefs[channel] or 0) + 1
		ensureChannel(channel, coreParams, taskFilter)
		return true
	end

	function slice.initScopeChannels(inst, state, saved)
		local lastSeq = tonumber(state.lastSeq) or tonumber(type(saved) == "table" and saved.lastSeq) or 0
		state.lastSeq = lastSeq
		local selectedTaskId = state.selectedTaskId
		local scopeChannel = helpers.channelForScope(selectedTaskId, state.threadId)
		local baseParams = { afterSeq = lastSeq }
		slice.subscribeInstanceToChannel(inst, scopeChannel, {
			method = "events.subscribe",
			params = helpers.shallowCopy(baseParams),
			snapshotMethod = "task.list",
			snapshotParams = { limit = 50 },
		}, { taskId = selectedTaskId })
		if scopeChannel ~= "mission" then
			slice.subscribeInstanceToChannel(inst, "mission", {
				method = "events.subscribe",
				params = { afterSeq = lastSeq },
				snapshotMethod = "task.list",
				snapshotParams = { limit = 50 },
			}, {})
		end
	end

	function slice.requestSnapshot(state, cb)
		local inst = store.byState[state]
		if (inst and inst.closed) or store.closed then
			return
		end
		slice.bridgeRequest(ctx.snapshotMethod or "task.list", ctx.snapshotParams or { limit = 50 }, function(result, err)
			if (inst and inst.closed) or store.closed then
				return
			end
			if err or result == nil then
				if err and err.message then
					state.lastError = tostring(err.message)
				end
				if store.bridgeConnected == false or helpers.isDisconnectError(err) then
					store.bridgeConnected = false
					state.offline = true
					state.bridgeConnected = false
					state.loading = false
				end
				if inst then
					ctx.scheduleRender(inst)
				end
				if cb then
					pcall(cb, false, err)
				end
				return
			end

			local snapPayload = type(result.snapshot) == "table" and result.snapshot or result
			if type(ctx.applyEventFn) == "function" then
				local cur = helpers.shallowCopy(state)
				local nextVm = ctx.applyEventFn(cur, {
					type = "server_snapshot",
					snapshot = {
						version = tonumber(snapPayload.version or snapPayload.seq) or (tonumber(cur.snapshotVersion) or 0) + 1,
						tasks = snapPayload.tasks or state.tasks,
						gates = snapPayload.gates or state.gates,
						bridgeConnected = true,
						offline = false,
					},
				})
				if type(nextVm) == "table" then
					helpers.copyModelFields(state, nextVm)
				end
			elseif type(snapPayload.tasks) == "table" then
				state.tasks = helpers.asArray(snapPayload.tasks)
			end
			if type(snapPayload.gates) == "table" then
				state.gates = helpers.asArray(snapPayload.gates)
			end
			if type(snapPayload.plan) == "table" then
				state.plan = snapPayload.plan
			end
			if type(snapPayload.cost) == "table" then
				state.cost = snapPayload.cost
			end
			store.bridgeConnected = true
			state.offline = false
			state.bridgeConnected = true
			state.lastError = nil
			state.loading = false
			if inst then
				ctx.scheduleRender(inst)
			end
			if cb then
				pcall(cb, true, result)
			end
		end)
	end

	function slice.setBridgeConnected(connected, info)
		local wasConnected = store.bridgeConnected
		store.bridgeConnected = connected == true
		local infoErr = if type(info) == "table" and (info.error ~= nil or info.message ~= nil) then tostring(info.error or info.message) else nil
		for _, inst in store.instances do
			if not inst.closed then
				inst.state.bridgeConnected = store.bridgeConnected
				inst.state.offline = not store.bridgeConnected
				if connected then
					inst.state.lastError = nil
				else
					inst.state.loading = false
					if infoErr ~= nil and infoErr ~= "" then
						inst.state.lastError = infoErr
					end
				end
				ctx.scheduleRender(inst)
			end
		end
		if connected and not wasConnected and not store.closed then
			for channel, _ in store.channelRefs do
				local spec = store.channelParams[channel] or {}
				local innerParams = helpers.shallowCopy(spec.params or {})
				local maxSeq = 0
				for _, inst in store.instances do
					if inst.channels[channel] and (tonumber(inst.state.lastSeq) or 0) > maxSeq then
						maxSeq = tonumber(inst.state.lastSeq) or 0
					end
				end
				if spec.method == "events.subscribe" or innerParams.afterSeq ~= nil then
					innerParams.afterSeq = maxSeq
				end
				store.channelParams[channel] = helpers.shallowCopy(spec)
				store.channelParams[channel].params = innerParams
				sendBridgeSubscribe(channel)
			end
			for _, inst in store.instances do
				if not inst.closed then
					slice.requestSnapshot(inst.state, nil)
					if ctx.onReconnectRefresh then
						ctx.onReconnectRefresh(inst.state, inst)
					end
				end
			end
		end
	end

	function slice.handlePush(channel, data)
		if type(data) ~= "table" or store.closed then
			return
		end

		if data.kind == "status" and (data.state == "disconnected" or data.state == "connected" or data.state == "reconnected") then
			slice.setBridgeConnected(data.state ~= "disconnected", data)
			return
		end

		for _, inst in store.instances do
			if not inst.closed and inst.channels[channel] then
				if data.kind == "snapshot" then
					store.bridgeConnected = true
					inst.state.loading = false
					inst.state.offline = false
					inst.state.bridgeConnected = true
					local snap = data.snapshot
					if type(snap) == "table" and type(ctx.applyEventFn) == "function" then
						local cur = helpers.shallowCopy(inst.state)
						local nextVm = ctx.applyEventFn(cur, {
							type = "server_snapshot",
							snapshot = {
								version = tonumber(snap.version or snap.seq) or (tonumber(cur.snapshotVersion) or 0) + 1,
								tasks = snap.tasks or cur.tasks,
								gates = snap.gates or cur.gates,
								plan = snap.plan,
								timeline = snap.timeline,
								evidence = snap.evidence,
								cost = snap.cost,
								mobile = snap.mobile,
							},
						})
						if type(nextVm) == "table" then
							helpers.copyModelFields(inst.state, nextVm)
						end
					elseif type(snap) == "table" and type(snap.tasks) == "table" then
						inst.state.tasks = helpers.asArray(snap.tasks)
					end
					if type(data.afterSeq) == "number" and data.afterSeq > (tonumber(inst.state.lastSeq) or 0) then
						inst.state.lastSeq = data.afterSeq
					end
					ctx.scheduleRender(inst)
				elseif data.kind == "subscription_error" or data.kind == "truncated" then
					if data.kind == "subscription_error" then
						inst.state.lastError = tostring(type(data.error) == "table" and data.error.message or data.error or "subscription error")
					end
					ctx.scheduleRender(inst)
				else
					local filter = store.channelFilter[channel]
					local evTaskId = data.taskId or (type(data.payload) == "table" and data.payload.taskId) or nil
					local matchFilter = true
					if filter and filter.taskId ~= nil and evTaskId ~= nil and tostring(filter.taskId) ~= tostring(evTaskId) then
						matchFilter = false
					end
					if matchFilter then
						local action = helpers.shallowCopy(data)
						if type(data.payload) == "table" then
							for k, v in data.payload do
								if action[k] == nil then
									action[k] = v
								end
							end
						end
						action.type = tostring(data.type or data.kind or data.eventType or "event")
						ctx.applyReducerToState(inst.state, action)
						if type(data.seq) == "number" and data.seq > (tonumber(inst.state.lastSeq) or 0) then
							inst.state.lastSeq = data.seq
						end
						store.bridgeConnected = true
						inst.state.offline = false
						inst.state.bridgeConnected = true
						ctx.scheduleRender(inst)
					end
				end
			end
		end
	end

	return slice
end

return M
