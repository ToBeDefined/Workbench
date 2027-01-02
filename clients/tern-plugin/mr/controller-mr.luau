--!nonstrict
-- Host-side controller for the Mission Control MR tab.
-- Wires MR loading to live workstation-server `gitlab.*` local:read RPCs with explicit error surfacing.

local mrModel = require("./model-mr")
local mrActions = require("./actions-mr")
local refreshMrMod = require("./refresh-mr")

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

local refreshMr = refreshMrMod.create({
	requestMrCore = M.requestMrCore,
	formatMrRpcError = M.formatMrRpcError,
	buildDiffLeafText = M.buildDiffLeafText,
	ensureSelectedDiffLeaf = ensureSelectedDiffLeaf,
	scheduleRender = scheduleRender,
	readSavedProjectId = readSavedProjectId,
	saveProjectId = saveProjectId,
})

M.refreshMrDetail = refreshMr.refreshMrDetail
M.refreshMrList = refreshMr.refreshMrList
M.refreshMrFromCore = refreshMr.refreshMrFromCore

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
			if type(state.mrData) == "table" and type(state.mrData.findings) == "table" then
				for _, f in ipairs(state.mrData.findings) do
					if type(f) == "table" and tostring(f.findingId or f.id) == itemId then
						f.dismissed = true
					end
				end
			end
			state.mrNotice = "已忽略审查发现 " .. tostring(intent.findingId)
			scheduleRender(cx, deps)
			return true
		end
		return false
	end

	return false
end

function M.collectReviewFindings(state: any): { [string]: any }
	local st = type(state) == "table" and state or {}
	local md = type(st.mrData) == "table" and st.mrData or {}
	local mp = type(st.mrPanel) == "table" and st.mrPanel or {}
	local findings = if type(md.findings) == "table"
		then md.findings
		elseif type(st.findings) == "table" then st.findings
		else {}
	local discussions = if type(md.discussions) == "table" then md.discussions else {}
	local mr = type(md.mr) == "table" and md.mr or nil
	local mrIid = mp.selectedMrIid or md.selectedMrIid or (mr ~= nil and (mr.iid or mr.mrIid) or nil)
	local baseSha = md.baseSha or (mr ~= nil and (mr.mergeBaseSha or mr.baseSha or (type(mr.diffRefs) == "table" and mr.diffRefs.base_sha)) or nil)
	local headSha = md.headSha or (mr ~= nil and (mr.headSha or mr.sha or (type(mr.diffRefs) == "table" and mr.diffRefs.head_sha)) or nil)
	local repo = md.repoRoot or md.repo or (mr ~= nil and (mr.repoRoot or mr.repo) or nil)
	local source = nil
	if type(baseSha) == "string" and baseSha ~= "" and type(headSha) == "string" and headSha ~= "" then
		source = { kind = "range", oldest = baseSha, newest = headSha }
	end
	local mrReview = nil
	if mr ~= nil or baseSha ~= nil or headSha ~= nil or #discussions > 0 or #findings > 0 then
		mrReview = {
			mrIid = mrIid,
			repo = repo,
			mergeBaseSha = baseSha,
			headSha = headSha,
			source = source,
			findings = findings,
			discussions = discussions,
			webUrl = resolveWebUrl(st),
		}
	end
	return {
		active = true,
		findings = findings,
		discussions = discussions,
		mr = mr,
		mrIid = mrIid,
		selectedProjectId = mp.selectedProjectId or md.selectedProjectId,
		mergeBaseSha = baseSha,
		headSha = headSha,
		repo = repo,
		source = source,
		mrReview = mrReview,
	}
end

function M.handleReviewIpcAction(state: any, payload: any, cx: any, deps: any): { [string]: any }
	if type(state) ~= "table" or type(payload) ~= "table" then
		return { handled = false, reason = "invalid_payload" }
	end
	state.mrPanel = type(state.mrPanel) == "table" and state.mrPanel or mrModel.init({})
	state.mrData = type(state.mrData) == "table" and state.mrData or {}
	local panel = state.mrPanel
	local nested = type(payload.intent) == "table" and payload.intent or {}
	local op = tostring(payload.op or "")
	local rawAction = tostring(payload.action or nested.action or nested.intent or nested.type or payload.kind or "")
	local findingId = payload.findingId or nested.findingId
	local discussionId = payload.discussionId or nested.discussionId or payload.commentId or nested.commentId
	local mrIid = tonumber(payload.mrIid or nested.mrIid) or panel.selectedMrIid
	local path = payload.path or nested.path

	if rawAction == "adopt_finding" or rawAction == "adoptFinding" then
		if findingId == nil or tostring(findingId) == "" then
			return { handled = false, active = true, op = op, reason = "missing_finding_id" }
		end
		local ok = M.handleMrHostEvent(state, "mr-intent:adopt_finding", tostring(findingId), mrIid, cx, deps)
		return {
			handled = ok,
			active = true,
			op = op,
			action = "adopt_finding",
			findingId = tostring(findingId),
			mrIid = mrIid,
			notice = state.mrNotice,
		}
	end

	if rawAction == "dismiss_finding" or rawAction == "dismissFinding" then
		if findingId == nil or tostring(findingId) == "" then
			return { handled = false, active = true, op = op, reason = "missing_finding_id" }
		end
		local ok = M.handleMrHostEvent(state, "mr-intent:dismiss_finding", tostring(findingId), mrIid, cx, deps)
		return {
			handled = ok,
			active = true,
			op = op,
			action = "dismiss_finding",
			findingId = tostring(findingId),
			mrIid = mrIid,
			notice = state.mrNotice,
		}
	end

	if rawAction == "open_native_review" or rawAction == "openNativeReview" then
		local ok = M.handleMrHostEvent(state, "mr-intent:open_native_review", tostring(path or ""), mrIid, cx, deps)
		return {
			handled = ok,
			active = true,
			op = op,
			action = "open_native_review",
			mrIid = mrIid,
			path = path,
			notice = state.mrNotice,
		}
	end

	if rawAction == "open_finding" or rawAction == "openFinding" or (rawAction == "finding" and findingId ~= nil) then
		if findingId == nil or tostring(findingId) == "" then
			return { handled = false, active = true, op = op, reason = "missing_finding_id" }
		end
		local fidStr = tostring(findingId)
		panel.findingActionMenuFor = fidStr
		if type(path) == "string" and path ~= "" then
			panel.selectedDiffFile = path
			panel.selectedFile = path
		end
		if mrIid ~= nil then
			panel.selectedMrIid = mrIid
		end
		state.activeTab = "mr"
		state.selectedTab = "mr"
		state.mrNotice = "已定位审查发现 " .. fidStr
		scheduleRender(cx, deps)
		return {
			handled = true,
			active = true,
			op = op,
			action = "open_finding",
			findingId = fidStr,
			mrIid = mrIid,
			path = path,
			notice = state.mrNotice,
		}
	end

	if rawAction == "open_mr_discussion" or rawAction == "openDiscussion" or rawAction == "reply_mr_discussion" or (rawAction == "discussion" and discussionId ~= nil) then
		if discussionId == nil or tostring(discussionId) == "" then
			return { handled = false, active = true, op = op, reason = "missing_discussion_id" }
		end
		local didStr = tostring(discussionId)
		panel.selectedDiscussionId = didStr
		if type(path) == "string" and path ~= "" then
			panel.selectedDiffFile = path
			panel.selectedFile = path
		end
		if mrIid ~= nil then
			panel.selectedMrIid = mrIid
		end
		state.activeTab = "mr"
		state.selectedTab = "mr"
		state.mrNotice = "已定位讨论 " .. didStr
		scheduleRender(cx, deps)
		return {
			handled = true,
			active = true,
			op = op,
			action = if rawAction == "reply_mr_discussion" then "reply_mr_discussion" else "open_mr_discussion",
			discussionId = didStr,
			mrIid = mrIid,
			path = path,
			notice = state.mrNotice,
		}
	end

	return {
		handled = false,
		active = true,
		op = op,
		action = rawAction,
		reason = "unsupported_action",
	}
end

return M
