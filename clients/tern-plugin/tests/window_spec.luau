--!nonstrict
-- Unit spec for pure window modules: commands, open-task argv and review annotations.
-- Run via: node clients/tern-plugin/scripts/verify.mjs --unit tests/window_spec.luau

local commands = require("../window/commands")
local annotate = require("../window/annotate")
local openTask = require("../window/open-task")

local function eq(a, b, msg)
	if a ~= b then
		error("WINDOW_ASSERT_EQ [" .. tostring(msg) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local function truthy(v, msg)
	if not v then
		error("WINDOW_ASSERT_TRUTHY [" .. tostring(msg) .. "] got falsy", 2)
	end
end

-- 1. open-task: hostile cwd / prompt / threadId stay discrete argv elements with -- separator.
local hostileCwd = "/tmp/Futu Client 1; touch /tmp/PWNED $(whoami) 'q'"
local hostilePrompt = 'Fix bug "quoted"; echo $(id) | sh'
local argv = openTask.buildAcpPaneCommand({
	ternExe = "/Applications/Tern.app/Contents/MacOS/tern",
	agentId = "omp",
	threadId = "thread 123;drop",
	cwd = hostileCwd,
	prompt = hostilePrompt,
})
eq(argv[1], "/Applications/Tern.app/Contents/MacOS/tern", "argv[1] is ternExe")
eq(argv[2], "new", "argv[2] new")
eq(argv[3], "tab", "argv[3] tab")
eq(argv[4], "--cwd", "argv[4] --cwd")
eq(argv[5], hostileCwd, "hostile cwd is a single unmodified argv element")
eq(argv[6], "--keep-open", "keep-open before separator")
local dashPos = nil
for i, v in argv do
	if v == "--" then
		dashPos = i
		break
	end
end
eq(dashPos, 7, "-- separator position before command words")
eq(argv[dashPos + 1], "/Applications/Tern.app/Contents/MacOS/tern", "inner program is tern binary")
eq(argv[dashPos + 2], "acp", "inner subcommand acp")
eq(argv[dashPos + 3], "omp", "agent id")
eq(argv[dashPos + 4], "--resume", "resume flag")
eq(argv[dashPos + 5], "thread 123;drop", "threadId unmodified discrete element")
local lastArg = argv[#argv]
eq(lastArg, hostilePrompt, "prompt kept verbatim as single argv element, never shell-concatenated")
eq(openTask.isSafeArgv(argv), true, "argv passes safety check")

-- Mock runner invocation never executes shell strings.
local capturedRun = nil
openTask.openTaskChatPane(nil, { agentId = "omp", threadId = "th-9", cwd = hostileCwd }, {
	runProcess = function(a, cwd, _cb)
		capturedRun = { argv = a, cwd = cwd }
		return true
	end,
})
eq(capturedRun.cwd, hostileCwd, "mock runner received exact cwd")
eq(capturedRun.argv[5], hostileCwd, "mock runner argv keeps cwd separate")

-- 2. commands.register registers three commands with function registrar and table registrar.
local fnSpecs = {}
local reg1 = commands.register(function(spec)
	table.insert(fnSpecs, spec)
end, {
	openMission = function(cx)
		return "mission:" .. tostring(cx and cx.id or "nil")
	end,
	focusNextPendingGate = function(cx)
		return "next:" .. tostring(cx and cx.id or "nil")
	end,
	refreshAnnotations = function(cx)
		return "refresh:" .. tostring(cx and cx.id or "nil")
	end,
})
eq(reg1.count, 3, "registered three commands")
eq(reg1.ids[1], "open_mission", "command 1 id")
eq(reg1.ids[2], "next_pending_gate", "command 2 id")
eq(reg1.ids[3], "refresh_annotations", "command 3 id")
eq(#fnSpecs, 3, "function registrar received 3 specs")
eq(reg1.specs[1].run({ id = "cx1" }), "mission:cx1", "open_mission run delegates with cx")
eq(reg1.specs[2].run({ id = "cx2" }), "next:cx2", "next_pending_gate run delegates with cx")
eq(reg1.specs[3].run({ id = "cx3" }), "refresh:cx3", "refresh_annotations run delegates with cx")

local tableSpecs = {}
commands.register({
	command = function(spec)
		table.insert(tableSpecs, spec)
	end,
}, {})
eq(#tableSpecs, 3, "table registrar .command received 3 specs")

-- 3. annotate: 300 findings trimmed to <=256, UTF-8 safe 2048-byte text cap, unique ids <=128 bytes.
local many = {}
for i = 1, 300 do
	local bigText = string.rep("中🚀a", 1500) -- multi-byte sequence, way over 2048 bytes
	table.insert(many, {
		id = "finding-" .. tostring(i),
		path = "src/dir with space/file_" .. tostring(i) .. ".ts",
		line = i,
		title = "Finding " .. tostring(i) .. "\nwith\tcontrol\x01chars",
		text = bigText .. " finding #" .. tostring(i),
		severity = i % 3 == 0 and "error" or "warning",
	})
end
local source = { kind = "worktree", side = "unstaged" }
local repoRoot = "/Users/tbd/Git/FutuClient1"
local ann = annotate.toAnnotations(many, repoRoot, source)
eq(#ann.notes, 256, "notes capped at 256")
local fileCount = 0
for _ in ann.files do
	fileCount += 1
end
truthy(fileCount <= 512, "files badge map capped <= 512")
eq(ann.repo, repoRoot, "repo guard included")
eq(ann.source, source, "source guard included")
eq(ann.summary, nil, "no non-Tern extra top-level fields in annotate payload")

local seenIds = {}
for i, note in ann.notes do
	truthy(#note.id <= 128 and #note.id > 0, "note id <= 128 bytes")
	truthy(seenIds[note.id] ~= true, "note id unique at index " .. tostring(i))
	seenIds[note.id] = true
	truthy(#note.title <= 200, "title <= 200 bytes")
	truthy(#note.text <= 2048, "text <= 2048 bytes (index " .. tostring(i) .. " len=" .. tostring(#note.text) .. ")")
	truthy(utf8.len(note.text) ~= nil, "text is valid UTF-8 after truncation")
	truthy(string.find(note.title, "%c") == nil and string.find(note.title, "\n") == nil, "title has no control/newline chars")
	eq(annotate.findingIdFromNoteId(note.id), "finding-" .. tostring(i), "note id decodes back to exact findingId")
end

-- 4. Annotation click -> openFinding action with exact findingId (including unicode/special chars).
local specialFid = "finding/线程;$(x)-🚀-42"
local customAnn = annotate.toAnnotations({
	{ id = specialFid, path = "src/a b.ts", line = 12, title = "T", text = "Body" },
}, repoRoot, source)
eq(#customAnn.notes, 1, "one custom note")
local decodedFid = annotate.findingIdFromNoteId(customAnn.notes[1].id)
eq(decodedFid, specialFid, "findingId roundtrips special chars")
local clickAction = annotate.decodeAnnotationClick({ act = "click", id = customAnn.notes[1].id, pane = 42 })
truthy(clickAction ~= nil, "decodeAnnotationClick returns action on click")
eq(clickAction.action, "openFinding", "action is openFinding")
eq(clickAction.findingId, specialFid, "openFinding carries exact findingId")
eq(clickAction.pane, 42, "openFinding carries pane")
eq(annotate.decodeAnnotationClick({ act = "enter", id = customAnn.notes[1].id }), nil, "non-click annotation event ignored")

-- 5. Wrong repo / wrong source / outdated / invalid guard params are never emitted.
local guarded = {
	{ id = "ok-1", repo = repoRoot, source = { kind = "worktree", side = "unstaged" }, path = "src/ok.ts", line = 10, title = "ok", text = "ok text" },
	{ id = "wrong-repo", repo = "/Users/tbd/Git/FutuClient2", path = "src/wrongrepo.ts", line = 10, title = "bad", text = "bad" },
	{ id = "wrong-side", source = { kind = "worktree", side = "staged" }, path = "src/wrongside.ts", line = 11, title = "bad", text = "bad" },
	{ id = "wrong-kind", source = { kind = "commit", commit = "abc" }, path = "src/wrongkind.ts", line = 12, title = "bad", text = "bad" },
	{ id = "outdated", outdated = true, path = "src/outdated.ts", line = 13, title = "old", text = "old" },
	{ id = "traversal", path = "../outside.ts", line = 14, title = "bad", text = "bad" },
	{ id = "zero-line", path = "src/zero.ts", line = 0, title = "bad", text = "bad" },
	{ id = "float-line", path = "src/float.ts", line = 1.5, title = "bad", text = "bad" },
	{ id = "inf-line", path = "src/inf.ts", line = math.huge, title = "bad", text = "bad" },
	{ id = "nul-path", path = "src/bad\0file.ts", line = 16, title = "bad", text = "bad" },
	{ id = "outside-abs", path = "/Users/tbd/Git/FutuClient2/other.ts", line = 15, title = "bad", text = "bad" },
}
local gAnn = annotate.toAnnotations(guarded, repoRoot, source)
eq(#gAnn.notes, 1, "only matching repo/source non-outdated valid line note kept")
eq(annotate.findingIdFromNoteId(gAnn.notes[1].id), "ok-1", "only ok-1 kept")

local badRepoGuard = annotate.toAnnotations(guarded, "relative/not-absolute", source)
eq(#badRepoGuard.notes, 0, "relative repoRoot guard rejected cleanly")
eq(badRepoGuard.repo, nil, "invalid repoRoot not forwarded")
local badSourceGuard = annotate.toAnnotations(guarded, repoRoot, { side = "unstaged" })
eq(#badSourceGuard.notes, 0, "source without kind rejected")
eq(badSourceGuard.source, nil, "invalid source not forwarded")

-- Absolute path inside repoRoot normalizes to repo-relative path; absolute outside is rejected.
local normAnn = annotate.toAnnotations({
	{ id = "abs-in", path = repoRoot .. "/src/abs.ts", line = 5, title = "abs", text = "ok" },
	{ id = "abs-out", path = "/etc/passwd", line = 1, title = "abs", text = "bad" },
}, repoRoot, source)
eq(#normAnn.notes, 1, "only in-repo absolute path accepted")
eq(normAnn.notes[1].path, "src/abs.ts", "absolute path normalized to repo-relative path")

-- 6. Tern real cx / namespaces / Awaitable are mlua UserData: guards must accept userdata.
local windowBridge = require("../src/window-bridge")
local openCockpit = require("../window/open-cockpit")

local function makeUd(fields)
	local u = newproxy(true)
	local mt = getmetatable(u)
	mt.__index = fields
	mt.__tostring = function()
		return "mock-ud"
	end
	return u
end

local awaitableUd = makeUd({
	next = function(self, cb)
		cb({ tasks = { { id = "ud-task-1", status = "running" } }, gates = {} }, nil)
		return self
	end,
})
local hostsUd = makeUd({
	send = function(_self, _host, _data, _opts)
		return awaitableUd
	end,
})
local cxUd = makeUd({ hosts = hostsUd })

local gotAnswer = nil
local sendOk = windowBridge.sendToHost(cxUd, { op = "workstation.mission_summary" }, function(answer, _err)
	gotAnswer = answer
end, 1000)
eq(sendOk, true, "sendToHost accepts userdata cx and userdata hosts namespace")
truthy(gotAnswer ~= nil and gotAnswer.tasks ~= nil, "sendToHost resolves awaitable userdata via :next")
eq(gotAnswer.tasks[1].id, "ud-task-1", "userdata bridge roundtrip delivers task payload")

local launchArgv = openCockpit.buildPaneLaunchArgs({
	ternExe = "/Applications/Tern.app/Contents/MacOS/tern",
	entryScript = "/abs/mission-entry.js",
	paneKind = "mission",
	cwd = "/tmp",
	socketPath = "/tmp/workstation-test.sock",
})
local sawSock = false
for i, a in launchArgv do
	if a == "--socket" and launchArgv[i + 1] == "/tmp/workstation-test.sock" then
		sawSock = true
	end
end
eq(sawSock, true, "buildPaneLaunchArgs forwards --socket after --kind")

-- 6. Shared window process-adapter routes open-cockpit and open-task without touching global tern.process.run.
do
	local processAdapter = require("../window/process-adapter")
	local recorded = {}
	local adapter = processAdapter.create({
		getenv = function(k)
			if k == "WORKSTATION_TERN_BIN" then
				return "/custom/bin/tern"
			end
			return nil
		end,
		processRun = function(argv, runOpts, cb)
			table.insert(recorded, { argv = argv, opts = runOpts })
			if cb then
				cb({ status = 0, stdout = "", stderr = "" }, nil)
			end
			return true
		end,
	})
	eq(adapter.resolveTernExe(nil), "/custom/bin/tern", "processAdapter resolves WORKSTATION_TERN_BIN")

	local cockpitStatus = nil
	openCockpit.openCockpit(nil, {
		ternExe = "/custom/bin/tern",
		entryScript = "/abs/cockpit.js",
		paneKind = "cockpit",
		cwd = "/tmp/ws",
		onResult = function(ok, status)
			cockpitStatus = { ok = ok, status = status }
		end,
	}, { processAdapter = adapter })
	eq(#recorded, 1, "openCockpit routes process launch through injected processAdapter")
	eq(recorded[1].opts.cwd, "/tmp/ws", "openCockpit passes cwd in runOpts")
	truthy(cockpitStatus ~= nil and cockpitStatus.ok == true and cockpitStatus.status == 0, "openCockpit forwards adapter callback status")

	local taskStatus = nil
	openTask.openTaskChatPane(nil, {
		ternExe = "/custom/bin/tern",
		agentId = "omp",
		cwd = "/tmp/ws-task",
	}, { processAdapter = adapter }, function(ok, status)
		taskStatus = { ok = ok, status = status }
	end)
	eq(#recorded, 2, "openTaskChatPane routes process launch through injected processAdapter")
	eq(recorded[2].opts.cwd, "/tmp/ws-task", "openTaskChatPane passes cwd in runOpts")
	truthy(taskStatus ~= nil and taskStatus.ok == true and taskStatus.status == 0, "openTaskChatPane forwards adapter callback status")
end

return { ok = true }
