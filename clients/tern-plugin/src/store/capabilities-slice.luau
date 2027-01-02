--!nonstrict
-- Capability and driver discovery slice for the Mission Control host store.
-- Queries `system.capabilities` (with graceful fallback to `driver.list` on older daemons)
-- and propagates normalized capability/driver state across all active block instances.

local helpers = require("./helpers")

local M = {}

local function normalizeStringList(raw): { string }
	local out = {}
	if type(raw) ~= "table" then
		return out
	end
	for _, item in raw do
		if item ~= nil and tostring(item) ~= "" then
			table.insert(out, tostring(item))
		end
	end
	return out
end

function M.normalizeDriver(raw): { [string]: any }?
	if type(raw) ~= "table" then
		return nil
	end
	local id = raw.id or raw.kind
	if id == nil or tostring(id) == "" then
		return nil
	end
	local idStr = tostring(id)
	local label = if type(raw.label) == "string" and raw.label ~= "" then raw.label else idStr
	local aliases = normalizeStringList(raw.aliases)
	if raw.kind ~= nil and tostring(raw.kind) ~= "" and tostring(raw.kind) ~= idStr then
		local seenKind = false
		for _, a in aliases do
			if a == tostring(raw.kind) then
				seenKind = true
				break
			end
		end
		if not seenKind then
			table.insert(aliases, tostring(raw.kind))
		end
	end
	local out: { [string]: any } = {
		id = idStr,
		label = label,
		aliases = aliases,
		available = raw.available == true,
		capabilities = normalizeStringList(raw.capabilities),
		supportsCustomCommand = raw.supportsCustomCommand == true,
	}
	if type(raw.binaryPath) == "string" and raw.binaryPath ~= "" then
		out.binaryPath = raw.binaryPath
	end
	return out
end

function M.normalizeCapability(raw): { [string]: any }?
	if type(raw) == "string" and raw ~= "" then
		return {
			id = raw,
			name = raw,
			description = "",
			methods = {},
			requiredScopes = {},
		}
	end
	if type(raw) ~= "table" then
		return nil
	end
	if raw.id == nil or tostring(raw.id) == "" then
		return nil
	end
	local idStr = tostring(raw.id)
	return {
		id = idStr,
		name = if type(raw.name) == "string" and raw.name ~= "" then raw.name else idStr,
		description = if type(raw.description) == "string" then raw.description else "",
		methods = normalizeStringList(raw.methods),
		requiredScopes = normalizeStringList(raw.requiredScopes),
	}
end

function M.parseDriverList(raw): { { [string]: any } }
	local src = raw
	if type(raw) == "table" and type(raw.drivers) == "table" then
		src = raw.drivers
	end
	if type(src) ~= "table" then
		return {}
	end
	local out = {}
	local seen = {}
	for _, item in src do
		local drv = M.normalizeDriver(item)
		if drv ~= nil and not seen[drv.id] then
			seen[drv.id] = true
			table.insert(out, drv)
		end
	end
	return out
end

function M.parseCapabilityManifest(raw): { [string]: any }?
	if type(raw) ~= "table" then
		return nil
	end
	local hasCaps = type(raw.capabilities) == "table"
	local hasDrivers = type(raw.drivers) == "table"
	if not hasCaps and not hasDrivers then
		return nil
	end

	local capabilities = {}
	local seenCaps = {}
	if hasCaps then
		for _, item in raw.capabilities do
			local cap = M.normalizeCapability(item)
			if cap ~= nil and not seenCaps[cap.id] then
				seenCaps[cap.id] = true
				table.insert(capabilities, cap)
			end
		end
	end

	local drivers = if hasDrivers then M.parseDriverList(raw.drivers) else {}

	return {
		schemaVersion = tonumber(raw.schemaVersion) or 1,
		engine = if type(raw.engine) == "string" then raw.engine else "",
		serverVersion = if type(raw.serverVersion) == "string" then raw.serverVersion else "",
		protocolVersion = tonumber(raw.protocolVersion) or 1,
		capabilities = capabilities,
		drivers = drivers,
		hasCapabilitiesField = hasCaps,
	}
end

function M.isUnsupportedMethodError(err): boolean
	if type(err) ~= "table" then
		return false
	end
	local code = string.upper(tostring(err.code or err.domainCode or ""))
	if code == "METHOD_NOT_FOUND" or code == "UNIMPLEMENTED" or code == "NOT_IMPLEMENTED" then
		return true
	end
	local reason = string.lower(tostring(err.reason or ""))
	if reason == "method_not_found" then
		return true
	end
	local msg = string.lower(tostring(err.message or ""))
	return string.find(msg, "unknown method", 1, true) ~= nil
		or string.find(msg, "method_not_found", 1, true) ~= nil
		or string.find(msg, "method not found", 1, true) ~= nil
end

function M.pickPreferredDriverId(drivers): string?
	if type(drivers) ~= "table" or #drivers == 0 then
		return nil
	end
	for _, drv in drivers do
		if type(drv) == "table" and drv.available == true and type(drv.id) == "string" and drv.id ~= "" then
			return drv.id
		end
	end
	local first = drivers[1]
	if type(first) == "table" and type(first.id) == "string" and first.id ~= "" then
		return first.id
	end
	return nil
end

function M.create(ctx)
	local store = ctx.store
	local slice = {}
	local fetchStateByPane: { [any]: { lastFetchAt: number, inFlight: boolean } } = {}

	local function resolvePaneKey(state, inst): any
		local targetInst = inst or (type(store.byState) == "table" and store.byState[state] or nil)
		if type(targetInst) == "table" and targetInst.key ~= nil then
			return targetInst.key
		end
		if state ~= nil then
			return state
		end
		return "__default__"
	end

	local function getFetchState(paneKey): { lastFetchAt: number, inFlight: boolean }
		local entry = fetchStateByPane[paneKey]
		if entry == nil then
			entry = { lastFetchAt = -100000, inFlight = false }
			fetchStateByPane[paneKey] = entry
		end
		return entry
	end

	function slice.clearInstance(inst)
		if type(inst) ~= "table" then
			return
		end
		if inst.key ~= nil then
			fetchStateByPane[inst.key] = nil
		end
		if inst.state ~= nil then
			fetchStateByPane[inst.state] = nil
		end
	end

	local function ensureLaunchDriver(st, drivers)
		if type(st) ~= "table" or type(st.launchForm) ~= "table" then
			return
		end
		local cur = st.launchForm.driverKind
		if type(cur) == "string" and cur ~= "" then
			return
		end
		local preferred = M.pickPreferredDriverId(drivers)
		if preferred ~= nil then
			st.launchForm.driverKind = preferred
		end
	end

	local function propagateToInstances(state)
		local function writeTo(st)
			if type(st) ~= "table" then
				return
			end
			st.capabilities = store.capabilities
			st.availableDrivers = store.availableDrivers
			st.capabilitiesLoaded = store.capabilitiesLoaded == true
			st.capabilityManifest = store.capabilityManifest
			st.capabilitiesError = store.capabilitiesError
			ensureLaunchDriver(st, store.availableDrivers)
		end

		if state ~= nil then
			writeTo(state)
		end
		for _, target in store.instances do
			if not target.closed then
				writeTo(target.state)
				ctx.scheduleRender(target)
			end
		end
	end

	function slice.syncToState(state)
		if type(state) ~= "table" then
			return
		end
		state.capabilities = store.capabilities or {}
		state.availableDrivers = store.availableDrivers or {}
		state.capabilitiesLoaded = store.capabilitiesLoaded == true
		state.capabilityManifest = store.capabilityManifest
		state.capabilitiesError = store.capabilitiesError
		ensureLaunchDriver(state, state.availableDrivers)
	end

	function slice.applyManifest(state, manifest)
		if type(manifest) ~= "table" then
			return
		end
		store.capabilityManifest = manifest
		store.capabilities = manifest.capabilities or {}
		store.availableDrivers = manifest.drivers or {}
		store.capabilitiesLoaded = manifest.hasCapabilitiesField == true
		store.capabilitiesError = nil
		propagateToInstances(state)
	end

	function slice.applyDriversOnly(state, drivers)
		store.availableDrivers = drivers or {}
		store.capabilitiesLoaded = false
		store.capabilitiesError = nil
		propagateToInstances(state)
	end

	local function fallbackFetchDrivers(state)
		ctx.bridgeRequest("driver.list", {}, function(res, err)
			if store.closed then
				return
			end
			if err == nil and res ~= nil then
				local drivers = M.parseDriverList(res)
				if #drivers > 0 then
					slice.applyDriversOnly(state, drivers)
					return
				end
			end
			-- Older daemon without driver.list too: keep graceful fallback cleanly.
			store.capabilitiesLoaded = false
			store.capabilitiesError = nil
			propagateToInstances(state)
		end)
	end

	function slice.refreshCapabilities(state, inst, force)
		if store.closed then
			return
		end
		local paneKey = resolvePaneKey(state, inst)
		local fetchState = getFetchState(paneKey)
		if fetchState.inFlight then
			return
		end
		local now = ctx.nowFn()
		if not force and (now - fetchState.lastFetchAt < 1500) then
			return
		end
		fetchState.lastFetchAt = now
		fetchState.inFlight = true
		ctx.bridgeRequest("system.capabilities", {}, function(res, err)
			fetchState.inFlight = false
			if store.closed then
				return
			end
			if err ~= nil then
				if M.isUnsupportedMethodError(err) then
					-- Older daemon does not implement system.capabilities; degrade gracefully.
					fallbackFetchDrivers(state)
					return
				end
				if helpers.isDisconnectError(err) then
					store.capabilitiesLoaded = false
					propagateToInstances(state)
					return
				end
				store.capabilitiesLoaded = false
				store.capabilitiesError = tostring(type(err) == "table" and (err.message or err.code) or err)
				propagateToInstances(state)
				return
			end

			local parsed = M.parseCapabilityManifest(res)
			if parsed == nil then
				-- Non-manifest response (e.g. legacy stub): preserve graceful fallback.
				store.capabilitiesLoaded = false
				return
			end
			slice.applyManifest(state, parsed)
		end)
	end

	return slice
end

return M
