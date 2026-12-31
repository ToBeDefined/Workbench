--!nonstrict
-- Omni modal controller (window side): state reducer (pure) + tern.ui mount lifecycle and Core launch RPC.

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

local M = {}

local MOUNT_ID = "workstation-omni-modal"

local VALID_MODES = { autonomy = true, workflow = true, session = true }
local VALID_ISO = { auto = true, worktree = true, pool = true, ["in-place"] = true }

local function trim(s: string): string
	return (string.gsub(tostring(s or ""), "^%s+", ""):gsub("%s+$", ""))
end

function M.newModel(opts: any): { [string]: any }
	local o = type(opts) == "table" and opts or {}
	local chips = {}
	for i, c in ipairs(type(o.chips) == "table" and o.chips or {}) do
		if i <= 6 and type(c) == "table" and type(c.label) == "string" then
			table.insert(chips, { label = string.sub(c.label, 1, 80), detail = c.detail })
		end
	end
	local bridgeConnected = o.bridgeConnected ~= false and o.offline ~= true
	local offline = o.offline == true or o.bridgeConnected == false
	return {
		goal = type(o.goal) == "string" and o.goal or "",
		mode = "autonomy",
		isolationMode = "worktree",
		autonomyProfile = "A2",
		cwd = type(o.cwd) == "string" and o.cwd or "",
		chips = chips,
		busy = false,
		error = nil,
		bridgeConnected = bridgeConnected,
		offline = offline,
		lastError = type(o.lastError) == "string" and o.lastError or nil,
	}
end

-- Pure state transition; returns (nextModel, action, payload)
function M.reduce(model: any, ev: any, deps: any?): ({ [string]: any }, string?, any?)
	local d = type(deps) == "table" and deps or {}
	local nowFn = type(d.now) == "function" and d.now or function()
		return (type(tern) == "table" and type(tern.now) == "function") and tern.now() or 0
	end
	local m = model
	if type(m) ~= "table" then
		m = M.newModel({})
	end
	local nextM = {}
	for k, v in pairs(m) do nextM[k] = v end

	if type(ev) ~= "table" then
		return nextM, nil, nil
	end
	local key = tostring(ev.key or ev.k or "")
	local name = tostring(ev.ev or ev.name or "")
	local value = ev.value ~= nil and tostring(ev.value) or ""

	if key == "omni-goal" and (name == "input" or name == "change") then
		nextM.goal = value
		return nextM, nil, nil
	end
	local modeVal = string.match(key, "^omni%-mode:([a-z]+)$")
	if modeVal and name == "click" and VALID_MODES[modeVal] then
		nextM.mode = modeVal
		return nextM, nil, nil
	end
	local isoVal = string.match(key, "^omni%-iso:([a-z%-]+)$")
	if isoVal and name == "click" and VALID_ISO[isoVal] then
		nextM.isolationMode = isoVal
		return nextM, nil, nil
	end
	local autoVal = string.match(key, "^omni%-auto:(A[0-4])$")
	if autoVal and name == "click" then
		nextM.autonomyProfile = autoVal
		return nextM, nil, nil
	end
	local chipIdx = tonumber(string.match(key, "^omni%-chip%-remove:(%d+)$") or "")
	if chipIdx and name == "click" and type(nextM.chips) == "table" and chipIdx >= 1 and chipIdx <= #nextM.chips then
		local newChips = {}
		for i, c in ipairs(nextM.chips) do
			if i ~= chipIdx then table.insert(newChips, c) end
		end
		nextM.chips = newChips
		return nextM, nil, nil
	end
	if key == "omni-cancel" and name == "click" then
		return nextM, "close", nil
	end
	if key == "omni-goal-cwd" and name == "input" then
		nextM.cwd = value
		return nextM, nil, nil
	end

	if (key == "omni-submit" or key == "omni-submit-warroom") and name == "click" then
		if nextM.offline == true or nextM.bridgeConnected == false then
			nextM.error = "Core 当前未连接，请先启动 workstation-server 后再发起任务"
			return nextM, "update", nil
		end
		local goal = trim(nextM.goal or "")
		if goal == "" then
			nextM.error = "请填写任务目标后再发起"
			return nextM, "update", nil
		end
		if nextM.busy == true then
			return nextM, nil, nil
		end
		nextM.busy = true
		nextM.error = nil
		local extraLines = {}
		for _, c in ipairs(type(nextM.chips) == "table" and nextM.chips or {}) do
			if type(c) == "table" and type(c.detail) == "string" and c.detail ~= "" then
				table.insert(extraLines, "上下文：" .. tostring(c.label) .. "\n" .. string.sub(c.detail, 1, 1500))
			end
		end
		local fullGoal = goal
		if #extraLines > 0 then
			fullGoal = goal .. "\n\n---\n附带上下文：\n" .. table.concat(extraLines, "\n\n")
		end
		local params = {
			goal = fullGoal,
			mode = nextM.mode,
			autonomyProfile = nextM.autonomyProfile or "A2",
			isolationMode = nextM.isolationMode or "auto",
			idempotencyKey = "omni-" .. tostring(math.floor(nowFn() * 1000)) .. "-" .. tostring(math.random(1000, 9999)),
		}
		if type(nextM.cwd) == "string" and nextM.cwd ~= "" then
			params.cwd = nextM.cwd
		end
		return nextM, "submit", { params = params, openWarroom = key == "omni-submit-warroom" }
	end

	return nextM, nil, nil
end

function M.open(cx: any, opts: any, deps: any): ()
	local d = type(deps) == "table" and deps or {}
	local uiApi = isObj(d.ui) and d.ui or (tern ~= nil and tern.ui or nil)
	local stateRef: { [string]: any } = (type(d.stateRef) == 'table' and d.stateRef) or { model = nil }
	if type(stateRef) ~= "table" then
		stateRef = { model = nil }
	end
	if not isObj(uiApi) then
		return
	end

	stateRef.model = M.newModel(opts)

	local eventFn = function(ev: any, _ecx: any)
		if type(stateRef.model) ~= "table" then
			return
		end
		local nextM, action, payload = M.reduce(stateRef.model, ev, { now = d.now })
		stateRef.model = nextM
		pcall(function() uiApi.update(MOUNT_ID, stateRef.model) end)

		if action == "close" then
			pcall(function() uiApi.unmount(MOUNT_ID) end)
			stateRef.model = nil
		elseif action == "submit" and type(payload) == "table" then
			local requestRpc = d.requestCoreRpc
			if type(requestRpc) ~= "function" then
				stateRef.model.busy = false
				stateRef.model.error = "Core 通信桥不可用"
				pcall(function() uiApi.update(MOUNT_ID, stateRef.model) end)
				return
			end
			requestRpc(cx, "workstation.launch", payload.params, function(res: any, err: any, freshCx: any)
				if type(stateRef.model) ~= "table" then
					return
				end
				if err ~= nil or type(res) ~= "table" then
					stateRef.model.busy = false
					local errCode = type(err) == "table" and err.code or nil
					if errCode == "BRIDGE_DISCONNECTED" or errCode == "BRIDGE_UNAVAILABLE" or errCode == "BRIDGE_EXIT" or errCode == "TIMEOUT" then
						stateRef.model.offline = true
						stateRef.model.bridgeConnected = false
					end
					stateRef.model.error = tostring(type(err) == "table" and (err.message or err.code) or err or "发起失败")
					pcall(function() uiApi.update(MOUNT_ID, stateRef.model) end)
					return
				end
				local taskId = res.taskId and tostring(res.taskId) or nil
				pcall(function() uiApi.unmount(MOUNT_ID) end)
				stateRef.model = nil
				local useCx = isObj(freshCx) and freshCx or cx
				if isObj(useCx) and type(useCx.toast) == "function" then
					pcall(function() useCx:toast("info", "Super-agent 任务已启动", (taskId or "") .. " · 独立验收与自修复闭环") end)
				end
				if payload.openWarroom == true and taskId ~= nil and type(d.openWarroom) == "function" then
					pcall(function() d.openWarroom(useCx, taskId, payload.params.cwd) end)
				end
			end, 15000)
		end
	end

	local closedFn = function(_reason: any, _err: any, _cx: any)
		stateRef.model = nil
	end

	local okM, errM = pcall(function()
		uiApi.mount(MOUNT_ID, {
			ui = "omni",
			slot = "overlay.modal",
			model = stateRef.model,
			event = eventFn,
			closed = closedFn,
		})
	end)
	if not okM and isObj(cx) and type(cx.toast) == "function" then
		pcall(function() cx:toast("error", "Omni 浮层打开失败", tostring(errM)) end)
	end
end

return M
