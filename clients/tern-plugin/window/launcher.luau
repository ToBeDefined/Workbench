--!nonstrict
-- Tern native window orchestrator: pure argv/URL/Launch builders plus thin WindowCx executors.
-- Zero top-level side effects. All cx namespaces may be mlua userdata, never only tables.

local urlRoute = require("../src/url-route")

local M = {}

local VALID_DIRS = { right = true, down = true, left = true, up = true }
local VALID_CORNERS = { tl = true, tr = true, bl = true, br = true }
local VALID_HOW = {
	default = true, beside = true, below = true, split = true, tab = true, replace = true, over = true, preview = true, glimpse = true, pip = true,
}
local PENDING_NEW_WINDOW_KEY = "workstationPendingNewWindowLaunch"

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

function M.isSafeId(v: any): boolean
	return type(v) == "string" and #v > 0 and #v <= 160 and string.match(v, "^[A-Za-z0-9_%.:%-]+$") ~= nil
end

function M.isSafePath(v: any): boolean
	if type(v) ~= "string" or v == "" or #v > 4096 then
		return false
	end
	if string.sub(v, 1, 1) == "-" then
		return false
	end
	return string.find(v, "[%z\r\n]") == nil
end

local function shellQuote(s: string): string
	return "'" .. (string.gsub(tostring(s), "'", "'\\''")) .. "'"
end

M.shellQuote = shellQuote

local function resolveGetenv(opts: any, deps: any?): ((string) -> string?)?
	if type(opts) == "table" and type(opts.getenv) == "function" then
		return opts.getenv
	end
	if type(deps) == "table" and type(deps.getenv) == "function" then
		return deps.getenv
	end
	if tern ~= nil and type(tern.getenv) == "function" then
		return tern.getenv
	end
	return nil
end

local function resolveNow(deps: any?): () -> number
	if type(deps) == "table" and type(deps.now) == "function" then
		return deps.now
	end
	return function()
		return (type(tern) == "table" and type(tern.now) == "function") and tern.now() or 0
	end
end

local function resolveProcessRun(deps: any?): (({ string }, any, any) -> any)
	if type(deps) == "table" then
		if type(deps.processRun) == "function" then
			return deps.processRun
		end
		if type(deps.process) == "table" and type(deps.process.run) == "function" then
			return deps.process.run
		end
	end
	return function(argv: { string }, runOpts: any, cb: any)
		return tern.process.run(argv, runOpts, cb)
	end
end

local function defaultTernExe(opts: any, deps: any?): string
	if type(opts) == "table" and type(opts.ternExe) == "string" and opts.ternExe ~= "" then
		return opts.ternExe
	end
	local getenvFn = resolveGetenv(opts, deps)
	if getenvFn ~= nil then
		local envT = getenvFn("WORKSTATION_TERN_BIN")
		if type(envT) == "string" and envT ~= "" then
			return envT
		end
	end
	return "/Applications/Tern.app/Contents/MacOS/tern"
end

local function safeAgentId(opts: any): string
	local agent = (type(opts) == "table" and type(opts.agentId) == "string" and opts.agentId ~= "") and opts.agentId or "workstation-omp"
	if string.match(agent, "^[A-Za-z0-9_%-]+$") == nil then
		error("launcher: unsafe agentId '" .. tostring(agent) .. "'", 2)
	end
	return agent
end

local function clampRatio(r: any, fallback: number): number
	local n = tonumber(r)
	if n == nil or n <= 0.1 or n >= 0.9 then
		return fallback
	end
	return n
end

function M.buildAcpLaunch(opts: any): string
	local o = type(opts) == "table" and opts or {}
	local ternExe = defaultTernExe(o)
	if string.find(ternExe, "%z") ~= nil then
		error("launcher: NUL in ternExe", 2)
	end
	local agent = safeAgentId(o)
	local cmd = shellQuote(ternExe) .. " acp " .. agent
	if o.threadId ~= nil and tostring(o.threadId) ~= "" then
		if not M.isSafeId(tostring(o.threadId)) then
			error("launcher: unsafe threadId token", 2)
		end
		cmd = cmd .. " --resume " .. shellQuote(tostring(o.threadId))
	end
	return cmd
end

function M.buildAcpDiscreteArgv(opts: any): { string }
	local o = type(opts) == "table" and opts or {}
	local ternExe = defaultTernExe(o)
	local agent = safeAgentId(o)
	local cwd = (type(o.cwd) == "string" and o.cwd ~= "") and o.cwd or "."
	local placement = o.placement or "tab"
	local argv = {}
	if placement == "split" then
		local dir = VALID_DIRS[o.dir] and o.dir or "right"
		local target = (o.target ~= nil and tostring(o.target) ~= "") and tostring(o.target) or "@focused"
		argv = { ternExe, "split", target, dir, "--cwd", cwd, "--keep-open", "--", ternExe, "acp", agent }
	else
		argv = { ternExe, "new", "tab", "--cwd", cwd, "--keep-open", "--", ternExe, "acp", agent }
	end
	if o.threadId ~= nil and tostring(o.threadId) ~= "" then
		if not M.isSafeId(tostring(o.threadId)) then
			error("launcher: unsafe threadId token", 2)
		end
		table.insert(argv, "--resume")
		table.insert(argv, tostring(o.threadId))
	end
	return argv
end

function M.buildWarroomTabSpec(opts: any): { [any]: any }
	local o = type(opts) == "table" and opts or {}
	local taskId = tostring(o.taskId or "")
	if not M.isSafeId(taskId) then
		error("launcher: warroom requires a safe taskId", 2)
	end
	local cwd = (type(o.cwd) == "string" and o.cwd ~= "") and o.cwd or "."
	local titleShort = type(o.shortTitle) == "string" and o.shortTitle ~= "" and string.sub(o.shortTitle, 1, 18) or ("#" .. string.sub(taskId, -6))
	local leftLeaf = {
		cwd = cwd,
		launch = { block = "workstation.mission", args = { taskId }, cwd = cwd },
	}
	local chatLaunch: { [string]: any } = { cwd = cwd }
	if o.openChat ~= false then
		chatLaunch.command = M.buildAcpLaunch({ ternExe = o.ternExe, agentId = o.agentId, threadId = o.threadId, getenv = o.getenv })
	end
	local rightCol = {
		cwd = cwd,
		split = "down",
		ratio = 0.62,
		[1] = { cwd = cwd, launch = chatLaunch },
		[2] = { cwd = cwd, launch = { cwd = cwd } },
	}
	return {
		name = "WS·" .. titleShort,
		cwd = cwd,
		split = "right",
		ratio = clampRatio(o.ratio, 0.4),
		[1] = leftLeaf,
		[2] = rightCol,
	}
end

local function argsForTask(taskId: any): { string }?
	if taskId ~= nil and tostring(taskId) ~= "" then
		return { tostring(taskId) }
	end
	return nil
end

local function cwdFromCx(cx: any): string
	local ok, cwd = pcall(function()
		if isObj(cx.session) and type(cx.session.focused) == "function" and type(cx.session.pane) == "function" then
			local pid = cx.session:focused()
			if type(pid) == "number" then
				local info = cx.session:pane(pid)
				if isObj(info) and type(info.cwd) == "string" and info.cwd ~= "" then
					return info.cwd
				end
			end
		end
		return nil
	end)
	if ok and type(cwd) == "string" and cwd ~= "" then
		return cwd
	end
	return "."
end

local function openPluginBlock(cx: any, taskId: any, how: any, optsTable: any): any
	if not (isObj(cx) and type(cx.new_block) == "function") then
		return nil
	end
	local h = VALID_HOW[how] and how or "tab"
	local ok, res = pcall(function()
		return cx:new_block("workstation.mission", argsForTask(taskId), h, optsTable)
	end)
	return ok and res or nil
end

function M.executeWindowAction(cx: any, action: string, params: any, deps: any): any
	local p = type(params) == "table" and params or {}
	local d = type(deps) == "table" and deps or {}
	local taskId = p.taskId ~= nil and tostring(p.taskId) ~= "" and tostring(p.taskId) or nil

	if action == "open_cockpit" then
		local how = VALID_HOW[p.placement] and p.placement or "tab"
		return openPluginBlock(cx, taskId, how, { focus = true })
	elseif action == "open_split" then
		local dir = VALID_DIRS[p.dir] and p.dir or "right"
		local target = tonumber(p.target)
		if target == nil and isObj(cx) and isObj(cx.session) and type(cx.session.focused) == "function" then
			local okT, t = pcall(function() return cx.session:focused() end)
			if okT then target = t end
		end
		return openPluginBlock(cx, taskId, "beside", {
			target = target,
			dir = dir,
			ratio = clampRatio(p.ratio, 0.44),
			focus = true,
		})
	elseif action == "open_warroom" then
		if taskId == nil then
			return openPluginBlock(cx, nil, "tab", { focus = true })
		end
		local spec = M.buildWarroomTabSpec({
			taskId = taskId,
			shortTitle = p.shortTitle,
			cwd = (type(p.cwd) == "string" and p.cwd ~= "") and p.cwd or cwdFromCx(cx),
			threadId = p.threadId,
			ternExe = p.ternExe,
			openChat = p.openChat,
			getenv = d.getenv,
		})
		if isObj(cx) and isObj(cx.layout) and type(cx.layout.tab) == "function" then
			local okT, res = pcall(function() return cx.layout:tab(spec, { focus = true }) end)
			if okT then return res end
		end
		return openPluginBlock(cx, taskId, "tab", { focus = true })
	elseif action == "open_float" then
		return openPluginBlock(cx, taskId, "beside", { dir = "down", ratio = 0.42, focus = true })
	elseif action == "open_new_window" then
		local kv = (type(d.kv) == "table") and d.kv or ((tern ~= nil) and tern.kv or nil)
		local nowFn = resolveNow(d)
		if kv ~= nil and type(kv.set) == "function" then
			pcall(function()
				kv.set(PENDING_NEW_WINDOW_KEY, {
					taskId = taskId or "",
					dir = p.dir or "",
					layout = p.layout or "cockpit",
					at = nowFn(),
				})
			end)
		end
		if isObj(cx) and type(cx.command) == "function" then
			pcall(function() cx:command("new_window") end)
			return true
		end
		return false
	elseif action == "open_chat" then
		local cwd = (type(p.cwd) == "string" and p.cwd ~= "") and p.cwd or cwdFromCx(cx)
		if type(d.openChat) == "function" then
			local okC, errC = pcall(function()
				return d.openChat(cx, { threadId = p.threadId, cwd = cwd, taskId = taskId })
			end)
			if okC then return true end
			if isObj(cx) and type(cx.toast) == "function" then
				pcall(function() cx:toast("error", "打开会话失败", tostring(errC)) end)
			end
			return false
		end
		local argv = M.buildAcpDiscreteArgv({ cwd = cwd, threadId = p.threadId, placement = p.placement == "split" and "split" or "tab", dir = p.dir, getenv = d.getenv })
		local processRun = resolveProcessRun(d)
		processRun(argv, { timeout_ms = 15000 }, function(_r) end)
		return true
	elseif action == "open_file" then
		local path = p.path
		if not M.isSafePath(path) then
			error("launcher: unsafe file path")
		end
		if isObj(cx) and type(cx.open) == "function" then
			pcall(function() cx:open(path, "tab") end)
		end
		if type(tonumber(p.line)) == "number" and tonumber(p.line) > 0 then
			local target = path .. ":" .. tostring(math.floor(tonumber(p.line)))
			local processRun = resolveProcessRun(d)
			processRun({ defaultTernExe(p, d), "open", target }, { timeout_ms = 10000 }, function() end)
		end
		return true
	elseif action == "open_url" then
		local url = tostring(p.url or "")
		if string.sub(url, 1, 8) ~= "https://" and string.sub(url, 1, 7) ~= "http://" then
			error("launcher: only http/https URLs allowed")
		end
		if isObj(cx) and type(cx.open) == "function" then
			pcall(function() cx:open(url, p.placement == "over" and "over" or "tab") end)
		end
		return true
	elseif action == "switch_harness" then
		local tid = (type(p.threadId) == "string" and p.threadId ~= "") and p.threadId or nil
		if tid == nil and type(d.findThreadIdForTask) == "function" and taskId ~= nil then
			tid = d.findThreadIdForTask(taskId)
		end
		if tid == nil then
			if isObj(cx) and type(cx.toast) == "function" then
				pcall(function() cx:toast("info", "无可切换会话", "该任务尚未绑定交互会话") end)
			end
			return false
		end
		local requestRpc = d.requestCoreRpc
		if type(requestRpc) ~= "function" or not (isObj(cx) and type(cx.pick) == "function") then
			return false
		end
		local items = {
			{ label = "omp-rpc", detail = "omp 主力 RPC 驱动（原生体验最佳）", icon = "sparkle" },
			{ label = "acp-v1", detail = "通用 ACP v1 驱动（Claude/Codex 等 ACP agent）", icon = "agents" },
		}
		local okPick, awaitable = pcall(function()
			return cx:pick({ items = items, placeholder = "选择要交接的 Harness 驱动（带上下文胶囊）", icon = "sparkle", action = "预览并切换" })
		end)
		if not okPick then return false end
		if isObj(awaitable) and type(awaitable.next) == "function" then
			awaitable:next(function(item: any, _err: any, freshCx: any)
				if item == nil or type(item.label) ~= "string" then
					return
				end
				local targetDriver = item.label
				local targetCx = isObj(freshCx) and freshCx or cx
				requestRpc(targetCx, "context.preview", { threadId = tid, targetDriverKind = targetDriver }, function(preview: any, prevErr: any)
					local brief = "确认切换到此 Harness？"
					if type(preview) == "table" then
						local tok = preview.estimatedTokens or preview.estimated_tokens
						local omitted = preview.omittedCount or preview.omitted_count
						brief = "Capsule 估算 tokens: " .. tostring(tok or "?") .. "，省略历史项: " .. tostring(omitted or 0)
					end
					local okPrompt, promptAw = pcall(function()
						return targetCx:prompt({ value = "", placeholder = brief, icon = "sparkle", action = "输入 YES 确认切换（或直接关闭取消）" })
					end)
					if okPrompt and isObj(promptAw) and type(promptAw.next) == "function" then
						promptAw:next(function(val: any, _e: any, cx3: any)
							if val ~= "YES" then return end
							local useCx = isObj(cx3) and cx3 or targetCx
							requestRpc(useCx, "thread.switchDriver", { threadId = tid, targetDriverKind = targetDriver }, function(_res: any, swErr: any)
								local msgCx = isObj(useCx) and useCx or targetCx
								if isObj(msgCx) and type(msgCx.toast) == "function" then
									if swErr ~= nil then
										local m = tostring(type(swErr) == "table" and (swErr.message or swErr.code) or swErr)
										pcall(function() msgCx:toast("error", "Harness 切换失败", m) end)
									else
										pcall(function() msgCx:toast("info", "Harness 切换成功", "已切换到 " .. targetDriver .. " 并交接上下文胶囊") end)
									end
								end
							end, 20000)
						end)
					end
				end, 15000)
			end)
			return true
		end
		return false
	end

	return nil
end

-- Consumed inside window_start of a freshly opened window so the cockpit lands in the NEW window.
function M.consumePendingNewWindow(cx: any, deps: any): boolean
	local d = type(deps) == "table" and deps or {}
	local kv = d.kv or ((tern ~= nil) and tern.kv or nil)
	if kv == nil or type(kv.get) ~= "function" then
		return false
	end
	local ok, rec = pcall(function() return kv.get(PENDING_NEW_WINDOW_KEY) end)
	if not ok or type(rec) ~= "table" then
		return false
	end
	local now = resolveNow(d)()
	if type(rec.at) == "number" and now - rec.at > 20_000 then
		pcall(function() kv.set(PENDING_NEW_WINDOW_KEY, nil) end)
		return false
	end
	pcall(function() kv.set(PENDING_NEW_WINDOW_KEY, nil) end)
	local taskId = type(rec.taskId) == "string" and rec.taskId ~= "" and rec.taskId or nil
	openPluginBlock(cx, taskId, "tab", { focus = true })
	return true
end

function M.buildRouteFor(action: string, params: any): string
	return urlRoute.buildRouteUrl(action, params)
end

return M
