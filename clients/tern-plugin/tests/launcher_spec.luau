--!nonstrict
-- Unit spec for url-route, window/launcher and omni-controller pure logic + mock WindowCx execution.

local urlRoute = require("../src/url-route")
local launcher = require("../window/launcher")
local omni = require("../window/omni-controller")

local function eq(a, b, msg)
	if a ~= b then
		error("LAUNCHER_EQ [" .. tostring(msg) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end
local function truthy(v, msg)
	if not v then
		error("LAUNCHER_TRUTHY [" .. tostring(msg) .. "] got falsy", 2)
	end
end
local function rejects(fn, msg)
	local ok = pcall(fn)
	eq(ok, false, msg)
end

-- 1. url-route roundtrip & safety
local url = urlRoute.buildRouteUrl("open_split", { taskId = "task_123_abc", dir = "right", note = "a b&c?d=中文" })
truthy(string.sub(url, 1, #"tern-workstation:action/") == "tern-workstation:action/", "uses tern-workstation scheme")
truthy(string.find(url, "taskId=", 1, true) ~= nil, "contains encoded query")
local parsed = urlRoute.parseRouteUrl(url)
truthy(parsed ~= nil, "parseRouteUrl returns table")
eq(parsed.action, "open_split", "action roundtrip")
eq(parsed.params.taskId, "task_123_abc", "taskId roundtrip")
eq(parsed.params.dir, "right", "dir roundtrip")
eq(parsed.params.note, "a b&c?d=中文", "special chars & unicode roundtrip")
eq(urlRoute.parseRouteUrl("https://evil.example/"), nil, "non-action URL rejected")
eq(urlRoute.parseRouteUrl("tern-workstation:action/bad-action!"), nil, "invalid action chars rejected")
rejects(function() urlRoute.buildRouteUrl("BAD ACTION", {}) end, "buildRouteUrl rejects invalid action name")

-- 2. shell injection & path safety on Launch builders
local lspec = launcher.buildWarroomTabSpec({ taskId = "task_8a10b3", threadId = "thr_0d71a4", cwd = "/Users/tbd/Git/FutuClient1" })
eq(lspec.split, "right", "warroom outer split right")
eq(lspec[1].launch.block, "workstation.mission", "left leaf is cockpit block")
eq(lspec[1].launch.args[1], "task_8a10b3", "left leaf carries taskId arg")
eq(lspec[2].split, "down", "right column splits down")
truthy(type(lspec[2][1].launch) == "table" and type(lspec[2][1].launch.command) == "string", "right top leaf has chat launch command")
truthy(lspec[2][2] ~= nil and type(lspec[2][2].launch) == "table", "right bottom leaf has shell launch")
rejects(function()
	launcher.buildAcpLaunch({ threadId = "x; touch /tmp/PWNED; #" })
end, "malicious threadId rejected in Launch.command")
rejects(function()
	launcher.buildAcpLaunch({ agentId = "omp; rm -rf /" })
end, "malicious agentId rejected")
local argv = launcher.buildAcpDiscreteArgv({ cwd = "/tmp/dir with space; $(id)", threadId = "thr_ok-1" })
truthy(argv[#argv] == "thr_ok-1", "discrete argv keeps threadId as single arg")
eq(argv[#argv - 1], "--resume", "discrete argv has --resume flag")

-- 3. Mock WindowCx execution for open_split, open_float and route.link
local calls = {}
local fakeLayout = {}
function fakeLayout:tab(spec, reveal)
	table.insert(calls, { m = "layout.tab", spec = spec, reveal = reveal })
	return 9001
end
function fakeLayout:float(pane, over, corner, opts)
	table.insert(calls, { m = "layout.float", pane = pane, corner = corner, opts = opts })
	return true
end
function fakeLayout:focus(pane) end
local fakeSession = {}
function fakeSession:focused() return 777 end
local fakeCx = {
	new_block = function(self, kind, args, how, opts)
		table.insert(calls, { m = "new_block", kind = kind, args = args, how = how, opts = opts })
		return 555
	end,
	command = function(self, id) table.insert(calls, { m = "command", id = id }) end,
	toast = function() end,
	session = fakeSession,
	layout = fakeLayout,
}

launcher.executeWindowAction(fakeCx, "open_split", { taskId = "task_abc", dir = "left", ratio = 0.33 }, {})
eq(calls[#calls].m, "new_block", "open_split uses cx:new_block")
eq(calls[#calls].how, "beside", "open_split uses beside placement")
eq(calls[#calls].opts.dir, "left", "direction forwarded")
eq(calls[#calls].opts.ratio, 0.33, "ratio forwarded")

launcher.executeWindowAction(fakeCx, "open_float", { taskId = "task_abc" }, {})
eq(calls[#calls].m, "new_block", "open_float uses cx:new_block native over placement")
eq(calls[#calls].how, "beside", "open_float uses native below split placement")

launcher.executeWindowAction(fakeCx, "open_warroom", { taskId = "task_abc", cwd = "/tmp" }, {})
eq(calls[#calls].m, "layout.tab", "open_warroom uses cx.layout:tab")
eq(calls[#calls].spec[1].launch.block, "workstation.mission", "warroom TabSpec carries block leaf")

-- URL-based full bridge roundtrip (same as route.link handler)
local routeUrl = urlRoute.buildRouteUrl("open_split", { taskId = "task_rt", dir = "down" })
local parsedRt = urlRoute.parseRouteUrl(routeUrl)
calls = {}
launcher.executeWindowAction(fakeCx, parsedRt.action, parsedRt.params, {})
eq(calls[1].opts.dir, "down", "URL-routed open_split executes direction down")
eq(calls[1].args[1], "task_rt", "URL-routed taskId preserved")

-- 4. Omni reducer pure transitions
local m0 = omni.newModel({ cwd = "/repo/a", chips = { { label = "选区 10 字", detail = "local a = 1" } } })
eq(m0.mode, "autonomy", "Omni default mode is autonomy Super-agent loop")
local m1, act1 = omni.reduce(m0, { key = "omni-submit", ev = "click", value = "" })
eq(act1, "update", "empty goal submit rejected to update state")
truthy(m1.error ~= nil, "error message set on empty goal")

local m2, act2 = omni.reduce(m1, { key = "omni-goal", ev = "input", value = "修复登录页崩溃并补单测" })
eq(act2, nil, "input has no side effect action")
local m3, act3, payload = omni.reduce(m2, { key = "omni-submit-warroom", ev = "click", value = "" })
eq(act3, "submit", "valid goal produces submit action")
eq(m3.busy, true, "busy flag set on submit")
eq(payload.openWarroom, true, "warroom submit flag true")
eq(payload.params.mode, "autonomy", "default launch RPC mode is autonomy")
truthy(string.find(payload.params.goal, "local a = 1", 1, true) ~= nil, "chip detail included in goal payload")

return { ok = true }
