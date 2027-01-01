--!nonstrict
-- Host-side controller for the Mission Control MR tab.
-- Wires MR loading to live workstation-server `gitlab.*` local:read RPCs with explicit error surfacing.

local mrModel = require("./model-mr")
local mrActions = require("./actions-mr")

local M = {}

local KV_PROJECT_KEY = "mr.selectedProjectId"
local RPC_TIMEOUT_MS = 8000

local function scheduleRender(cx: any, deps: any)
	if type(deps) == "table" and type(deps.scheduleRender) == "function" then
		pcall(deps.scheduleRender, cx)
		return
	end
	if (type(cx) == "table" or type(cx) == "userdata") and type(cx.render) == "function" then
		pcall(function()
			cx:render()
		end)
	end
end

local function readSavedProjectId(deps: any): string?
	if type(deps) == "table" and type(deps.getKv) == "function" then
		local ok, v = pcall(deps.getKv, KV_PROJECT_KEY)
		if ok and v ~= nil and tostring(v) ~= "" then
			return tostring(v)
		end
	end
	return nil
end

local function saveProjectId(projectId: string?, deps: any)
	if projectId == nil or projectId == "" then
		return
	end
	if type(deps) == "table" and type(deps.setKv) == "function" then
		pcall(deps.setKv, KV_PROJECT_KEY, tostring(projectId))
	end
end

function M.formatMrRpcError(err: any, actionLabel: string?): string
	local prefix = if type(actionLabel) == "string" and actionLabel ~= "" then (actionLabel .. "失败：") else "GitLab 请求失败："
	if err == nil then
		return prefix .. "未知错误"
	end
	local code = type(err) == "table" and tostring(err.code or err.domainCode or "") or ""
	local rawMsg = type(err) == "table" and tostring(err.message or err.reason or "") or tostring(err)
	if code == "BRIDGE_UNAVAILABLE" or code == "BRIDGE_EXIT" then
		return prefix .. "Core 桥接未连接，请确认 workstation-server 正在运行后点击刷新。"
	end
	if code == "GITLAB_API_ERROR" then
		if string.find(rawMsg, "401", 1, true) ~= nil or string.find(rawMsg, "403", 1, true) ~= nil then
			return prefix .. "GitLab 鉴权失败（" .. rawMsg .. "）。请检查 WORKSTATION_GITLAB_TOKEN 或在工作台设置中重新配置访问令牌。"
		end
		return prefix .. rawMsg .. "（请检查 GitLab 地址、项目权限或网络连接）。"
	end
	if code == "UPSTREAM_ERROR" then
		return prefix .. "无法连接 GitLab 服务（" .. rawMsg .. "）。请检查网络与 WORKSTATION_GITLAB_URL 配置。"
	end
	if rawMsg ~= "" then
		return prefix .. rawMsg
	end
	if code ~= "" then
		return prefix .. code
	end
	return prefix .. "请稍后重试。"
end

function M.requestMrCore(sharedBridgeAny: any, method: string, params: any, onOk: (any) -> (), onErr: ((any) -> ())?)
	if sharedBridgeAny == nil or type(sharedBridgeAny.request) ~= "function" then
		if type(onErr) == "function" then
			pcall(onErr, { code = "BRIDGE_UNAVAILABLE", message = "Core bridge not connected" })
		end
		return false
	end
	local ok, callErr = pcall(function()
		sharedBridgeAny:request(method, params or {}, function(res: any, err: any)
			if err ~= nil then
				if type(onErr) == "function" then
					pcall(onErr, err)
				end
				return
			end
			if type(res) == "table" then
				pcall(onOk, res)
			elseif type(onErr) == "function" then
				pcall(onErr, { code = "INVALID_RESPONSE", message = "RPC 返回格式无效（" .. tostring(method) .. "）" })
			end
		end, RPC_TIMEOUT_MS)
	end)
	if not ok then
		if type(onErr) == "function" then
			pcall(onErr, { code = "BRIDGE_CALL_FAILED", message = tostring(callErr) })
		end
		return false
	end
	return true
end

function M.buildDiffLeafText(file: any): string
	if type(file) ~= "table" then
		return ""
	end
	if type(file.patch) == "string" and file.patch ~= "" then
		return file.patch
	end
	local path = tostring(file.newPath or file.path or file.oldPath or "")
	local oldPath = tostring(file.oldPath or path)
	local status = tostring(file.status or "modified")
	local adds = tonumber(file.additions) or 0
	local dels = tonumber(file.deletions) or 0
	local lines = {
		"--- a/" .. oldPath,
		"+++ b/" .. path,
		string.format("@@ %s (+%d / -%d) @@", status, adds, dels),
	}
	local newContent = type(file.newContent) == "string" and file.newContent or ""
	local oldContent = type(file.oldContent) == "string" and file.oldContent or ""
	if newContent ~= "" then
		for line in string.gmatch(newContent .. "\n", "(.-)\n") do
			if line ~= "" or #lines < 400 then
				table.insert(lines, "+" .. line)
			end
			if #lines >= 400 then
				break
			end
		end
	elseif oldContent ~= "" then
		for line in string.gmatch(oldContent .. "\n", "(.-)\n") do
			if line ~= "" or #lines < 400 then
				table.insert(lines, "-" .. line)
			end
			if #lines >= 400 then
				break
			end
		end
	end
	return table.concat(lines, "\n")
end

local function resolveWebUrl(state: any): string?
	local md = type(state.mrData) == "table" and state.mrData or {}
	local mp = type(state.mrPanel) == "table" and state.mrPanel or {}
	if type(md.mr) == "table" and type(md.mr.webUrl) == "string" and md.mr.webUrl ~= "" then
		return md.mr.webUrl
	end
	local selIid = mp.selectedMrIid
	if selIid ~= nil and type(md.mrs) == "table" then
		for _, item in ipairs(md.mrs) do
			if type(item) == "table" and tostring(item.iid or item.mrIid) == tostring(selIid) then
				if type(item.webUrl) == "string" and item.webUrl ~= "" then
					return item.webUrl
				end
			end
		end
	end
	local selPid = mp.selectedProjectId
	if selPid ~= nil and type(md.projects) == "table" then
		for _, proj in ipairs(md.projects) do
			if type(proj) == "table" and tostring(proj.id) == tostring(selPid) then
				if type(proj.webUrl) == "string" and proj.webUrl ~= "" then
					return proj.webUrl
				end
			end
		end
	end
	if type(md.config) == "table" and type(md.config.baseUrl) == "string" and md.config.baseUrl ~= "" then
		return md.config.baseUrl
	end
	return nil
end

local function resolveSelectedDiffFile(md: any, mp: any): (any, number?)
	local files = type(md) == "table" and type(md.files) == "table" and md.files or nil
	if files == nil or #files == 0 then
		return nil, nil
	end
	local wanted = if type(mp) == "table" then (mp.selectedDiffFile or mp.selectedFile) else nil
	if wanted ~= nil and wanted ~= "" then
		local wantedStr = tostring(wanted)
		for i, f in ipairs(files) do
			if type(f) == "table" then
				local p = tostring(f.newPath or f.path or f.oldPath or "")
				if p == wantedStr then
					return f, i
				end
			end
		end
	end
	if type(files[1]) == "table" then
		return files[1], 1
	end
	return nil, nil
end

local function ensureSelectedDiffLeaf(md: any, mp: any): (string?, any)
	if type(md) ~= "table" then
		return nil, nil
	end
	local sel, idx = resolveSelectedDiffFile(md, mp)
	if sel == nil or idx == nil then
		return nil, nil
	end
	local tok = if type(sel.nativeToken) == "string" and sel.nativeToken ~= "" then sel.nativeToken else mrModel.nativeTokenForFile(sel, idx)
	sel.nativeToken = tok
	if type(md.nativeLeaves) ~= "table" then
		md.nativeLeaves = {}
	end
	if md.nativeLeaves[tok] == nil then
		md.nativeLeaves[tok] = { kind = "diff", text = M.buildDiffLeafText(sel), lang = "diff" }
	end
	return tok, md.nativeLeaves[tok]
end

function M.buildMrModelFields(state: any): { [string]: any }
	local md = type(state.mrData) == "table" and state.mrData or {}
	local mp = type(state.mrPanel) == "table" and state.mrPanel or {}
	local nativeLeaves = {}
	if type(state.nativeLeaves) == "table" then
		for k, v in pairs(state.nativeLeaves) do
			nativeLeaves[k] = v
		end
	end
	local selTok, selLeaf = ensureSelectedDiffLeaf(md, mp)
	if selTok ~= nil and selLeaf ~= nil then
		nativeLeaves[selTok] = selLeaf
	end
	return {
		projects = md.projects or {},
		selectedProjectId = mp.selectedProjectId or md.selectedProjectId,
		mrConfig = md.config,
		mrError = state.mrError,
		mrLoading = state.mrLoading == true,
		mrWebUrl = resolveWebUrl(state),
		mrs = md.mrs or {},
		mr = md.mr,
		files = md.files or {},
		ciJobs = md.ciJobs or {},
		pipelines = md.pipelines or {},
		discussions = md.discussions or {},
		findings = md.findings or state.findings or {},
		selectedMrIid = mp.selectedMrIid or md.selectedMrIid,
		selectedDiffFile = mp.selectedDiffFile,
		ciExpanded = mp.ciExpanded == true,
		findingActionMenuFor = mp.findingActionMenuFor,
		mrNotice = state.mrNotice or "",
		nativeLeaves = nativeLeaves,
		mrBaseSha = md.baseSha,
		mrHeadSha = md.headSha,
	}
end

local function nextRefreshGen(state: any): number
	local gen = (tonumber(state.mrRefreshGen) or 0) + 1
	state.mrRefreshGen = gen
	return gen
end

local function isCurrentGen(state: any, gen: number): boolean
	return tonumber(state.mrRefreshGen) == gen
end

local function applyMrDetailResult(md: any, mrRes: any, iidNum: number)
	md.mr = mrRes
	if mrRes.sha ~= nil then
		md.headSha = tostring(mrRes.sha)
	end
	local found = false
	local list = type(md.mrs) == "table" and md.mrs or {}
	for i, m in ipairs(list) do
		if type(m) == "table" and tostring(m.iid or m.mrIid) == tostring(mrRes.iid or iidNum) then
			list[i] = mrRes
			found = true
			break
		end
	end
	if not found then
		table.insert(list, mrRes)
	end
	md.mrs = list
end

local function applyMrDiffResult(md: any, mp: any, diffRes: any)
	local filesIn = type(diffRes.files) == "table" and diffRes.files or {}
	local filesOut = {}
	for i, f in ipairs(filesIn) do
		if type(f) == "table" then
			local copy = {}
			for k, v in pairs(f) do
				copy[k] = v
			end
			if copy.newPath == nil and copy.path ~= nil then
				copy.newPath = copy.path
			end
			local tok = type(f.nativeToken) == "string" and f.nativeToken or mrModel.nativeTokenForFile(copy, i)
			copy.nativeToken = tok
			table.insert(filesOut, copy)
		end
	end
	md.files = filesOut
	md.nativeLeaves = {}
	if diffRes.baseSha ~= nil then
		md.baseSha = diffRes.baseSha
	end
	if diffRes.headSha ~= nil then
		md.headSha = diffRes.headSha
	end
	if (mp.selectedDiffFile == nil or mp.selectedDiffFile == "") and type(filesOut[1]) == "table" then
		mp.selectedDiffFile = filesOut[1].newPath or filesOut[1].path
		mp.selectedFile = mp.selectedDiffFile
	end
	ensureSelectedDiffLeaf(md, mp)
end

function M.refreshMrDetail(state: any, cx: any, deps: any, opts: any?)
	local bridge = type(deps) == "table" and deps.bridge or nil
	state.mrData = type(state.mrData) == "table" and state.mrData or {}
	state.mrPanel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
	local md = state.mrData
	local mp = state.mrPanel
	local gen = nextRefreshGen(state)
	if type(opts) == "table" and type(opts.onStart) == "function" then
		opts.onStart(gen)
	end

	local function notifySettled()
		if type(opts) == "table" and type(opts.onSettled) == "function" then
			opts.onSettled()
		end
	end

	local function shouldKeepLoading(): boolean
		return type(opts) == "table" and type(opts.keepLoading) == "function" and opts.keepLoading() == true
	end

	local projectId = mp.selectedProjectId
	local mrIid = mp.selectedMrIid
	if mrIid == nil and type(md.mrs) == "table" and type(md.mrs[1]) == "table" then
		mrIid = md.mrs[1].iid or md.mrs[1].mrIid
		if mrIid ~= nil then
			mp.selectedMrIid = tonumber(mrIid) or mrIid
		end
	end
	if projectId == nil or tostring(projectId) == "" or mrIid == nil then
		if not shouldKeepLoading() then
			state.mrLoading = false
		end
		notifySettled()
		scheduleRender(cx, deps)
		return
	end

	local pidStr = tostring(projectId)
	local iidNum = tonumber(mrIid)
	if iidNum == nil then
		state.mrError = "合并请求编号无效：" .. tostring(mrIid)
		if not shouldKeepLoading() then
			state.mrLoading = false
		end
		notifySettled()
		scheduleRender(cx, deps)
		return
	end

	state.mrLoading = true
	if not (type(opts) == "table" and opts.preserveError == true) then
		state.mrError = nil
	end
	local pending = 2
	local function finishOne()
		pending -= 1
		if pending <= 0 then
			notifySettled()
			if not shouldKeepLoading() then
				state.mrLoading = false
			end
		end
		scheduleRender(cx, deps)
	end

	M.requestMrCore(bridge, "gitlab.getMr", { projectId = pidStr, iid = iidNum }, function(mrRes: any)
		if not isCurrentGen(state, gen) then
			return
		end
		applyMrDetailResult(md, mrRes, iidNum)
		finishOne()
	end, function(err: any)
		if not isCurrentGen(state, gen) then
			return
		end
		state.mrError = M.formatMrRpcError(err, "获取合并请求详情")
		finishOne()
	end)

	if not isCurrentGen(state, gen) then
		return
	end

	M.requestMrCore(bridge, "gitlab.getMrDiff", { projectId = pidStr, iid = iidNum }, function(diffRes: any)
		if not isCurrentGen(state, gen) then
			return
		end
		applyMrDiffResult(md, mp, diffRes)
		finishOne()
	end, function(err: any)
		if not isCurrentGen(state, gen) then
			return
		end
		state.mrError = M.formatMrRpcError(err, "获取合并请求变更文件")
		finishOne()
	end)
end

function M.refreshMrList(state: any, cx: any, deps: any)
	local bridge = type(deps) == "table" and deps.bridge or nil
	state.mrData = type(state.mrData) == "table" and state.mrData or {}
	state.mrPanel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
	local md = state.mrData
	local mp = state.mrPanel
	local gen = nextRefreshGen(state)
	local projectId = mp.selectedProjectId
	if projectId == nil or tostring(projectId) == "" then
		md.mrs = {}
		md.mr = nil
		md.files = {}
		md.nativeLeaves = {}
		state.mrLoading = false
		scheduleRender(cx, deps)
		return
	end

	state.mrLoading = true
	state.mrError = nil
	scheduleRender(cx, deps)

	M.requestMrCore(bridge, "gitlab.listMrs", { projectId = tostring(projectId), state = "opened" }, function(listRes: any)
		if not isCurrentGen(state, gen) then
			return
		end
		local mrs = type(listRes.mrs) == "table" and listRes.mrs or {}
		md.mrs = mrs
		if #mrs == 0 then
			md.mr = nil
			md.files = {}
			md.nativeLeaves = {}
			mp.selectedMrIid = nil
			mp.selectedDiffFile = nil
			mp.selectedFile = nil
			state.mrLoading = false
			scheduleRender(cx, deps)
			return
		end

		local selValid = false
		if mp.selectedMrIid ~= nil then
			for _, item in ipairs(mrs) do
				if type(item) == "table" and tostring(item.iid or item.mrIid) == tostring(mp.selectedMrIid) then
					selValid = true
					break
				end
			end
		end
		if not selValid and type(mrs[1]) == "table" then
			mp.selectedMrIid = tonumber(mrs[1].iid or mrs[1].mrIid) or mrs[1].iid or mrs[1].mrIid
			mp.selectedDiffFile = nil
			mp.selectedFile = nil
		end
		M.refreshMrDetail(state, cx, deps)
	end, function(err: any)
		if not isCurrentGen(state, gen) then
			return
		end
		state.mrLoading = false
		state.mrError = M.formatMrRpcError(err, "获取合并请求列表")
		scheduleRender(cx, deps)
	end)
end

local function hasGitopsCapability(state: any): boolean
	if type(state) ~= "table" then
		return true
	end
	if state.offline == true or state.bridgeConnected == false or state.capabilitiesLoaded ~= true then
		return true
	end
	local caps = state.capabilities
	if type(caps) ~= "table" then
		return false
	end
	if caps.gitops == true then
		return true
	end
	for _, cap in caps do
		if (type(cap) == "string" and cap == "gitops") or (type(cap) == "table" and tostring(cap.id or "") == "gitops") then
			return true
		end
	end
	return false
end

function M.refreshMrFromCore(state: any, cx: any, deps: any)
	local bridge = type(deps) == "table" and deps.bridge or nil
	state.mrData = type(state.mrData) == "table" and state.mrData or {}
	state.mrPanel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
	local md = state.mrData
	local mp = state.mrPanel
	local gen = nextRefreshGen(state)

	if not hasGitopsCapability(state) then
		state.mrLoading = false
		state.mrError = nil
		state.mrNotice = "当前 Core 未启用 gitops 能力模块，合并请求功能暂不可用。"
		scheduleRender(cx, deps)
		return
	end

	if bridge == nil or type(bridge.request) ~= "function" then
		state.mrLoading = false
		state.mrError = M.formatMrRpcError({ code = "BRIDGE_UNAVAILABLE" }, "加载 GitLab 配置")
		scheduleRender(cx, deps)
		return
	end

	state.mrLoading = true
	state.mrError = nil
	scheduleRender(cx, deps)

	M.requestMrCore(bridge, "gitlab.getConfig", {}, function(cfgRes: any)
		if not isCurrentGen(state, gen) then
			return
		end
		md.config = cfgRes
		if cfgRes.hasToken == false then
			md.projects = {}
			md.mrs = {}
			md.mr = nil
			md.files = {}
			md.nativeLeaves = {}
			state.mrLoading = false
			state.mrError = "尚未配置 GitLab 访问令牌（Token）。请设置环境变量 WORKSTATION_GITLAB_TOKEN 或在工作台配置中保存 Token 后点击刷新。"
			scheduleRender(cx, deps)
			return
		end

		local rawWantedPid = mp.selectedProjectId
		if rawWantedPid == nil or tostring(rawWantedPid) == "" then
			rawWantedPid = readSavedProjectId(deps)
		end
		local wantedPid: string? = nil
		if rawWantedPid ~= nil and tostring(rawWantedPid) ~= "" then
			wantedPid = tostring(rawWantedPid)
		end

		-- Cold start (no saved project): fetch projects first, then listMrs -> detail.
		if wantedPid == nil then
			M.requestMrCore(bridge, "gitlab.listProjects", {}, function(projRes: any)
				if not isCurrentGen(state, gen) then
					return
				end
				local projects = type(projRes.projects) == "table" and projRes.projects or {}
				md.projects = projects
				if #projects == 0 then
					md.mrs = {}
					md.mr = nil
					md.files = {}
					md.nativeLeaves = {}
					mp.selectedProjectId = nil
					mp.selectedMrIid = nil
					mp.selectedDiffFile = nil
					mp.selectedFile = nil
					state.mrLoading = false
					scheduleRender(cx, deps)
					return
				end

				local matchedPid = nil
				if type(projects[1]) == "table" and projects[1].id ~= nil then
					matchedPid = tostring(projects[1].id)
				end
				mp.selectedProjectId = matchedPid
				saveProjectId(matchedPid, deps)
				M.refreshMrList(state, cx, deps)
			end, function(err: any)
				if not isCurrentGen(state, gen) then
					return
				end
				state.mrLoading = false
				state.mrError = M.formatMrRpcError(err, "获取 GitLab 项目列表")
				scheduleRender(cx, deps)
			end)
			return
		end

		-- Parallel path: we have a speculative projectId (and optionally a numeric mrIid).
		local wantedPidStr: string = wantedPid
		local wantedMrIid: number? = if mp.selectedMrIid ~= nil then tonumber(mp.selectedMrIid) else nil
		mp.selectedProjectId = wantedPidStr

		local activeGen = gen
		local listProjectsPending = 1
		local listMrsPending = 1
		local detailPending = if wantedMrIid ~= nil then 2 else 0
		local listProjectsErrored = false
		local detailMrLoaded: any = nil

		local function updateLoadingAndRender()
			if listProjectsPending + listMrsPending + detailPending <= 0 then
				state.mrLoading = false
			end
			scheduleRender(cx, deps)
		end

		M.requestMrCore(bridge, "gitlab.listProjects", {}, function(projRes: any)
			if not isCurrentGen(state, activeGen) then
				return
			end
			listProjectsPending = 0
			local projects = type(projRes.projects) == "table" and projRes.projects or {}
			md.projects = projects
			if #projects == 0 then
				nextRefreshGen(state)
				md.mrs = {}
				md.mr = nil
				md.files = {}
				md.nativeLeaves = {}
				mp.selectedProjectId = nil
				mp.selectedMrIid = nil
				mp.selectedDiffFile = nil
				mp.selectedFile = nil
				state.mrLoading = false
				state.mrError = nil
				scheduleRender(cx, deps)
				return
			end

			local matchedPid = nil
			for _, p in ipairs(projects) do
				if type(p) == "table" and (tostring(p.id) == wantedPidStr or tostring(p.pathWithNamespace or "") == wantedPidStr) then
					matchedPid = tostring(p.id)
					break
				end
			end
			if matchedPid == nil and type(projects[1]) == "table" and projects[1].id ~= nil then
				matchedPid = tostring(projects[1].id)
			end
			mp.selectedProjectId = matchedPid
			saveProjectId(matchedPid, deps)

			if matchedPid ~= wantedPidStr then
				md.mrs = {}
				md.mr = nil
				md.files = {}
				md.nativeLeaves = {}
				mp.selectedMrIid = nil
				mp.selectedDiffFile = nil
				mp.selectedFile = nil
				M.refreshMrList(state, cx, deps)
				return
			end

			updateLoadingAndRender()
		end, function(err: any)
			if not isCurrentGen(state, activeGen) then
				return
			end
			listProjectsPending = 0
			listProjectsErrored = true
			state.mrError = M.formatMrRpcError(err, "获取 GitLab 项目列表")
			updateLoadingAndRender()
		end)

		if not isCurrentGen(state, activeGen) then
			return
		end

		M.requestMrCore(bridge, "gitlab.listMrs", { projectId = wantedPidStr, state = "opened" }, function(listRes: any)
			if not isCurrentGen(state, activeGen) then
				return
			end
			listMrsPending = 0
			local mrs = type(listRes.mrs) == "table" and listRes.mrs or {}
			md.mrs = mrs
			if #mrs == 0 then
				detailPending = 0
				if wantedMrIid ~= nil then
					activeGen = nextRefreshGen(state)
				end
				md.mr = nil
				md.files = {}
				md.nativeLeaves = {}
				mp.selectedMrIid = nil
				mp.selectedDiffFile = nil
				mp.selectedFile = nil
				if not listProjectsErrored then
					state.mrError = nil
				end
				updateLoadingAndRender()
				return
			end

			local selValid = false
			if wantedMrIid ~= nil then
				for i, item in ipairs(mrs) do
					if type(item) == "table" and tostring(item.iid or item.mrIid) == tostring(wantedMrIid) then
						selValid = true
						if detailMrLoaded ~= nil then
							mrs[i] = detailMrLoaded
						end
						break
					end
				end
			end

			if selValid then
				updateLoadingAndRender()
				return
			end

			if type(mrs[1]) == "table" then
				mp.selectedMrIid = tonumber(mrs[1].iid or mrs[1].mrIid) or mrs[1].iid or mrs[1].mrIid
				mp.selectedDiffFile = nil
				mp.selectedFile = nil
			end
			if wantedMrIid ~= nil then
				md.mr = nil
				md.files = {}
				md.nativeLeaves = {}
			end
			detailPending = 2
			M.refreshMrDetail(state, cx, deps, {
				preserveError = listProjectsErrored,
				onStart = function(newGen: number)
					activeGen = newGen
				end,
				keepLoading = function()
					return listProjectsPending > 0
				end,
				onSettled = function()
					detailPending = 0
				end,
			})
		end, function(err: any)
			if not isCurrentGen(state, activeGen) then
				return
			end
			listMrsPending = 0
			state.mrError = M.formatMrRpcError(err, "获取合并请求列表")
			updateLoadingAndRender()
		end)

		if wantedMrIid ~= nil and isCurrentGen(state, gen) then
			local specIid: number = wantedMrIid
			M.requestMrCore(bridge, "gitlab.getMr", { projectId = wantedPidStr, iid = specIid }, function(mrRes: any)
				if not isCurrentGen(state, gen) then
					return
				end
				detailMrLoaded = mrRes
				applyMrDetailResult(md, mrRes, specIid)
				detailPending -= 1
				updateLoadingAndRender()
			end, function(err: any)
				if not isCurrentGen(state, gen) then
					return
				end
				state.mrError = M.formatMrRpcError(err, "获取合并请求详情")
				detailPending -= 1
				updateLoadingAndRender()
			end)

			if isCurrentGen(state, gen) then
				M.requestMrCore(bridge, "gitlab.getMrDiff", { projectId = wantedPidStr, iid = specIid }, function(diffRes: any)
					if not isCurrentGen(state, gen) then
						return
					end
					applyMrDiffResult(md, mp, diffRes)
					detailPending -= 1
					updateLoadingAndRender()
				end, function(err: any)
					if not isCurrentGen(state, gen) then
						return
					end
					state.mrError = M.formatMrRpcError(err, "获取合并请求变更文件")
					detailPending -= 1
					updateLoadingAndRender()
				end)
			end
		end
	end, function(err: any)
		if not isCurrentGen(state, gen) then
			return
		end
		state.mrLoading = false
		state.mrError = M.formatMrRpcError(err, "读取 GitLab 配置")
		scheduleRender(cx, deps)
	end)
end

local function openExternalUrl(url: string, cx: any, deps: any): boolean
	if type(url) ~= "string" then
		return false
	end
	if string.sub(url, 1, 8) ~= "https://" and string.sub(url, 1, 7) ~= "http://" then
		return false
	end
	if string.find(url, "[%z\r\n]") ~= nil then
		return false
	end
	if type(deps) == "table" and type(deps.openUrl) == "function" then
		local ok = pcall(deps.openUrl, url, cx)
		return ok
	end
	if (type(cx) == "table" or type(cx) == "userdata") and type(cx.open) == "function" then
		local ok = pcall(function()
			cx:open(url)
		end)
		if ok then
			return true
		end
	end
	return false
end

function M.handleMrHostEvent(state: any, key: string, name: string, value: any, cx: any, deps: any): boolean
	if key == "mr-panel" then
		local panel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
		if name == "select_project" then
			local pid = value ~= nil and tostring(value) or nil
			state.mrPanel = mrModel.reduce(panel, { type = "select_project", projectId = pid })
			saveProjectId(pid, deps)
			state.mrNotice = ""
			state.mrError = nil
			state.mrData = type(state.mrData) == "table" and state.mrData or {}
			state.mrData.mrs = {}
			state.mrData.mr = nil
			state.mrData.files = {}
			state.mrData.nativeLeaves = {}
			M.refreshMrList(state, cx, deps)
			return true
		elseif name == "select_mr" then
			state.mrPanel = mrModel.reduce(panel, { type = "select_mr", mrIid = tonumber(value) or value })
			state.mrNotice = ""
			state.mrError = nil
			if type(state.mrData) == "table" then
				state.mrData.nativeLeaves = {}
			end
			M.refreshMrDetail(state, cx, deps)
			return true
		elseif name == "select_diff_file" then
			state.mrPanel = mrModel.reduce(panel, { type = "select_diff_file", path = value })
			if type(state.mrData) == "table" then
				ensureSelectedDiffLeaf(state.mrData, state.mrPanel)
			end
			scheduleRender(cx, deps)
			return true
		elseif name == "toggle_ci" then
			state.mrPanel = mrModel.reduce(panel, { type = "toggle_ci" })
			scheduleRender(cx, deps)
			return true
		elseif name == "refresh" then
			state.mrNotice = ""
			M.refreshMrFromCore(state, cx, deps)
			return true
		elseif name == "open_browser" then
			local url = (type(value) == "string" and (string.sub(value, 1, 8) == "https://" or string.sub(value, 1, 7) == "http://")) and value or resolveWebUrl(state)
			if url ~= nil and openExternalUrl(url, cx, deps) then
				state.mrNotice = "已在浏览器中打开：" .. url
			elseif url ~= nil then
				state.mrNotice = "请在浏览器中访问：" .. url
			else
				state.mrNotice = "当前没有可用的 GitLab 浏览器链接。"
			end
			scheduleRender(cx, deps)
			return true
		end
		return true
	end

	if string.sub(key, 1, 10) == "mr-intent:" then
		local kind = string.sub(key, 11)
		local itemId = tostring(name or "")
		local mrIid = tonumber(value) or (type(state.mrPanel) == "table" and state.mrPanel.selectedMrIid) or nil
		if kind == "open_native_review" then
			local url = resolveWebUrl(state)
			if url ~= nil and openExternalUrl(url, cx, deps) then
				state.mrNotice = "已在浏览器中打开：" .. url
			elseif url ~= nil then
				state.mrNotice = "请在浏览器中访问：" .. url
			else
				state.mrNotice = "当前合并请求暂无可用的浏览器链接。"
			end
			scheduleRender(cx, deps)
			return true
		elseif kind == "adopt_finding" then
			local intent = mrActions.adoptFinding(itemId, { mrIid = mrIid })
			if type(state.mrData) == "table" and type(state.mrData.findings) == "table" then
				for _, f in ipairs(state.mrData.findings) do
					if type(f) == "table" and tostring(f.findingId or f.id) == itemId then
						f.adopted = true
					end
				end
			end
			state.mrNotice = "已采纳审查发现 " .. tostring(intent.findingId)
			scheduleRender(cx, deps)
			return true
		elseif kind == "dismiss_finding" then
			local intent = mrActions.dismissFinding(itemId, { mrIid = mrIid })
			state.mrNotice = "已忽略审查发现 " .. tostring(intent.findingId)
			scheduleRender(cx, deps)
			return true
		end
		return false
	end

	return false
end

return M
