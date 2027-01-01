--!nonstrict
-- Unit spec for MR model reducer, views-mr native token binding and actions-mr intents.
-- Run via: python3 clients/tern-plugin/scripts/verify.py --unit tests/mr_spec.luau

local mrModel = require("../mr/model-mr")
local viewsMr = require("../mr/views-mr")
local actionsMr = require("../mr/actions-mr")

local function eq(a, b, label)
	if a ~= b then
		error("MR_SPEC_EQ [" .. tostring(label) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("MR_SPEC_TRUTHY [" .. tostring(label) .. "] falsy", 2)
	end
end

local function makeRecorder()
	local nodes = {}
	local order = {}
	local embeds = {}
	local binds = {}
	local function ensure(key)
		key = tostring(key)
		if nodes[key] == nil then
			nodes[key] = { key = key, parent = "", tag = "div", children = {}, attrs = {}, text = nil }
			table.insert(order, key)
		end
		return nodes[key]
	end
	local ui = {}
	function ui.el(key, parent, tag)
		key = tostring(key)
		local n = ensure(key)
		n.parent = tostring(parent or "")
		n.tag = tostring(tag or "div")
		local p = nodes[n.parent]
		if p ~= nil then
			local found = false
			for _, c in ipairs(p.children) do
				if c == key then
					found = true
				end
			end
			if not found then
				table.insert(p.children, key)
			end
		end
	end
	function ui.text(key, text)
		ensure(key).text = tostring(text)
	end
	function ui.classes(key, cls)
		ensure(key).classes = tostring(cls)
	end
	function ui.attr(key, name, value)
		ensure(key).attrs[tostring(name)] = tostring(value)
	end
	function ui.bind(key, ev)
		binds[tostring(key)] = tostring(ev)
		table.insert(binds, { key = tostring(key), ev = tostring(ev) })
	end
	function ui.embed(key, kind, token)
		local n = ensure(key)
		n.embed = { kind = tostring(kind), token = tostring(token) }
		table.insert(embeds, { key = tostring(key), kind = tostring(kind), token = tostring(token) })
	end
	function ui.send() end
	function ui.remove(key)
		nodes[tostring(key)] = nil
	end
	return {
		ui = ui,
		nodes = nodes,
		embeds = embeds,
		binds = binds,
		assertTextLeaf = function()
			for _, k in ipairs(order) do
				local n = nodes[k]
				if n and n.text ~= nil then
					eq(#n.children, 0, "text node has no children: " .. k)
				end
			end
		end,
	}
end

-- 1. Reducer state management is pure and tracks selectedMrIid / selectedDiffFile / ciExpanded / findingActionMenuFor.
local s0 = mrModel.init({})
eq(s0.ciExpanded, false, "initial ciExpanded false")
local s1 = mrModel.reduce(s0, { type = "select_mr", mrIid = 12 })
eq(s1.selectedMrIid, 12, "selectedMrIid set")
eq(s0.selectedMrIid, nil, "input state not mutated")

local s2 = mrModel.reduce(s1, { type = "diff_file_selected", path = "Sources/A.swift" })
eq(s2.selectedDiffFile, "Sources/A.swift", "selectedDiffFile set")
local s3 = mrModel.reduce(s2, { type = "toggle_ci" })
eq(s3.ciExpanded, true, "ciExpanded toggled true")
local s3b = mrModel.reduce(s3, { type = "toggle_ci" })
eq(s3b.ciExpanded, false, "ciExpanded toggled false")
local s4 = mrModel.reduce(s2, { type = "open_finding_actions", findingId = "F-1" })
eq(s4.findingActionMenuFor, "F-1", "findingActionMenuFor set")
local s5 = mrModel.reduce(s4, { type = "close_finding_actions" })
eq(s5.findingActionMenuFor, nil, "findingActionMenuFor cleared")
local s6 = mrModel.reduce(s2, { type = "select_mr", mrIid = 99 })
eq(s6.selectedMrIid, 99, "second MR selected")
eq(s6.selectedDiffFile, nil, "switching MR clears selectedDiffFile")

-- 2. Switching between two files yields distinct embed tokens mapping to correct patch in model.nativeLeaves.
local patchA = "diff --git a/A.swift b/A.swift\n+let a = 1\n"
local patchB = "diff --git a/B.swift b/B.swift\n+let b = 2\n"
local tokA = mrModel.resolveNativeToken({ newPath = "A.swift" }, 1, {})
local tokB = mrModel.resolveNativeToken({ newPath = "B.swift" }, 2, {})
truthy(tokA ~= tokB, "different files get different tokens")

local baseModel = {
	activeTab = "mr",
	mrs = { { iid = 7, title = "Feature A" }, { iid = 8, title = "Feature B" } },
	files = {
		{ newPath = "A.swift", status = "modified", patch = patchA, nativeToken = tokA },
		{ newPath = "B.swift", status = "modified", patch = patchB, nativeToken = tokB },
	},
	nativeLeaves = {
		[tokA] = { kind = "diff", text = patchA },
		[tokB] = { kind = "diff", text = patchB },
	},
	selectedMrIid = 7,
	selectedDiffFile = "A.swift",
	ciExpanded = true,
	ciJobs = { { id = 1, name = "ios-build", status = "success" }, { id = 2, name = "lint", status = "manual" } },
	findings = {
		{ findingId = "F-1", severity = "high", title = "Retain cycle", path = "A.swift", line = 3 },
		{ findingId = "F-2", severity = "low", title = "Old style issue", outdatedPosition = true, line = 9 },
	},
	discussions = {
		{ id = "D-cur", body = "Current line comment", line = 4, path = "A.swift", outdatedPosition = false },
		{ id = "D-old", body = "Old discussion", outdatedPosition = true },
	},
}

local recA = makeRecorder()
local resA = viewsMr.renderMrTab(recA.ui, baseModel, { mrModel = mrModel })
eq(resA.embedToken, tokA, "selected file A embed token")
truthy(#recA.embeds >= 1, "ui.embed called for selected file A")
eq(recA.embeds[#recA.embeds].kind, "native", "embed kind native")
eq(recA.embeds[#recA.embeds].token, tokA, "embed token A")
eq(recA.nodes["mr-native-embed"].text, nil, "native embed element has no text content")
eq(recA.embeds[#recA.embeds].token and baseModel.nativeLeaves[recA.embeds[#recA.embeds].token].text, patchA, "token A resolves to patch A")

local modelB = mrModel.reduce(baseModel, { type = "diff_file_selected", path = "B.swift" })
modelB.nativeLeaves = baseModel.nativeLeaves
modelB.mrs = baseModel.mrs
modelB.files = baseModel.files
modelB.findings = baseModel.findings
modelB.discussions = baseModel.discussions
modelB.ciJobs = baseModel.ciJobs

local recB = makeRecorder()
local resB = viewsMr.renderMrTab(recB.ui, modelB, { mrModel = mrModel })
eq(resB.embedToken, tokB, "selected file B embed token")
truthy(resB.embedToken ~= resA.embedToken, "embed token differs after switching files")
eq(baseModel.nativeLeaves[recB.embeds[#recB.embeds].token].text, patchB, "token B resolves to patch B")
recA.assertTextLeaf()
recB.assertTextLeaf()

-- 2b. viewsMr delegates token resolution to injected mrModel (single-line file.token used, multi-line ignored, missing deps fails fast).
do
	local singleLineFile = { newPath = "Single.swift", token = "custom-single-line-tok" }
	local multiLineFile = { newPath = "Multi.swift", token = "line1\nline2" }
	local tokModel = {
		activeTab = "mr",
		selectedMrIid = 7,
		selectedDiffFile = "Single.swift",
		files = { singleLineFile, multiLineFile },
	}
	local recTok = makeRecorder()
	local resTok = viewsMr.renderMrTab(recTok.ui, tokModel, { mrModel = mrModel })
	eq(resTok.tokensByFile["Single.swift"], mrModel.resolveNativeToken(singleLineFile, 1, tokModel), "views-mr resolves single-line file.token identically to model-mr")
	eq(resTok.tokensByFile["Single.swift"], "custom-single-line-tok", "single-line file.token preserved")
	eq(resTok.embedToken, "custom-single-line-tok", "embed token uses single-line file.token")
	eq(resTok.tokensByFile["Multi.swift"], mrModel.resolveNativeToken(multiLineFile, 2, tokModel), "views-mr ignores multi-line file.token identically to model-mr")
	eq(resTok.tokensByFile["Multi.swift"], mrModel.nativeTokenForFile(multiLineFile, 2), "multi-line file.token falls back to nativeTokenForFile")
	eq(viewsMr.nativeTokenForFile, nil, "views-mr no longer exports duplicate nativeTokenForFile")
	eq(viewsMr.resolveNativeToken, nil, "views-mr no longer exports duplicate resolveNativeToken")

	local okMissing, errMissing = pcall(function()
		viewsMr.renderMrTab(makeRecorder().ui, tokModel, {})
	end)
	eq(okMissing, false, "renderMrTab fails fast when deps.mrModel is missing")
	truthy(string.find(tostring(errMissing), "mrModel", 1, true) ~= nil, "missing mrModel error mentions mrModel")
end

-- Outdated discussion has list entry but NO data-line jump action and NO reply button.
local oldDiscNode = recB.nodes["mr-discussion:D-old"]
truthy(oldDiscNode ~= nil, "outdated discussion rendered in list")
eq(oldDiscNode.attrs["data-line"], nil, "outdated discussion has no line attribute")
eq(recB.nodes["mr-reply:D-old"], nil, "outdated discussion has no reply-to-line action button")
eq(recB.nodes["mr-discussion:D-cur"].attrs["data-line"], "4", "current discussion has line attribute")

-- Outdated finding marked outdated and does not emit line jump action.
local oldFinding = recB.nodes["mr-finding:F-2"]
eq(oldFinding.attrs["data-outdated"], "true", "outdated finding marked data-outdated")

-- 3. actions-mr maps clicks to the 4 structured Core intents (reply requires confirmation).
local openIntent = actionsMr.mapButtonClick({ key = "mr-open-native-review", ev = "click", path = "A.swift" }, { selectedMrIid = 7, repoRoot = "/tmp/repo", mergeBaseSha = "base1", headSha = "head1" })
eq(openIntent.intent, "open_native_review", "open_native_review intent name")
eq(openIntent.mrIid, 7, "open_native_review carries mrIid")
eq(openIntent.path, "A.swift", "open_native_review carries path")
eq(openIntent.source.kind, "range", "open_native_review source kind range")
eq(openIntent.source.oldest, "base1", "range oldest = mergeBaseSha")
eq(openIntent.source.newest, "head1", "range newest = headSha")

local adopt = actionsMr.mapButtonClick({ key = "mr-adopt:F-1", ev = "click" }, { selectedMrIid = 7 })
eq(adopt.intent, "adopt_finding", "adopt_finding intent")
eq(adopt.findingId, "F-1", "adopt finding id")

local reply = actionsMr.mapButtonClick({ key = "mr-reply:D-cur", ev = "click" }, { selectedMrIid = 7 })
eq(reply.intent, "reply_mr_discussion", "reply_mr_discussion intent")
eq(reply.discussionId, "D-cur", "reply discussion id")
eq(reply.requiresConfirmation, true, "reply requires confirmation")
eq(reply.confirm, true, "reply confirm flag")
local confirmedReply = actionsMr.confirmReplyIntent(reply)
eq(confirmedReply.requiresConfirmation, false, "confirmed reply no longer pending confirmation")
eq(confirmedReply.confirmed, true, "confirmed flag set")

local dismiss = actionsMr.mapButtonClick({ key = "mr-dismiss:F-1", ev = "click" }, { selectedMrIid = 7 })
eq(dismiss.intent, "dismiss_finding", "dismiss_finding intent")
eq(dismiss.findingId, "F-1", "dismiss finding id")

-- Direct action helpers also match card signatures.
eq(actionsMr.openNativeReview("src/x.swift", { mrIid = 3 }).path, "src/x.swift", "openNativeReview positional path")
eq(actionsMr.adoptFinding("F-9", { mrIid = 3 }).findingId, "F-9", "adoptFinding positional id")
eq(actionsMr.replyMrDiscussion("D-9", "hello", { mrIid = 3 }).body, "hello", "replyMrDiscussion body")
eq(actionsMr.dismissFinding("F-9").intent, "dismiss_finding", "dismissFinding helper")

-- 4. Project selection reducer & Chinese UI copy without stub actions or unsupported controls.
do
	local ps0 = mrModel.init({})
	local ps1 = mrModel.reduce(ps0, { type = "select_project", projectId = 42 })
	eq(ps1.selectedProjectId, "42", "select_project stores string selectedProjectId")
	local ps2 = mrModel.reduce(ps1, { type = "select_mr", mrIid = 7 })
	local ps3 = mrModel.reduce(ps2, { type = "select_project", projectId = 99 })
	eq(ps3.selectedProjectId, "99", "switching project updates selectedProjectId")
	eq(ps3.selectedMrIid, nil, "switching project clears selectedMrIid")
	eq(ps3.selectedDiffFile, nil, "switching project clears selectedDiffFile")

	local recCn = makeRecorder()
	viewsMr.renderMrTab(recCn.ui, {
		projects = { { id = 42, name = "workstation", pathWithNamespace = "team/workstation", webUrl = "https://gitlab.example.com/team/workstation" } },
		selectedProjectId = "42",
		mrs = { { iid = 7, title = "修复登录问题", state = "opened", sourceBranch = "fix/login", targetBranch = "main", author = "alice", webUrl = "https://gitlab.example.com/team/workstation/-/merge_requests/7" } },
		selectedMrIid = 7,
		files = {},
		ciJobs = {},
		findings = {},
		discussions = { { id = "D-1", body = "请确认边界条件", line = 10, path = "a.luau" } },
		mrError = nil,
		mrNotice = "",
	}, { mrModel = mrModel })
	eq(recCn.nodes["mr-page-title"].text, "合并请求", "page title is Chinese")
	eq(recCn.nodes["mr-projects-title"].text, "GitLab 项目 (1)", "projects heading is Chinese")
	eq(recCn.nodes["mr-list-title"].text, "合并请求 (1)", "MR list heading is Chinese")
	eq(recCn.nodes["mr-files-title"].text, "变更文件 (0)", "changed files heading is Chinese")
	eq(recCn.nodes["mr-diff-empty"].text, "请选择文件以查看变更内容。", "diff empty state is Chinese")
	eq(recCn.nodes["mr-open-browser"].text, "在浏览器中打开 MR", "browser handoff button is Chinese")
	eq(recCn.nodes["mr-open-native-review"], nil, "stub Open native review button removed")
	eq(recCn.nodes["mr-ci-section"], nil, "pipeline section hidden when no ciJobs")
	eq(recCn.nodes["mr-reply:D-1"], nil, "discussion reply button hidden until workstation-server supports it")
	recCn.assertTextLeaf()
end

-- 5. MR host controller live gitlab.* RPC wiring, error surfacing, project switching, and browser handoff.
do
	local mrController = require("../mr/controller-mr")

	local function makeMrState()
		return {
			mrPanel = mrModel.init({}),
			mrData = { projects = {}, config = nil, mrs = {}, files = {}, nativeLeaves = {}, ciJobs = {}, discussions = {}, findings = {} },
			mrNotice = "",
			mrError = nil,
			mrLoading = false,
		}
	end

	-- 5a. Happy path: getConfig -> listProjects -> listMrs -> getMr + getMrDiff (zero mr.* calls).
	local calls = {}
	local kvStore = {}
	local openedUrls = {}
	local renders = 0
	local mockBridge = {
		request = function(_self, method, params, cb)
			table.insert(calls, { method = method, params = params })
			if string.sub(method, 1, 3) == "mr." then
				error("FORBIDDEN legacy RPC called: " .. method)
			end
			if method == "gitlab.getConfig" then
				cb({ baseUrl = "https://gitlab.example.com", hasToken = true, tokenSource = "env_or_config" }, nil)
			elseif method == "gitlab.listProjects" then
				cb({
					projects = {
						{ id = 101, name = "app", pathWithNamespace = "org/app", webUrl = "https://gitlab.example.com/org/app" },
						{ id = 202, name = "srv", pathWithNamespace = "org/srv", webUrl = "https://gitlab.example.com/org/srv" },
					},
				}, nil)
			elseif method == "gitlab.listMrs" then
				eq(type(params.projectId), "string", "gitlab.listMrs projectId must be string")
				if params.projectId == "101" then
					cb({ mrs = { { iid = 15, title = "重构路由", state = "opened", webUrl = "https://gitlab.example.com/org/app/-/merge_requests/15" } } }, nil)
				else
					cb({ mrs = { { iid = 28, title = "优化缓存", state = "opened", webUrl = "https://gitlab.example.com/org/srv/-/merge_requests/28" } } }, nil)
				end
			elseif method == "gitlab.getMr" then
				eq(type(params.projectId), "string", "gitlab.getMr projectId must be string")
				eq(type(params.iid), "number", "gitlab.getMr iid must be number")
				cb({
					iid = params.iid,
					title = params.iid == 15 and "重构路由" or "优化缓存",
					state = "opened",
					sourceBranch = "feat/x",
					targetBranch = "main",
					author = "bob",
					sha = "abc1234",
					webUrl = "https://gitlab.example.com/org/app/-/merge_requests/" .. tostring(params.iid),
				}, nil)
			elseif method == "gitlab.getMrDiff" then
				eq(type(params.projectId), "string", "gitlab.getMrDiff projectId must be string")
				eq(type(params.iid), "number", "gitlab.getMrDiff iid must be number")
				cb({
					files = {
						{ path = "src/router.rs", oldPath = "src/router.rs", status = "modified", oldContent = "old\n", newContent = "new\n", additions = 1, deletions = 1 },
					},
					count = 1,
				}, nil)
			else
				cb(nil, { code = "METHOD_NOT_FOUND", message = "unknown " .. method })
			end
		end,
	}
	local deps = {
		bridge = mockBridge,
		scheduleRender = function() renders += 1 end,
		getKv = function(k) return kvStore[k] end,
		setKv = function(k, v) kvStore[k] = v end,
		openUrl = function(url) table.insert(openedUrls, url) end,
	}
	local st = makeMrState()
	mrController.refreshMrFromCore(st, {}, deps)
	eq(st.mrError, nil, "happy path has no mrError")
	eq(st.mrLoading, false, "mrLoading cleared after completion")
	eq(st.mrPanel.selectedProjectId, "101", "first project auto-selected")
	eq(kvStore["mr.selectedProjectId"], "101", "selectedProjectId persisted to kv")
	eq(st.mrPanel.selectedMrIid, 15, "first MR auto-selected")
	eq(#st.mrData.files, 1, "diff files loaded via gitlab.getMrDiff")
	eq(st.mrData.files[1].newPath, "src/router.rs", "path normalized to newPath")
	local tok = st.mrData.files[1].nativeToken
	truthy(type(st.mrData.nativeLeaves[tok]) == "table" and string.find(st.mrData.nativeLeaves[tok].text, "+new", 1, true) ~= nil, "nativeLeaves populated from DiffFileEntry")

	-- Switching project fetches gitlab.listMrs with new projectId.
	local handledProj = mrController.handleMrHostEvent(st, "mr-panel", "select_project", "202", {}, deps)
	eq(handledProj, true, "select_project handled")
	eq(st.mrPanel.selectedProjectId, "202", "project switched to 202")
	eq(kvStore["mr.selectedProjectId"], "202", "new projectId persisted")
	eq(st.mrPanel.selectedMrIid, 28, "new project MR auto-selected")

	-- Browser handoff opens webUrl instead of stub notice.
	local handledOpen = mrController.handleMrHostEvent(st, "mr-panel", "open_browser", "", {}, deps)
	eq(handledOpen, true, "open_browser handled")
	eq(#openedUrls, 1, "openUrl invoked once")
	eq(openedUrls[1], "https://gitlab.example.com/org/app/-/merge_requests/28", "opened MR webUrl")

	-- 5b. Unconfigured GitLab (hasToken = false) surfaces Chinese setup message without calling listProjects.
	local uncfgCalls = {}
	local uncfgBridge = {
		request = function(_self, method, _params, cb)
			table.insert(uncfgCalls, method)
			if method == "gitlab.getConfig" then
				cb({ baseUrl = "https://gitlab.com", hasToken = false, tokenSource = "none" }, nil)
			else
				error("should not call " .. method .. " when hasToken=false")
			end
		end,
	}
	local stUncfg = makeMrState()
	mrController.refreshMrFromCore(stUncfg, {}, { bridge = uncfgBridge, scheduleRender = function() end })
	eq(#uncfgCalls, 1, "only gitlab.getConfig called when unconfigured")
	truthy(type(stUncfg.mrError) == "string" and string.find(stUncfg.mrError, "Token", 1, true) ~= nil, "Chinese Token setup guidance surfaced")

	-- 5c. RPC failure surfaces Chinese error message instead of swallowing silently.
	local errBridge = {
		request = function(_self, method, _params, cb)
			if method == "gitlab.getConfig" then
				cb({ baseUrl = "https://gitlab.com", hasToken = true, tokenSource = "env_or_config" }, nil)
			elseif method == "gitlab.listProjects" then
				cb(nil, { code = "GITLAB_API_ERROR", message = "GitLab HTTP 401" })
			end
		end,
	}
	local stErr = makeMrState()
	mrController.refreshMrFromCore(stErr, {}, { bridge = errBridge, scheduleRender = function() end })
	truthy(type(stErr.mrError) == "string" and string.find(tostring(stErr.mrError), "401", 1, true) ~= nil, "RPC 401 error surfaced on state.mrError")
	truthy(string.find(tostring(stErr.mrError or ""), "鉴权失败", 1, true) ~= nil, "error message localized to Chinese")
	eq(stErr.mrLoading, false, "mrLoading cleared on error")
end

-- 6. Parallel MR tab RPC wave harness, latency measurement, reconciliation, and generation safety.
do
	local mrController = require("../mr/controller-mr")
	local SIMULATED_RPC_MS = 150
	local BASELINE_REMOTE_WAVES = 3
	local BASELINE_LATENCY_MS = BASELINE_REMOTE_WAVES * SIMULATED_RPC_MS

	local function makeMrState(initialPanel)
		return {
			mrPanel = mrModel.init(initialPanel or {}),
			mrData = { projects = {}, config = nil, mrs = {}, files = {}, nativeLeaves = {}, ciJobs = {}, discussions = {}, findings = {} },
			mrNotice = "",
			mrError = nil,
			mrLoading = false,
		}
	end

	local function hasMethod(methods, target)
		for _, m in ipairs(methods) do
			if m == target then
				return true
			end
		end
		return false
	end

	local function makeWaveBridge(responder)
		local queue = {}
		local allRequests = {}
		local waves = {}
		local remoteWaves = 0

		local bridge = {
			request = function(_self, method, params, cb)
				if string.sub(method, 1, 3) == "mr." then
					error("FORBIDDEN legacy RPC called: " .. method)
				end
				local entry = {
					method = method,
					params = params or {},
					cb = cb,
					delivered = false,
				}
				table.insert(queue, entry)
				table.insert(allRequests, entry)
			end,
		}

		local function deliverEntry(entry)
			if entry.delivered then
				return
			end
			entry.delivered = true
			local res, err = responder(entry.method, entry.params)
			entry.cb(res, err)
		end

		local function takeWave()
			local waveEntries = queue
			queue = {}
			if #waveEntries == 0 then
				return nil
			end
			local methods = {}
			local isRemote = false
			for _, e in ipairs(waveEntries) do
				table.insert(methods, e.method)
				if e.method ~= "gitlab.getConfig" then
					isRemote = true
				end
			end
			if isRemote then
				remoteWaves += 1
			end
			local rec = { isRemote = isRemote, methods = methods, entries = waveEntries }
			table.insert(waves, rec)
			return rec
		end

		local function flushNextWave()
			local rec = takeWave()
			if rec == nil then
				return nil
			end
			for _, e in ipairs(rec.entries) do
				deliverEntry(e)
			end
			return rec
		end

		local function flushAll()
			local safety = 0
			while #queue > 0 do
				safety += 1
				if safety > 20 then
					error("MR_SPEC wave bridge exceeded max waves")
				end
				flushNextWave()
			end
			return {
				waves = waves,
				remoteWaves = remoteWaves,
				simulatedLatencyMs = remoteWaves * SIMULATED_RPC_MS,
				baselineRemoteWaves = BASELINE_REMOTE_WAVES,
				baselineLatencyMs = BASELINE_LATENCY_MS,
				savedLatencyMs = BASELINE_LATENCY_MS - (remoteWaves * SIMULATED_RPC_MS),
			}
		end

		return {
			bridge = bridge,
			queue = function() return queue end,
			allRequests = allRequests,
			waves = waves,
			takeWave = takeWave,
			deliverEntry = deliverEntry,
			flushNextWave = flushNextWave,
			flushAll = flushAll,
		}
	end

	local function defaultResponder(method, params)
		if method == "gitlab.getConfig" then
			return { baseUrl = "https://gitlab.example.com", hasToken = true, tokenSource = "env_or_config" }, nil
		elseif method == "gitlab.listProjects" then
			return {
				projects = {
					{ id = 101, name = "app", pathWithNamespace = "org/app", webUrl = "https://gitlab.example.com/org/app" },
					{ id = 202, name = "srv", pathWithNamespace = "org/srv", webUrl = "https://gitlab.example.com/org/srv" },
				},
			}, nil
		elseif method == "gitlab.listMrs" then
			eq(type(params.projectId), "string", "wave gitlab.listMrs projectId must be string")
			if params.projectId == "101" then
				return {
					mrs = {
						{ iid = 15, title = "重构路由", state = "opened", webUrl = "https://gitlab.example.com/org/app/-/merge_requests/15" },
						{ iid = 16, title = "新增指标", state = "opened", webUrl = "https://gitlab.example.com/org/app/-/merge_requests/16" },
					},
				}, nil
			elseif params.projectId == "202" then
				return {
					mrs = {
						{ iid = 28, title = "优化缓存", state = "opened", webUrl = "https://gitlab.example.com/org/srv/-/merge_requests/28" },
					},
				}, nil
			end
			return nil, { code = "GITLAB_API_ERROR", message = "GitLab HTTP 404 Project Not Found" }
		elseif method == "gitlab.getMr" then
			eq(type(params.projectId), "string", "wave gitlab.getMr projectId must be string")
			eq(type(params.iid), "number", "wave gitlab.getMr iid must be number")
			if (params.projectId == "101" and (params.iid == 15 or params.iid == 16)) or (params.projectId == "202" and params.iid == 28) then
				local title = if params.iid == 15 then "重构路由" elseif params.iid == 16 then "新增指标" else "优化缓存"
				return {
					iid = params.iid,
					title = title,
					state = "opened",
					sourceBranch = "feat/mr-" .. tostring(params.iid),
					targetBranch = "main",
					author = "bob",
					sha = "sha-" .. tostring(params.iid),
					webUrl = "https://gitlab.example.com/org/app/-/merge_requests/" .. tostring(params.iid),
				}, nil
			end
			return nil, { code = "GITLAB_API_ERROR", message = "GitLab HTTP 404 MR Not Found" }
		elseif method == "gitlab.getMrDiff" then
			eq(type(params.projectId), "string", "wave gitlab.getMrDiff projectId must be string")
			eq(type(params.iid), "number", "wave gitlab.getMrDiff iid must be number")
			if (params.projectId == "101" and (params.iid == 15 or params.iid == 16)) or (params.projectId == "202" and params.iid == 28) then
				local path = if params.iid == 15 then "src/router.rs" elseif params.iid == 16 then "src/metrics.rs" else "src/cache.rs"
				return {
					files = {
						{ path = path, oldPath = path, status = "modified", oldContent = "old\n", newContent = "new-" .. tostring(params.iid) .. "\n", additions = 1, deletions = 1 },
					},
					baseSha = "base-" .. tostring(params.iid),
					headSha = "head-" .. tostring(params.iid),
					count = 1,
				}, nil
			end
			return nil, { code = "GITLAB_API_ERROR", message = "GitLab HTTP 404 Diff Not Found" }
		end
		return nil, { code = "METHOD_NOT_FOUND", message = "unknown " .. tostring(method) }
	end

	-- 6a. Before-and-after measurement harness: cold start, saved-project startup (KV & block state), and MR tab revisit.
	-- Cold start: 3 remote waves (450 ms)
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = {}
		local st = makeMrState({})
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		local report = wb.flushAll()
		eq(report.remoteWaves, 3, "cold start completes in 3 remote waves")
		eq(report.simulatedLatencyMs, 450, "cold start simulated latency is 450 ms")
		eq(st.mrLoading, false, "cold start clears mrLoading")
		eq(st.mrError, nil, "cold start has no mrError")
		eq(st.mrPanel.selectedProjectId, "101", "cold start selects first project")
		eq(st.mrPanel.selectedMrIid, 15, "cold start selects first MR")
		eq(st.mrData.files[1].newPath, "src/router.rs", "cold start loads diff file")
	end

	-- Saved-project startup (KV): 2 remote waves (300 ms); listProjects + listMrs share remote wave 1.
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "101" }
		local st = makeMrState({})
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		local localWave = wb.flushNextWave()
		truthy(localWave ~= nil and localWave.isRemote == false and #localWave.methods == 1 and localWave.methods[1] == "gitlab.getConfig", "saved-project KV starts with local getConfig wave")
		local remoteWave1 = wb.flushNextWave()
		truthy(remoteWave1 ~= nil and remoteWave1.isRemote == true, "saved-project KV has remote wave 1")
		eq(#remoteWave1.methods, 2, "saved-project KV wave 1 dispatches 2 RPCs in parallel")
		truthy(hasMethod(remoteWave1.methods, "gitlab.listProjects"), "saved-project KV wave 1 includes gitlab.listProjects")
		truthy(hasMethod(remoteWave1.methods, "gitlab.listMrs"), "saved-project KV wave 1 includes gitlab.listMrs")
		eq(st.mrLoading, true, "saved-project KV keeps mrLoading true while detail wave is pending")
		local report = wb.flushAll()
		eq(report.remoteWaves, 2, "saved-project KV completes in 2 remote waves")
		eq(report.simulatedLatencyMs, 300, "saved-project KV simulated latency drops from 450 ms to 300 ms")
		eq(report.savedLatencyMs, 150, "saved-project KV saves 150 ms vs sequential baseline")
		eq(st.mrLoading, false, "saved-project KV clears mrLoading after wave 2")
		eq(st.mrError, nil, "saved-project KV has no mrError")
		eq(st.mrPanel.selectedProjectId, "101", "saved-project KV preserves selectedProjectId")
		eq(st.mrPanel.selectedMrIid, 15, "saved-project KV selects first MR")
		eq(st.mrData.files[1].newPath, "src/router.rs", "saved-project KV loads diff file")
	end

	-- Saved-project startup (block state): 2 remote waves (300 ms).
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = {}
		local st = makeMrState({ selectedProjectId = "202" })
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		local report = wb.flushAll()
		eq(report.remoteWaves, 2, "saved-project block state completes in 2 remote waves")
		eq(report.simulatedLatencyMs, 300, "saved-project block state simulated latency is 300 ms")
		eq(st.mrPanel.selectedProjectId, "202", "saved-project block state keeps project 202")
		eq(st.mrPanel.selectedMrIid, 28, "saved-project block state selects MR 28")
		eq(st.mrData.files[1].newPath, "src/cache.rs", "saved-project block state loads project 202 diff")
		eq(st.mrLoading, false, "saved-project block state clears mrLoading")
	end

	-- MR tab revisit (selectedProjectId + numeric selectedMrIid): 1 remote wave (150 ms); mrLoading stays true until all 4 finish.
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "101" }
		local st = makeMrState({ selectedProjectId = "101", selectedMrIid = 15 })
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		local localWave = wb.flushNextWave()
		truthy(localWave ~= nil and localWave.isRemote == false and localWave.methods[1] == "gitlab.getConfig", "revisit starts with local getConfig")
		local remoteWave1 = wb.takeWave()
		truthy(remoteWave1 ~= nil and remoteWave1.isRemote == true, "revisit dispatches remote wave 1")
		eq(#remoteWave1.methods, 4, "revisit wave 1 dispatches all 4 GitLab RPCs in parallel")
		truthy(hasMethod(remoteWave1.methods, "gitlab.listProjects"), "revisit wave 1 includes gitlab.listProjects")
		truthy(hasMethod(remoteWave1.methods, "gitlab.listMrs"), "revisit wave 1 includes gitlab.listMrs")
		truthy(hasMethod(remoteWave1.methods, "gitlab.getMr"), "revisit wave 1 includes gitlab.getMr")
		truthy(hasMethod(remoteWave1.methods, "gitlab.getMrDiff"), "revisit wave 1 includes gitlab.getMrDiff")

		-- Deliver callbacks one by one and confirm mrLoading stays true until the 4th finishes.
		wb.deliverEntry(remoteWave1.entries[1])
		eq(st.mrLoading, true, "revisit mrLoading stays true after 1/4 RPCs")
		wb.deliverEntry(remoteWave1.entries[2])
		eq(st.mrLoading, true, "revisit mrLoading stays true after 2/4 RPCs")
		wb.deliverEntry(remoteWave1.entries[3])
		eq(st.mrLoading, true, "revisit mrLoading stays true after 3/4 RPCs")
		wb.deliverEntry(remoteWave1.entries[4])
		eq(st.mrLoading, false, "revisit mrLoading clears after 4/4 RPCs")

		local report = wb.flushAll()
		eq(report.remoteWaves, 1, "revisit completes in exactly 1 remote wave after gitlab.getConfig")
		eq(report.simulatedLatencyMs, 150, "revisit simulated latency drops from 450 ms to 150 ms")
		eq(report.savedLatencyMs, 300, "revisit saves 300 ms vs sequential baseline")
		eq(st.mrError, nil, "revisit has no mrError")
		eq(st.mrPanel.selectedProjectId, "101", "revisit keeps project 101")
		eq(st.mrPanel.selectedMrIid, 15, "revisit keeps MR 15")
		eq(st.mrData.mr.title, "重构路由", "revisit populates mr detail")
		eq(st.mrData.files[1].newPath, "src/router.rs", "revisit populates diff files")
	end

	-- 6b. Reconciliation when saved project ID is absent from gitlab.listProjects.
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "999" }
		local st = makeMrState({ selectedProjectId = "999", selectedMrIid = 77 })
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		wb.flushNextWave() -- getConfig
		local wave1 = wb.takeWave()
		eq(#wave1.entries, 4, "stale-project revisit dispatches 4 speculative RPCs")
		local byMethod = {}
		for _, e in ipairs(wave1.entries) do
			byMethod[e.method] = e
		end

		-- Speculative getMr returns 404 first, then listProjects reconciles and falls back to project 101.
		local genBefore = st.mrRefreshGen
		wb.deliverEntry(byMethod["gitlab.getMr"])
		eq(st.mrLoading, true, "mrLoading stays true after speculative 404 getMr")
		wb.deliverEntry(byMethod["gitlab.listProjects"])
		truthy(st.mrRefreshGen > genBefore, "project fallback increments mrRefreshGen")
		eq(st.mrPanel.selectedProjectId, "101", "missing saved project falls back to projects[1].id")
		eq(kv["mr.selectedProjectId"], "101", "fallback project persisted via saveProjectId")
		eq(st.mrLoading, true, "mrLoading stays true while fallback listMrs runs")

		-- Late stale responses from project 999 must be ignored.
		wb.deliverEntry(byMethod["gitlab.listMrs"])
		wb.deliverEntry(byMethod["gitlab.getMrDiff"])
		eq(st.mrError, nil, "late stale 404 callbacks from superseded project do not set mrError")
		eq(st.mrLoading, true, "late stale callbacks do not clear mrLoading")

		-- Flush fallback waves for project 101.
		wb.flushAll()
		eq(st.mrLoading, false, "fallback completes and clears mrLoading")
		eq(st.mrError, nil, "fallback ends with nil mrError")
		eq(st.mrPanel.selectedProjectId, "101", "final selectedProjectId is 101")
		eq(st.mrPanel.selectedMrIid, 15, "final selectedMrIid is 15")
		eq(st.mrData.mr.iid, 15, "final mr detail is iid 15")
		eq(st.mrData.files[1].newPath, "src/router.rs", "final diff is from MR 15")
	end

	-- 6c. Reconciliation when saved MR IID is absent from gitlab.listMrs (both callback orderings).
	-- Ordering 1: listProjects finishes before listMrs.
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "101" }
		local st = makeMrState({ selectedProjectId = "101", selectedMrIid = 999 })
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		wb.flushNextWave() -- getConfig
		local wave1 = wb.takeWave()
		local byMethod = {}
		for _, e in ipairs(wave1.entries) do
			byMethod[e.method] = e
		end

		local genBefore = st.mrRefreshGen
		wb.deliverEntry(byMethod["gitlab.listProjects"])
		wb.deliverEntry(byMethod["gitlab.getMr"]) -- 404 for MR 999
		wb.deliverEntry(byMethod["gitlab.listMrs"]) -- reconciles to MR 15
		truthy(st.mrRefreshGen > genBefore, "MR fallback increments mrRefreshGen")
		eq(st.mrPanel.selectedMrIid, 15, "missing MR falls back to mrs[1].iid")
		eq(st.mrError, nil, "MR fallback clears speculative 404 error")

		-- Late stale diff error from MR 999 must be ignored.
		wb.deliverEntry(byMethod["gitlab.getMrDiff"])
		eq(st.mrError, nil, "late stale getMrDiff from superseded MR is ignored")
		eq(st.mrLoading, true, "mrLoading stays true until fallback detail completes")

		wb.flushAll()
		eq(st.mrLoading, false, "MR fallback clears mrLoading on completion")
		eq(st.mrError, nil, "MR fallback ends with nil mrError")
		eq(st.mrData.mr.iid, 15, "MR fallback loaded iid 15")
		eq(st.mrData.files[1].newPath, "src/router.rs", "MR fallback loaded diff for iid 15")
	end

	-- Ordering 2: listMrs finishes BEFORE listProjects, and fallback detail finishes before listProjects.
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "101" }
		local st = makeMrState({ selectedProjectId = "101", selectedMrIid = 999 })
		mrController.refreshMrFromCore(st, {}, {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		})
		wb.flushNextWave() -- getConfig
		local wave1 = wb.takeWave()
		local byMethod = {}
		for _, e in ipairs(wave1.entries) do
			byMethod[e.method] = e
		end

		wb.deliverEntry(byMethod["gitlab.listMrs"]) -- reconciles to MR 15 while listProjects is still pending
		eq(st.mrPanel.selectedMrIid, 15, "early listMrs falls back to mrs[1].iid")

		-- Late stale MR 999 callbacks ignored.
		wb.deliverEntry(byMethod["gitlab.getMr"])
		wb.deliverEntry(byMethod["gitlab.getMrDiff"])
		eq(st.mrError, nil, "stale MR 999 errors ignored")

		-- Flush fallback MR 15 detail while listProjects is still pending.
		wb.flushNextWave()
		eq(st.mrData.mr.iid, 15, "fallback MR 15 loaded before listProjects returned")
		eq(st.mrLoading, true, "mrLoading stays true until in-flight listProjects also finishes")

		-- Now deliver listProjects.
		wb.deliverEntry(byMethod["gitlab.listProjects"])
		eq(#st.mrData.projects, 2, "in-flight listProjects still populates projects after MR fallback")
		eq(st.mrLoading, false, "mrLoading clears once listProjects finishes")
		eq(st.mrError, nil, "final mrError is nil")
	end

	-- 6d. Out-of-order callbacks from superseded generations (select_project and select_mr).
	do
		local wb = makeWaveBridge(defaultResponder)
		local kv = { ["mr.selectedProjectId"] = "101" }
		local deps = {
			bridge = wb.bridge,
			scheduleRender = function() end,
			getKv = function(k) return kv[k] end,
			setKv = function(k, v) kv[k] = v end,
		}
		local st = makeMrState({ selectedProjectId = "101", selectedMrIid = 15 })

		-- Start refresh #1 for project 101 / MR 15, pause at remote wave 1.
		mrController.refreshMrFromCore(st, {}, deps)
		wb.flushNextWave() -- getConfig
		local staleWave = wb.takeWave()
		local gen1 = st.mrRefreshGen

		-- User switches project to 202 before refresh #1 finishes.
		mrController.handleMrHostEvent(st, "mr-panel", "select_project", "202", {}, deps)
		truthy(st.mrRefreshGen > gen1, "select_project increments mrRefreshGen")
		wb.flushAll()
		eq(st.mrPanel.selectedProjectId, "202", "select_project loaded project 202")
		eq(st.mrPanel.selectedMrIid, 28, "select_project loaded MR 28")
		eq(st.mrData.mr.iid, 28, "mr detail is MR 28")
		eq(st.mrLoading, false, "mrLoading cleared after project 202 load")

		-- Deliver ALL stale callbacks from refresh #1 (project 101 / MR 15) out of order.
		for _, e in ipairs(staleWave.entries) do
			wb.deliverEntry(e)
		end
		eq(st.mrPanel.selectedProjectId, "202", "stale refresh callbacks do not overwrite selectedProjectId")
		eq(st.mrPanel.selectedMrIid, 28, "stale refresh callbacks do not overwrite selectedMrIid")
		eq(st.mrData.mr.iid, 28, "stale refresh callbacks do not overwrite md.mr")
		eq(st.mrData.files[1].newPath, "src/cache.rs", "stale refresh callbacks do not overwrite md.files")

		-- Superseded select_mr: select MR 15, then immediately select MR 16 before MR 15 returns.
		st.mrPanel.selectedProjectId = "101"
		mrController.handleMrHostEvent(st, "mr-panel", "select_mr", 15, {}, deps)
		local staleMr15Wave = wb.takeWave()
		local genMr15 = st.mrRefreshGen
		mrController.handleMrHostEvent(st, "mr-panel", "select_mr", 16, {}, deps)
		truthy(st.mrRefreshGen > genMr15, "second select_mr increments mrRefreshGen")
		local activeMr16Wave = wb.takeWave()

		-- Stale MR 15 responses arrive first -> ignored, mrLoading remains true.
		for _, e in ipairs(staleMr15Wave.entries) do
			wb.deliverEntry(e)
		end
		eq(st.mrLoading, true, "stale select_mr callbacks do not clear mrLoading")
		truthy(st.mrData.mr == nil or st.mrData.mr.iid ~= 15, "stale select_mr does not write MR 15 detail")

		-- Active MR 16 responses arrive -> applied cleanly.
		for _, e in ipairs(activeMr16Wave.entries) do
			wb.deliverEntry(e)
		end
		eq(st.mrLoading, false, "active select_mr clears mrLoading")
		eq(st.mrPanel.selectedMrIid, 16, "active select_mr keeps MR 16")
		eq(st.mrData.mr.iid, 16, "active select_mr writes MR 16 detail")
		eq(st.mrData.files[1].newPath, "src/metrics.rs", "active select_mr writes MR 16 diff")
	end
end

-- 7. Lazy MR diff leaf formatting, cache reuse on revisit, single-leaf buildMrModelFields, and cache invalidation.
do
	local mrController = require("../mr/controller-mr")
	local origBuildDiffLeafText = mrController.buildDiffLeafText
	local buildCalls = 0
	mrController.buildDiffLeafText = function(file)
		buildCalls += 1
		return origBuildDiffLeafText(file)
	end

	local function makeLargeFiles(count)
		local files = {}
		local bodyLines = {}
		for l = 1, 50 do
			table.insert(bodyLines, "line_" .. tostring(l))
		end
		local content = table.concat(bodyLines, "\n") .. "\n"
		for i = 1, count do
			table.insert(files, {
				path = "src/file_" .. tostring(i) .. ".rs",
				oldPath = "src/file_" .. tostring(i) .. ".rs",
				status = "modified",
				oldContent = content,
				newContent = content .. "added_in_" .. tostring(i) .. "\n",
				additions = 1,
				deletions = 0,
			})
		end
		return files
	end

	local mockFiles = makeLargeFiles(10)
	local lazyBridge = {
		request = function(_self, method, params, cb)
			if method == "gitlab.getConfig" then
				cb({ baseUrl = "https://gitlab.example.com", hasToken = true, tokenSource = "env" }, nil)
			elseif method == "gitlab.listProjects" then
				cb({ projects = { { id = 101, name = "app", pathWithNamespace = "org/app" } } }, nil)
			elseif method == "gitlab.listMrs" then
				cb({ mrs = { { iid = 7, title = "Big MR", state = "opened" }, { iid = 8, title = "Other MR", state = "opened" } } }, nil)
			elseif method == "gitlab.getMr" then
				cb({ iid = params.iid, title = "MR " .. tostring(params.iid), state = "opened", sha = "sha" .. tostring(params.iid) }, nil)
			elseif method == "gitlab.getMrDiff" then
				cb({ files = mockFiles, count = #mockFiles }, nil)
			else
				cb(nil, { code = "METHOD_NOT_FOUND", message = method })
			end
		end,
	}

	local st = {
		nativeLeaves = { ["non-mr-leaf"] = { kind = "note", text = "keep-me" } },
		mrPanel = mrModel.init({}),
		mrData = { projects = {}, config = nil, mrs = {}, files = {}, nativeLeaves = {}, ciJobs = {}, discussions = {}, findings = {} },
		mrNotice = "",
		mrError = nil,
		mrLoading = false,
	}
	local deps = { bridge = lazyBridge, scheduleRender = function() end }

	local okRun, runErr = pcall(function()
		mrController.refreshMrFromCore(st, {}, deps)
		eq(#st.mrData.files, 10, "all 10 file entries normalized")
		eq(buildCalls, 1, "initial MR load formats only the 1 selected file leaf")

		local tok1 = st.mrData.files[1].nativeToken
		local tok2 = st.mrData.files[2].nativeToken
		local tok3 = st.mrData.files[3].nativeToken
		truthy(st.mrData.nativeLeaves[tok1] ~= nil, "selected file 1 leaf is populated")
		eq(st.mrData.nativeLeaves[tok2], nil, "unselected file 2 leaf stays unformatted")
		eq(st.mrData.nativeLeaves[tok3], nil, "unselected file 3 leaf stays unformatted")

		-- Selecting file 2 lazily formats and caches it.
		mrController.handleMrHostEvent(st, "mr-panel", "select_diff_file", "src/file_2.rs", {}, deps)
		eq(buildCalls, 2, "select_diff_file formats file 2 on cache miss")
		truthy(st.mrData.nativeLeaves[tok2] ~= nil, "file 2 leaf cached in mrData.nativeLeaves")

		-- Revisiting file 1 reuses cached leaf without calling buildDiffLeafText again.
		mrController.handleMrHostEvent(st, "mr-panel", "select_diff_file", "src/file_1.rs", {}, deps)
		eq(buildCalls, 2, "revisiting cached file 1 does not re-run buildDiffLeafText")

		-- buildMrModelFields emits ONLY the single selected MR leaf plus non-MR state.nativeLeaves.
		local fields = mrController.buildMrModelFields(st)
		truthy(fields.nativeLeaves["non-mr-leaf"] ~= nil, "non-MR nativeLeaves preserved")
		truthy(fields.nativeLeaves[tok1] ~= nil, "selected MR leaf emitted")
		eq(fields.nativeLeaves[tok2], nil, "cached unselected MR leaf omitted from model fields")
		local leafCount = 0
		for _ in pairs(fields.nativeLeaves) do
			leafCount += 1
		end
		eq(leafCount, 2, "model nativeLeaves contains only 1 non-MR leaf + 1 selected MR leaf")

		-- Switching MR invalidates cached leaves and formats only the new MR's selected file.
		local callsBeforeSwitch = buildCalls
		mrController.handleMrHostEvent(st, "mr-panel", "select_mr", 8, {}, deps)
		eq(buildCalls, callsBeforeSwitch + 1, "select_mr invalidates cache and formats only 1 selected file")
		eq(st.mrData.nativeLeaves[tok2], nil, "old cached file 2 leaf cleared after MR switch")
	end)

	mrController.buildDiffLeafText = origBuildDiffLeafText
	if not okRun then
		error(runErr)
	end
end

return { ok = true }
