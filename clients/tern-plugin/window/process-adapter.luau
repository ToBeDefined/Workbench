--!nonstrict
-- Shared window process and environment adapter.
-- Centralizes `tern.process.run` and `tern.getenv` fallbacks behind one injectable boundary
-- so window helpers never invoke global `tern.process.run` directly.

local M = {}

local DEFAULT_TERN_EXE = "/Applications/Tern.app/Contents/MacOS/tern"

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

function M.create(deps: { [string]: any }?): { [string]: any }
	local d = type(deps) == "table" and deps or {}
	local ternApi = d.tern or tern
	local processApi = d.process or (isObj(ternApi) and ternApi.process or nil)

	local getenvFn: (string) -> string? = d.getenv or function(name: string): string?
		if isObj(ternApi) and type(ternApi.getenv) == "function" then
			return ternApi.getenv(name)
		end
		return nil
	end

	local processRunFn: ({ string }, any?, any?) -> any = d.processRun
		or (isObj(processApi) and type(processApi.run) == "function" and processApi.run)
		or function(argv: { string }, runOpts: any?, cb: any?)
			if isObj(tern) and isObj(tern.process) and type(tern.process.run) == "function" then
				return tern.process.run(argv, runOpts, cb)
			end
			if type(cb) == "function" then
				pcall(cb, { status = -1, stdout = "", stderr = "process.run unavailable" }, nil)
			end
			return nil
		end

	local adapter = {}

	function adapter.getenv(name: string): string?
		return getenvFn(name)
	end

	function adapter.run(argv: { string }, runOpts: any?, cb: any?): any
		return processRunFn(argv, runOpts, cb)
	end

	function adapter.resolveTernExe(explicitExe: any?, fallback: string?): string
		if type(explicitExe) == "string" and explicitExe ~= "" then
			return explicitExe
		end
		local fromEnv = getenvFn("WORKSTATION_TERN_BIN")
		if type(fromEnv) == "string" and fromEnv ~= "" then
			return fromEnv
		end
		return fallback or DEFAULT_TERN_EXE
	end

	return adapter
end

function M.resolve(deps: any?, fallbackDeps: any?): { [string]: any }
	if type(deps) == "table" and type(deps.processAdapter) == "table" and type(deps.processAdapter.run) == "function" then
		return deps.processAdapter
	end
	if type(fallbackDeps) == "table" and type(fallbackDeps.processAdapter) == "table" and type(fallbackDeps.processAdapter.run) == "function" then
		return fallbackDeps.processAdapter
	end
	local merged: { [string]: any } = {}
	if type(fallbackDeps) == "table" then
		merged.processRun = fallbackDeps.processRun
		merged.process = fallbackDeps.process
		merged.getenv = fallbackDeps.getenv
		merged.tern = fallbackDeps.tern
	end
	if type(deps) == "table" then
		if deps.processRun ~= nil then
			merged.processRun = deps.processRun
		end
		if deps.process ~= nil then
			merged.process = deps.process
		end
		if deps.getenv ~= nil then
			merged.getenv = deps.getenv
		end
		if deps.tern ~= nil then
			merged.tern = deps.tern
		end
	end
	return M.create(merged)
end

function M.run(argv: { string }, runOpts: any?, cb: any?, deps: any?, fallbackDeps: any?): any
	return M.resolve(deps, fallbackDeps).run(argv, runOpts, cb)
end

function M.getenv(name: string, deps: any?, fallbackDeps: any?): string?
	return M.resolve(deps, fallbackDeps).getenv(name)
end

function M.resolveTernExe(explicitExe: any?, opts: any?, deps: any?, fallback: string?): string
	return M.resolve(opts, deps).resolveTernExe(explicitExe, fallback)
end

return M
