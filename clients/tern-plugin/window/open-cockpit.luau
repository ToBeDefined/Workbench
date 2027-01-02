--!nonstrict
-- Pure launcher helpers for opening TSX TSP native panes from Tern (zero top-level side effects).

local processAdapter = require("./process-adapter")

local M = {}

local VALID_KINDS = { mission = true, cockpit = true, changeset = true }
local VALID_PLACEMENTS = { tab = true, ["split-right"] = true, ["split-down"] = true }

local function tokenOr(v: any, fallback: string): string
	if type(v) == "string" and v ~= "" then
		return v
	end
	return fallback
end

local function validateNoNul(s: string, label: string)
	if string.find(s, "%z") ~= nil then
		error("open-cockpit: NUL byte in " .. label, 2)
	end
end

function M.buildPaneLaunchArgs(opts: any): { string }
	local o = type(opts) == "table" and opts or {}
	local ternExe = tokenOr(o.ternExe, "tern")
	local entryScript = tokenOr(o.entryScript, "")
	if entryScript == "" then
		error("open-cockpit: entryScript is required", 2)
	end
	local paneKind = tokenOr(o.paneKind, "mission")
	if not VALID_KINDS[paneKind] then
		error("open-cockpit: invalid paneKind '" .. tostring(paneKind) .. "'", 2)
	end
	local placement = tokenOr(o.placement, "tab")
	if not VALID_PLACEMENTS[placement] then
		error("open-cockpit: invalid placement '" .. tostring(placement) .. "'", 2)
	end
	local entryNode = tokenOr(o.entryNode, "node")
	local cwd = tokenOr(o.cwd, ".")
	validateNoNul(ternExe, "ternExe")
	validateNoNul(entryScript, "entryScript")
	validateNoNul(cwd, "cwd")

	local argv = {}
	if placement == "tab" then
		table.insert(argv, ternExe)
		table.insert(argv, "new")
		table.insert(argv, "tab")
	else
		table.insert(argv, ternExe)
		table.insert(argv, "split")
		table.insert(argv, tokenOr(o.splitTarget, "@focused"))
		table.insert(argv, if placement == "split-right" then "right" else "down")
	end

	table.insert(argv, "--cwd")
	table.insert(argv, cwd)
	table.insert(argv, "--keep-open")
	table.insert(argv, "--")
	table.insert(argv, entryNode)
	if type(o.nodeArgs) == "table" then
		for _, a in o.nodeArgs do
			table.insert(argv, tostring(a))
		end
	end
	table.insert(argv, entryScript)
	table.insert(argv, "--kind")
	table.insert(argv, paneKind)
	if o.taskId ~= nil and tostring(o.taskId) ~= "" then
		table.insert(argv, "--task")
		table.insert(argv, tostring(o.taskId))
	end
	if o.threadId ~= nil and tostring(o.threadId) ~= "" then
		table.insert(argv, "--thread")
		table.insert(argv, tostring(o.threadId))
	end
	if o.socketPath ~= nil and tostring(o.socketPath) ~= "" then
		validateNoNul(tostring(o.socketPath), "socketPath")
		table.insert(argv, "--socket")
		table.insert(argv, tostring(o.socketPath))
	end
	return argv
end

function M.openCockpit(cx: any, opts: any, deps: any?): { string }
	local argv = M.buildPaneLaunchArgs(opts)
	local o = type(opts) == "table" and opts or {}
	local cwd: string? = (type(o.cwd) == "string" and o.cwd ~= "") and o.cwd or nil

	if (type(cx) == "table" or type(cx) == "userdata") and type(cx.runProcess) == "function" then
		cx:runProcess(argv, o.onResult)
		return argv
	end

	local runOpts = { timeout_ms = 15_000 }
	if cwd ~= nil then
		runOpts.cwd = cwd
	end
	processAdapter.run(argv, runOpts, function(r, _wcx)
		if type(o.onResult) == "function" then
			pcall(o.onResult, r ~= nil and r.status == 0, r and r.status or -1)
		end
	end, deps, o)
	return argv
end

return M
