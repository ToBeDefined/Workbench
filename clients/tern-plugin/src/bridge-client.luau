--!nonstrict
-- Host-context NDJSON bridge client. Only host.luau / host modules may require('./src/bridge-client').

export type BridgeCallback = (result: any, err: any) -> ()

export type BridgeOptions = {
	argv: { string }?,
	nodePath: string?,
	bridgePath: string?,
	bridgeBinary: string?,
	socketPath: string?,
	cwd: string?,
	baseBackoffMs: number?,
	maxBackoffMs: number?,
	requestTimeoutMs: number?,
	maxQueue: number?,
	autoStart: boolean?,
	getenv: ((name: string) -> string?)?,
	timer: ((delayMs: number, cb: (cx: WindowCx?) -> ()) -> TimerHandle)?,
	now: (() -> number)?,
	json: { encode: (value: any) -> string, decode: (raw: string) -> any }?,
	log: { debug: (msg: string, ...any) -> () }?,
	process: { spawn: ((argv: { string }, opts: any) -> any)? }?,
	processSpawn: ((argv: { string }, opts: any) -> any)?,
	onPush: ((channel: string, data: any) -> ())?,
	onStatus: ((connected: boolean, info: { [string]: any }?) -> ())?,
}

local DEFAULT_BASE_BACKOFF_MS = 500
local DEFAULT_MAX_BACKOFF_MS = 10_000
local DEFAULT_REQUEST_TIMEOUT_MS = 15_000
local DEFAULT_MAX_QUEUE = 256

local methods = {}
methods.__index = methods

local function resolveGetenv(self: any): (string) -> string?
	if type(self.opts.getenv) == "function" then
		return self.opts.getenv
	end
	return function(name: string): string?
		if tern ~= nil and type(tern.getenv) == "function" then
			return tern.getenv(name)
		end
		return nil
	end
end

local function resolveTimer(self: any): (number, (WindowCx?) -> ()) -> any
	if type(self.opts.timer) == "function" then
		return self.opts.timer
	end
	return tern.timer
end

local function resolveNow(self: any): () -> number
	if type(self.opts.now) == "function" then
		return self.opts.now
	end
	return tern.now
end

local function resolveJson(self: any): { encode: (any) -> string, decode: (string) -> any }
	if type(self.opts.json) == "table" then
		return self.opts.json
	end
	return tern.json
end

local function logDebug(self: any, msg: string)
	if type(self.opts.log) == "table" and type(self.opts.log.debug) == "function" then
		self.opts.log.debug(msg)
	elseif tern ~= nil and tern.log ~= nil and type(tern.log.debug) == "function" then
		tern.log.debug(msg)
	end
end

local function resolveProcessSpawn(self: any): (({ string }, any) -> any)
	if type(self.opts.processSpawn) == "function" then
		return self.opts.processSpawn
	end
	if type(self.opts.process) == "table" and type(self.opts.process.spawn) == "function" then
		return self.opts.process.spawn
	end
	return tern.process.spawn
end

local function notifyStatus(self: any, connected: boolean, info: { [string]: any }?)
	if self.opts.onStatus then
		pcall(self.opts.onStatus, connected, info)
	end
end

local function failAllPending(self: any, errTable: { [string]: any })
	for id, entry in pairs(self.pending) do
		self.pending[id] = nil
		if entry.timer then
			pcall(function()
				entry.timer:cancel()
			end)
		end
		pcall(entry.cb, nil, errTable)
	end
end

local function buildArgv(self: any): { string }
	if self.opts.argv and #self.opts.argv > 0 then
		local copy = {}
		for i, v in self.opts.argv do
			copy[i] = tostring(v)
		end
		return copy
	end
	local getenv = resolveGetenv(self)
	local nodePath = self.opts.nodePath or getenv("WORKSTATION_BRIDGE_NODE") or "node"
	local scriptPath = self.opts.bridgePath or getenv("WORKSTATION_STDIO_BRIDGE_PATH") or "workstation-stdio-bridge"
	local socketPath = self.opts.socketPath or getenv("WORKSTATION_CORE_SOCKET") or ""
	local nativeBin = self.opts.bridgeBinary or getenv("WORKSTATION_STDIO_BRIDGE_BIN")
	if type(nativeBin) == "string" and nativeBin ~= "" then
		return { nativeBin, "--socket", socketPath }
	end
	local slen = #scriptPath
	local isJs = (slen >= 3 and string.sub(scriptPath, slen - 2) == ".js")
		or (slen >= 4 and string.sub(scriptPath, slen - 3) == ".mjs")
		or (slen >= 3 and string.sub(scriptPath, slen - 2) == ".ts")
	if not isJs then
		return { scriptPath, "--socket", socketPath }
	end
	return { nodePath, scriptPath, "--socket", socketPath }
end

local handleLine

local function scheduleRestart(self: any)
	if self.stopped or self.restartTimer then
		return
	end
	self.restartAttempt += 1
	local base = self.opts.baseBackoffMs or DEFAULT_BASE_BACKOFF_MS
	local cap = self.opts.maxBackoffMs or DEFAULT_MAX_BACKOFF_MS
	local delayMs = math.min(cap, base * 2 ^ math.min(self.restartAttempt - 1, 8))
	local timerFn = resolveTimer(self)
	self.restartTimer = timerFn(delayMs, function(_cx: WindowCx?)
		self.restartTimer = nil
		if not self.stopped then
			self:connect()
		end
	end)
end

handleLine = function(self: any, line: string)
	if line == "" then
		return
	end
	local json = resolveJson(self)
	local ok, msg = pcall(json.decode, line)
	if not ok or type(msg) ~= "table" then
		logDebug(self, "bridge-client: ignoring non-JSON stdout line")
		return
	end
	if msg.type == "push" then
		if type(msg.data) == "table" and msg.data.kind == "status" then
			local st = msg.data.state
			if st == "disconnected" then
				self.connected = false
				failAllPending(self, {
					message = tostring(msg.data.error or msg.data.message or "bridge socket disconnected"),
					code = "BRIDGE_DISCONNECTED",
					reasonCode = tostring(msg.data.reason or "bridge_disconnected"),
				})
				notifyStatus(self, false, msg.data)
				return
			elseif st == "connected" or st == "reconnected" then
				self.connected = true
				notifyStatus(self, true, msg.data)
				return
			end
		end
		if self.opts.onPush then
			local pushOk, pushErr = pcall(self.opts.onPush, tostring(msg.channel or ""), msg.data)
			if not pushOk then
				logDebug(self, "bridge-client onPush handler failed: " .. tostring(pushErr))
			end
		end
		return
	end
	if msg.id ~= nil then
		local isBridgeDisconnected = type(msg.error) == "table" and msg.error.code == "BRIDGE_DISCONNECTED"
		if isBridgeDisconnected then
			if self.connected then
				self.connected = false
				notifyStatus(self, false, msg.error)
			end
		elseif not self.connected then
			-- Backward compatibility with older workstation-stdio-bridge binaries that do not emit status pushes.
			self.connected = true
			notifyStatus(self, true, { reason = "rpc_response" })
		end
		local key = tostring(msg.id)
		local entry = self.pending[key]
		if entry then
			self.pending[key] = nil
			if entry.timer then
				pcall(function()
					entry.timer:cancel()
				end)
			end
			local cbOk, cbErr = pcall(entry.cb, msg.result, msg.error)
			if not cbOk then
				logDebug(self, "bridge-client response callback failed: " .. tostring(cbErr))
			end
		end
	end
end

local function flushOutbox(self: any)
	if not self.child or self.stopped then
		return
	end
	local queued = self.outbox
	self.outbox = {}
	for _, item in queued do
		local wOk, wErr = pcall(function()
			self.child:write(item.line .. "\n")
		end)
		if not wOk then
			local entry = self.pending[item.id]
			if entry then
				self.pending[item.id] = nil
				if entry.timer then
					pcall(function()
						entry.timer:cancel()
					end)
				end
				pcall(entry.cb, nil, { message = tostring(wErr), code = "BRIDGE_WRITE_FAILED" })
			end
		end
	end
end

local function spawnProcess(self: any)
	if self.stopped then
		return
	end
	local argv = buildArgv(self)
	local opts: SpawnOptions = {
		split = "lines",
		stdout = function(line: string, _cx: WindowCx?)
			handleLine(self, line)
		end,
		exit = function(result: SpawnExit, _cx: WindowCx?)
			if self.child and self.child.pid == result.pid then
				self.child = nil
			end
			if self.stopped then
				return
			end
			self.connected = false
			failAllPending(self, { message = "bridge process exited", code = "BRIDGE_EXIT", status = result.status })
			notifyStatus(self, false, { reason = "exit", status = result.status })
			scheduleRestart(self)
		end,
	}
	if self.opts.cwd then
		opts.cwd = self.opts.cwd
	end

	local spawnFn = resolveProcessSpawn(self)
	local ok, child = pcall(spawnFn, argv, opts)
	if not ok then
		self.connected = false
		notifyStatus(self, false, { reason = "spawn_failed", error = tostring(child) })
		scheduleRestart(self)
		return
	end
	self.child = child
	self.connected = false
	self.restartAttempt = 0
	notifyStatus(self, false, { reason = "connecting", pid = child.pid })
	flushOutbox(self)
end

function methods.start(self: any)
	if not self.stopped and (self.child ~= nil or self.restartTimer ~= nil) then
		return
	end
	self.stopped = false
	spawnProcess(self)
end

function methods.connect(self: any)
	self.stopped = false
	if self.child ~= nil then
		return
	end
	if self.restartTimer ~= nil then
		pcall(function()
			self.restartTimer:cancel()
		end)
		self.restartTimer = nil
	end
	spawnProcess(self)
end

function methods.request(self: any, method: string, params: any, cb: BridgeCallback, timeoutMs: number?): string
	self.seq += 1
	local nowFn = resolveNow(self)
	local id = "bc-" .. tostring(self.seq) .. "-" .. tostring(math.floor(nowFn() * 1000))
	local paramsValue = params
	if paramsValue == nil then
		paramsValue = {}
	end
	local payload = { id = id, method = method, params = paramsValue }
	local json = resolveJson(self)
	local encoded = json.encode(payload)

	local timeout = timeoutMs or self.opts.requestTimeoutMs or DEFAULT_REQUEST_TIMEOUT_MS
	local entry: { [string]: any } = { cb = cb, timer = nil }
	local timerFn = resolveTimer(self)
	entry.timer = timerFn(timeout, function(_cx: WindowCx?)
		local pendingEntry = self.pending[id]
		if pendingEntry then
			self.pending[id] = nil
			pcall(pendingEntry.cb, nil, { message = "request timed out: " .. method, code = "TIMEOUT", reasonCode = "timeout" })
		end
	end)
	self.pending[id] = entry

	if self.child == nil then
		local maxQueue = self.opts.maxQueue or DEFAULT_MAX_QUEUE
		if #self.outbox >= maxQueue then
			self.pending[id] = nil
			pcall(function()
				entry.timer:cancel()
			end)
			pcall(cb, nil, { message = "bridge outbox full", code = "BRIDGE_BUSY" })
			return id
		end
		table.insert(self.outbox, { id = id, line = encoded })
		if not self.stopped then
			self:connect()
		end
		return id
	end

	local wOk, wErr = pcall(function()
		self.child:write(encoded .. "\n")
	end)
	if not wOk then
		self.pending[id] = nil
		pcall(function()
			entry.timer:cancel()
		end)
		pcall(cb, nil, { message = tostring(wErr), code = "BRIDGE_WRITE_FAILED" })
	end
	return id
end

function methods.isConnected(self: any): boolean
	return self.child ~= nil and self.connected == true and not self.stopped
end

function methods.stop(self: any)
	self.stopped = true
	if self.restartTimer then
		pcall(function()
			self.restartTimer:cancel()
		end)
		self.restartTimer = nil
	end
	failAllPending(self, { message = "bridge client stopped", code = "BRIDGE_STOPPED" })
	self.outbox = {}
	local child = self.child
	self.child = nil
	self.connected = false
	if child then
		pcall(function()
			child:close_stdin()
		end)
		pcall(function()
			child:kill("terminate")
		end)
	end
	notifyStatus(self, false, { reason = "stopped" })
end

local M = {}

function M.create(opts: BridgeOptions?): any
	local o: any = opts or {}
	local inst: any = {
		opts = o,
		seq = 0,
		pending = {},
		outbox = {},
		child = nil,
		restartTimer = nil,
		restartAttempt = 0,
		stopped = false,
		connected = false,
	}
	setmetatable(inst, methods)
	if o.autoStart == true then
		inst:connect()
	end
	return inst
end

M.spawn = M.create

return M
