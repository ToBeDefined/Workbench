--!nonstrict
-- Pure argv builders and safe launcher for opening an ACP agent chat tab for a task.
-- `tern acp` is a pane program (runs an agent's chat in the pane it runs in), so launching it after
-- `tern new tab --cwd DIR --keep-open --` opens the chat inside the new tab instead of spawning a nested shell command string.

local processAdapter = require("./process-adapter")

local M = {}

local function validStr(v): boolean
	return type(v) == "string" and v ~= "" and string.find(v, "[%z%c]") == nil
end

local function containsControl(s: string): boolean
	return string.find(s, "[%z%c]") ~= nil
end

function M.buildAcpInnerArgv(opts): { string }
	local o = opts or {}
	local ternExe = validStr(o.ternExe) and o.ternExe or "tern"
	local agentId = validStr(o.agentId) and o.agentId or "omp"
	local argv = { ternExe, "acp", agentId }

	if o.threadId ~= nil and tostring(o.threadId) ~= "" then
		table.insert(argv, "--resume")
		table.insert(argv, tostring(o.threadId))
	elseif o.forkFrom ~= nil and tostring(o.forkFrom) ~= "" then
		table.insert(argv, "--fork")
		table.insert(argv, tostring(o.forkFrom))
	end
	if o.model ~= nil and tostring(o.model) ~= "" then
		table.insert(argv, "--model")
		table.insert(argv, tostring(o.model))
	end
	if o.mode ~= nil and tostring(o.mode) ~= "" then
		table.insert(argv, "--mode")
		table.insert(argv, tostring(o.mode))
	end
	if o.prompt ~= nil and tostring(o.prompt) ~= "" then
		table.insert(argv, "--prompt")
		table.insert(argv, tostring(o.prompt))
	end
	return argv
end

function M.buildAcpPaneCommand(opts): { string }
	local o = opts or {}
	local ternExe = validStr(o.ternExe) and o.ternExe or "tern"
	local cwd = validStr(o.cwd) and o.cwd or "."
	local inner = M.buildAcpInnerArgv(o)
	local argv = { ternExe, "new", "tab" }
	table.insert(argv, "--cwd")
	table.insert(argv, cwd)
	table.insert(argv, "--keep-open")
	table.insert(argv, "--")
	for _, word in inner do
		table.insert(argv, word)
	end
	return argv
end

function M.isSafeArgv(argv): boolean
	if type(argv) ~= "table" or #argv == 0 then
		return false
	end
	for i, item in argv do
		if type(item) ~= "string" or containsControl(item) then
			return false
		end
	end
	return true
end

function M.openTaskChatPane(cx, opts, deps, cb)
	local argv = M.buildAcpPaneCommand(opts)
	if not M.isSafeArgv(argv) then
		if cb then
			pcall(cb, false, "unsafe argv")
		end
		return nil, "unsafe argv"
	end

	local o = opts or {}
	local cwd = validStr(o.cwd) and o.cwd or nil
	if deps and type(deps.runProcess) == "function" then
		return deps.runProcess(argv, cwd, cb)
	end
	if cx and cx.runProcess and type(cx.runProcess) == "function" then
		return cx.runProcess(argv, cwd, cb)
	end

	local runOpts = { timeout_ms = 15_000 }
	if cwd then
		runOpts.cwd = cwd
	end
	return processAdapter.run(argv, runOpts, function(r, _wcx)
		if cb then
			pcall(cb, r and r.status == 0, r and r.status or -1)
		end
	end, deps, o)
end

return M
