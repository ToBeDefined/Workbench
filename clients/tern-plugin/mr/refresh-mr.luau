--!nonstrict
-- Parallel GitLab MR refresh state machine extracted from mr/controller-mr.luau.
-- Coordinates generation-guarded gitlab.getConfig / listProjects / listMrs / getMr / getMrDiff RPCs.

local mrModel = require("./model-mr")

local M = {}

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

local function applyMrDiffResult(md: any, mp: any, diffRes: any, ensureSelectedDiffLeaf: ((any, any) -> (string?, any))?)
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
	if type(ensureSelectedDiffLeaf) == "function" then
		ensureSelectedDiffLeaf(md, mp)
	end
end

function M.hasGitopsCapability(state: any): boolean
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

function M.create(ops: { [string]: any }): { [string]: any }
	local requestMrCore = ops.requestMrCore
	local formatMrRpcError = ops.formatMrRpcError
	local ensureSelectedDiffLeaf = ops.ensureSelectedDiffLeaf
	local scheduleRender = ops.scheduleRender
	local readSavedProjectId = ops.readSavedProjectId
	local saveProjectId = ops.saveProjectId

	local R = {}

	function R.refreshMrDetail(state: any, cx: any, deps: any, opts: any?)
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

		requestMrCore(bridge, "gitlab.getMr", { projectId = pidStr, iid = iidNum }, function(mrRes: any)
			if not isCurrentGen(state, gen) then
				return
			end
			applyMrDetailResult(md, mrRes, iidNum)
			finishOne()
		end, function(err: any)
			if not isCurrentGen(state, gen) then
				return
			end
			state.mrError = formatMrRpcError(err, "获取合并请求详情")
			finishOne()
		end)

		if not isCurrentGen(state, gen) then
			return
		end

		requestMrCore(bridge, "gitlab.getMrDiff", { projectId = pidStr, iid = iidNum }, function(diffRes: any)
			if not isCurrentGen(state, gen) then
				return
			end
			applyMrDiffResult(md, mp, diffRes, ensureSelectedDiffLeaf)
			finishOne()
		end, function(err: any)
			if not isCurrentGen(state, gen) then
				return
			end
			state.mrError = formatMrRpcError(err, "获取合并请求变更文件")
			finishOne()
		end)
	end

	function R.refreshMrList(state: any, cx: any, deps: any)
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

		requestMrCore(bridge, "gitlab.listMrs", { projectId = tostring(projectId), state = "opened" }, function(listRes: any)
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
			R.refreshMrDetail(state, cx, deps)
		end, function(err: any)
			if not isCurrentGen(state, gen) then
				return
			end
			state.mrLoading = false
			state.mrError = formatMrRpcError(err, "获取合并请求列表")
			scheduleRender(cx, deps)
		end)
	end

	function R.refreshMrFromCore(state: any, cx: any, deps: any)
		local bridge = type(deps) == "table" and deps.bridge or nil
		state.mrData = type(state.mrData) == "table" and state.mrData or {}
		state.mrPanel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
		local md = state.mrData
		local mp = state.mrPanel
		local gen = nextRefreshGen(state)

		if not M.hasGitopsCapability(state) then
			state.mrLoading = false
			state.mrError = nil
			state.mrNotice = "当前 Core 未启用 gitops 能力模块，合并请求功能暂不可用。"
			scheduleRender(cx, deps)
			return
		end

		if bridge == nil or type(bridge.request) ~= "function" then
			state.mrLoading = false
			state.mrError = formatMrRpcError({ code = "BRIDGE_UNAVAILABLE" }, "加载 GitLab 配置")
			scheduleRender(cx, deps)
			return
		end

		state.mrLoading = true
		state.mrError = nil
		scheduleRender(cx, deps)

		requestMrCore(bridge, "gitlab.getConfig", {}, function(cfgRes: any)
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
				requestMrCore(bridge, "gitlab.listProjects", {}, function(projRes: any)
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
					R.refreshMrList(state, cx, deps)
				end, function(err: any)
					if not isCurrentGen(state, gen) then
						return
					end
					state.mrLoading = false
					state.mrError = formatMrRpcError(err, "获取 GitLab 项目列表")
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

			requestMrCore(bridge, "gitlab.listProjects", {}, function(projRes: any)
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
					R.refreshMrList(state, cx, deps)
					return
				end

				updateLoadingAndRender()
			end, function(err: any)
				if not isCurrentGen(state, activeGen) then
					return
				end
				listProjectsPending = 0
				listProjectsErrored = true
				state.mrError = formatMrRpcError(err, "获取 GitLab 项目列表")
				updateLoadingAndRender()
			end)

			if not isCurrentGen(state, activeGen) then
				return
			end

			requestMrCore(bridge, "gitlab.listMrs", { projectId = wantedPidStr, state = "opened" }, function(listRes: any)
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
				R.refreshMrDetail(state, cx, deps, {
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
				state.mrError = formatMrRpcError(err, "获取合并请求列表")
				updateLoadingAndRender()
			end)

			if wantedMrIid ~= nil and isCurrentGen(state, gen) then
				local specIid: number = wantedMrIid
				requestMrCore(bridge, "gitlab.getMr", { projectId = wantedPidStr, iid = specIid }, function(mrRes: any)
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
					state.mrError = formatMrRpcError(err, "获取合并请求详情")
					detailPending -= 1
					updateLoadingAndRender()
				end)

				if isCurrentGen(state, gen) then
					requestMrCore(bridge, "gitlab.getMrDiff", { projectId = wantedPidStr, iid = specIid }, function(diffRes: any)
						if not isCurrentGen(state, gen) then
							return
						end
						applyMrDiffResult(md, mp, diffRes, ensureSelectedDiffLeaf)
						detailPending -= 1
						updateLoadingAndRender()
					end, function(err: any)
						if not isCurrentGen(state, gen) then
							return
						end
						state.mrError = formatMrRpcError(err, "获取合并请求变更文件")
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
			state.mrError = formatMrRpcError(err, "读取 GitLab 配置")
			scheduleRender(cx, deps)
		end)
	end

	return R
end

return M
