--!nonstrict
-- Pure mappings from MR panel button clicks to structured Core intents. Zero require.

local M = {}

M.INTENTS = {
	openNativeReview = "open_native_review",
	adoptFinding = "adopt_finding",
	replyMrDiscussion = "reply_mr_discussion",
	dismissFinding = "dismiss_finding",
}

local function idField(v, primary, secondary)
	if type(v) == "table" then
		return v[primary] or (secondary and v[secondary]) or v.id
	end
	return v
end

local function mergeCtx(a, b, c)
	local ctx = {}
	if type(a) == "table" then
		for k, v in pairs(a) do
			ctx[k] = v
		end
	end
	if type(b) == "table" then
		for k, v in pairs(b) do
			ctx[k] = v
		end
	end
	if type(c) == "table" then
		for k, v in pairs(c) do
			ctx[k] = v
		end
	end
	return ctx
end

local function mrIidOf(v, ctx)
	if type(v) == "table" and (v.mrIid ~= nil or v.iid ~= nil) and (ctx == nil or ctx.mrIid == nil) then
		return v.mrIid or v.iid
	end
	return (type(ctx) == "table" and (ctx.mrIid or ctx.iid)) or nil
end

function M.openNativeReview(fileOrCtx, pathOrModel, maybeModel)
	local ctx = mergeCtx(type(fileOrCtx) == "table" and fileOrCtx or nil, type(pathOrModel) == "table" and pathOrModel or nil, type(maybeModel) == "table" and maybeModel or nil)
	local pathVal
	if type(fileOrCtx) == "string" then
		pathVal = fileOrCtx
	elseif type(fileOrCtx) == "table" then
		pathVal = fileOrCtx.filePath or fileOrCtx.newPath or fileOrCtx.path
	end
	if type(pathOrModel) == "string" and pathVal == nil then
		pathVal = pathOrModel
	end
	pathVal = pathVal or ctx.filePath or ctx.newPath or ctx.path

	local iid = ctx.mrIid or ctx.iid or (type(maybeModel) == "table" and (maybeModel.selectedMrIid or maybeModel.mrIid)) or nil
	local mergeBase = ctx.mergeBaseSha or ctx.baseSha
	local headSha = ctx.headSha
	local source = nil
	if mergeBase ~= nil and headSha ~= nil then
		source = { kind = "range", oldest = tostring(mergeBase), newest = tostring(headSha) }
	end

	return {
		intent = "open_native_review",
		action = "open_native_review",
		type = "open_native_review",
		kind = "open_native_review",
		mrIid = iid,
		iid = iid,
		project = ctx.project or ctx.projectId or ctx.projectPath,
		repoRoot = ctx.repoRoot or ctx.repo,
		repo = ctx.repoRoot or ctx.repo,
		path = pathVal,
		filePath = pathVal,
		mergeBaseSha = mergeBase,
		headSha = headSha,
		source = source,
		pane = ctx.pane,
		how = ctx.how,
		confirm = false,
		requiresConfirmation = false,
	}
end

function M.adoptFinding(findingOrId, ctx)
	local fid = idField(findingOrId, "findingId", "id")
	local ctxT = type(ctx) == "table" and ctx or {}
	local item = type(findingOrId) == "table" and findingOrId or {}
	return {
		intent = "adopt_finding",
		action = "adopt_finding",
		type = "adopt_finding",
		kind = "adopt_finding",
		findingId = fid ~= nil and tostring(fid) or nil,
		mrIid = item.mrIid or item.mr_iid or mrIidOf(findingOrId, ctxT),
		iid = item.mrIid or item.mr_iid or mrIidOf(findingOrId, ctxT),
		project = ctxT.project or item.project,
		path = item.path or item.newPath or item.filePath or ctxT.path,
		line = item.line or item.newLine,
		title = item.title,
		severity = item.severity or item.tone,
		confirm = false,
		requiresConfirmation = false,
	}
end

function M.replyMrDiscussion(discussionOrId, bodyOrCtx, maybeCtx, confirmedFlag)
	local ctx = mergeCtx(type(bodyOrCtx) == "table" and bodyOrCtx or nil, type(maybeCtx) == "table" and maybeCtx or nil)
	local body = type(bodyOrCtx) == "string" and bodyOrCtx or (type(discussionOrId) == "table" and discussionOrId.replyBody) or ctx.body or ""
	local did = idField(discussionOrId, "discussionId", "id")
	if did == nil and type(discussionOrId) == "table" then
		did = discussionOrId.discussion_id
	end
	local isConfirmed = confirmedFlag == true or ctx.confirmed == true
	return {
		intent = "reply_mr_discussion",
		action = "reply_mr_discussion",
		type = "reply_mr_discussion",
		kind = "reply_mr_discussion",
		discussionId = did ~= nil and tostring(did) or nil,
		discussion_id = did ~= nil and tostring(did) or nil,
		mrIid = ctx.mrIid or ctx.iid or (type(discussionOrId) == "table" and discussionOrId.mrIid),
		iid = ctx.mrIid or ctx.iid or (type(discussionOrId) == "table" and discussionOrId.mrIid),
		project = ctx.project or (type(discussionOrId) == "table" and discussionOrId.project),
		body = tostring(body),
		confirm = not isConfirmed,
		requiresConfirmation = not isConfirmed,
		requiresConfirm = not isConfirmed,
		needsConfirmation = not isConfirmed,
		confirmed = isConfirmed,
	}
end

function M.confirmReplyIntent(intent)
	if type(intent) ~= "table" then
		return intent
	end
	local out = mergeCtx(intent)
	out.confirm = false
	out.requiresConfirmation = false
	out.requiresConfirm = false
	out.needsConfirmation = false
	out.confirmed = true
	return out
end

function M.dismissFinding(findingOrId, ctx)
	local fid = idField(findingOrId, "findingId", "id")
	local ctxT = type(ctx) == "table" and ctx or {}
	local item = type(findingOrId) == "table" and findingOrId or {}
	return {
		intent = "dismiss_finding",
		action = "dismiss_finding",
		type = "dismiss_finding",
		kind = "dismiss_finding",
		findingId = fid ~= nil and tostring(fid) or nil,
		mrIid = item.mrIid or item.mr_iid or mrIidOf(findingOrId, ctxT),
		iid = item.mrIid or item.mr_iid or mrIidOf(findingOrId, ctxT),
		project = ctxT.project or item.project,
		reason = ctxT.reason,
		confirm = false,
		requiresConfirmation = false,
	}
end

function M.mapButtonClick(ev, model)
	if type(ev) ~= "table" then
		return nil
	end
	local key = tostring(ev.key or "")
	local actionName = ev.action or ev.intent or ev.dataAction or ev["data-action"] or ev.name
	local ctx = mergeCtx(model)
	if type(ev.value) == "table" then
		ctx = mergeCtx(ctx, ev.value)
	end

	local explicitKind = actionName
	if type(explicitKind) ~= "string" or explicitKind == "" or explicitKind == "click" then
		explicitKind = nil
	end
	if explicitKind == nil then
		if key == "mr-open-native-review" or string.find(key, "^mr%-native:") or string.find(key, "^mr%-native%-review") or string.find(key, "^mr%-open%-native") then
			explicitKind = "open_native_review"
		elseif string.find(key, "^mr%-adopt:") or key == "adopt_finding" then
			explicitKind = "adopt_finding"
		elseif string.find(key, "^mr%-reply:") or key == "reply_mr_discussion" then
			explicitKind = "reply_mr_discussion"
		elseif string.find(key, "^mr%-dismiss:") or key == "dismiss_finding" then
			explicitKind = "dismiss_finding"
		end
	end

	local ctxFromEv = mergeCtx(ctx, ev)
	if explicitKind == "open_native_review" then
		return M.openNativeReview(ctxFromEv, ev.path or ev.filePath or (type(ev.value) == "string" and ev.value or nil), model)
	elseif explicitKind == "adopt_finding" then
		local fid = ctxFromEv.findingId or ctxFromEv.id or string.match(key, "^mr%-adopt:(.+)$") or (type(ev.value) == "string" and ev.value or nil)
		return M.adoptFinding({ findingId = fid, path = ev.path, line = ev.line }, ctxFromEv)
	elseif explicitKind == "reply_mr_discussion" then
		local did = ctxFromEv.discussionId or ctxFromEv.id or string.match(key, "^mr%-reply:(.+)$")
		return M.replyMrDiscussion({ discussionId = did }, ev.body or (type(ev.value) == "string" and ev.value or nil), ctxFromEv)
	elseif explicitKind == "dismiss_finding" then
		local fid = ctxFromEv.findingId or ctxFromEv.id or string.match(key, "^mr%-dismiss:(.+)$")
		return M.dismissFinding({ findingId = fid }, ctxFromEv)
	end

	local filePath = string.match(key, "^mr%-file:(.+)$")
	if filePath then
		return { type = "diff_file_selected", selectedDiffFile = filePath, path = filePath, action = "select_diff_file" }
	end
	local mrIidStr = string.match(key, "^mr%-row:(.+)$") or string.match(key, "^mr%-mr:(.+)$")
	if mrIidStr then
		return { type = "mr_selected", mrIid = tonumber(mrIidStr) or mrIidStr, selectedMrIid = tonumber(mrIidStr) or mrIidStr, action = "select_mr" }
	end

	return nil
end

M.intentForEvent = M.mapButtonClick
M.mapClick = M.mapButtonClick

return M
