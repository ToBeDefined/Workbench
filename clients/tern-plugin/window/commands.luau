--!nonstrict
-- Window command registration (pure registration logic; caller passes registrar and dependencies).

local M = {}

local COMMAND_DEFS = {
	{
		id = "open_mission",
		title = "Workstation: Open Mission Control",
		icon = "sparkle",
	},
	{
		id = "next_pending_gate",
		title = "Workstation: Focus next approval gate",
		icon = "bolt",
	},
	{
		id = "refresh_annotations",
		title = "Workstation: Refresh review annotations",
		icon = "rotate-cw",
	},
}

local function dispatchRegistration(registrar, spec): boolean
	if type(registrar) == "function" then
		registrar(spec)
		return true
	end
	if type(registrar) == "table" then
		if type(registrar.command) == "function" then
			registrar.command(spec)
			return true
		end
		if type(registrar.registerCommand) == "function" then
			local ok = pcall(registrar.registerCommand, registrar, spec)
			if not ok then
				registrar.registerCommand(spec)
			end
			return true
		end
		if type(registrar.register) == "function" then
			registrar.register(spec)
			return true
		end
	end
	error("commands.register: registrar must be a function or table with command/registerCommand")
end

function M.register(cxRegistrar, deps)
	local d = type(deps) == "table" and deps or {}
	local ids = {}
	local specs = {}

	for _, def in COMMAND_DEFS do
		local runFn
		if def.id == "open_mission" then
			runFn = function(cx)
				if d.openMission then
					return d.openMission(cx)
				end
				if cx and type(cx.new_block) == "function" then
					return cx:new_block("workstation.mission", nil, "tab")
				end
				return nil
			end
		elseif def.id == "next_pending_gate" then
			runFn = function(cx)
				if d.focusNextPendingGate then
					return d.focusNextPendingGate(cx)
				end
				return nil
			end
		else
			runFn = function(cx)
				if d.refreshAnnotations then
					return d.refreshAnnotations(cx)
				end
				return nil
			end
		end

		local spec = {
			id = def.id,
			title = def.title,
			icon = def.icon,
			run = runFn,
		}
		dispatchRegistration(cxRegistrar, spec)
		table.insert(ids, def.id)
		table.insert(specs, spec)
	end

	return { count = #specs, ids = ids, specs = specs }
end

return M
