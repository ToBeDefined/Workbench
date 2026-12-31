--!nonstrict
-- Pure reducer state for Mission Control MR tab. Zero require, side-effect free.

local M = {}

local function shallowCopy(t)
	local out = {}
	if type(t) == "table" then
		for k, v in pairs(t) do
			out[k] = v
		end
	end
	return out
end

local function firstFilePath(model)
	if type(model) ~= "table" then
		return nil
	end
	local files = model.files or model.diffFiles or (type(model.diff) == "table" and model.diff.files) or (type(model.mrDiff) == "table" and model.mrDiff.files)
	if type(files) == "table" and type(files[1]) == "table" then
		return files[1].newPath or files[1].path or files[1].oldPath
	end
	return nil
end

function M.init(initial)
	local initTbl = type(initial) == "table" and initial or {}
	local selectedDiff = initTbl.selectedDiffFile
	if selectedDiff == nil then
		selectedDiff = initTbl.selectedFile
	end
	if selectedDiff == nil and initTbl.selectFirstFile == true then
		selectedDiff = firstFilePath(initTbl)
	end
	return {
		selectedProjectId = initTbl.selectedProjectId or initTbl.projectId,
		selectedMrIid = initTbl.selectedMrIid or initTbl.mrIid,
		selectedDiffFile = selectedDiff,
		selectedFile = selectedDiff,
		ciExpanded = initTbl.ciExpanded == true,
		findingActionMenuFor = initTbl.findingActionMenuFor,
		mrTab = initTbl.mrTab or initTbl.subTab or "mr",
	}
end

function M.nativeTokenForFile(fileOrPath, index)
	local pathStr = ""
	if type(fileOrPath) == "table" then
		pathStr = tostring(fileOrPath.nativeTokenPath or fileOrPath.newPath or fileOrPath.path or fileOrPath.oldPath or "")
	else
		pathStr = tostring(fileOrPath or "")
	end
	local sanitized = string.gsub(pathStr, "[^A-Za-z0-9_.-]", "_")
	if #sanitized > 96 then
		sanitized = string.sub(sanitized, 1, 96)
	end
	return "mr-native-" .. tostring(index or 1) .. "-" .. sanitized
end

function M.resolveNativeToken(file, index, model)
	if type(file) == "table" then
		if type(file.nativeToken) == "string" and file.nativeToken ~= "" then
			return file.nativeToken
		end
		if type(file.nativeLeafToken) == "string" and file.nativeLeafToken ~= "" then
			return file.nativeLeafToken
		end
		if type(file.token) == "string" and file.token ~= "" and not string.find(file.token, "\n") then
			return file.token
		end
	end
	if type(model) == "table" and type(model.nativeLeafTokens) == "table" and type(file) == "table" then
		local p = file.newPath or file.path or file.oldPath
		if p ~= nil and type(model.nativeLeafTokens[p]) == "string" then
			return model.nativeLeafTokens[p]
		end
	end
	return M.nativeTokenForFile(file, index)
end

function M.reduce(state, action)
	if type(action) ~= "table" then
		return shallowCopy(state)
	end
	local s = type(state) == "table" and state or M.init({})
	local nextState = shallowCopy(s)
	local kind = action.type or action.action or action.name

	if kind == "select_project" or kind == "project_selected" then
		local pid = action.selectedProjectId or action.projectId or action.id
		nextState.selectedProjectId = pid ~= nil and tostring(pid) or nil
		nextState.selectedMrIid = nil
		nextState.selectedDiffFile = nil
		nextState.selectedFile = nil
		nextState.findingActionMenuFor = nil
	elseif kind == "select_mr" or kind == "mr_selected" or kind == "mr_selected_locally" then
		nextState.selectedMrIid = action.selectedMrIid or action.mrIid or action.iid or action.id
		nextState.selectedDiffFile = nil
		nextState.selectedFile = nil
		nextState.findingActionMenuFor = nil
	elseif kind == "select_diff_file" or kind == "diff_file_selected" or kind == "file_selected" then
		local p = action.selectedDiffFile or action.path or action.file or action.newPath or action.filePath
		nextState.selectedDiffFile = p
		nextState.selectedFile = p
		nextState.findingActionMenuFor = nil
	elseif kind == "toggle_ci" or kind == "ci_toggled" then
		if action.expanded ~= nil then
			nextState.ciExpanded = action.expanded == true
		else
			nextState.ciExpanded = not (s.ciExpanded == true)
		end
	elseif kind == "set_ci_expanded" or kind == "ci_expanded_set" then
		nextState.ciExpanded = action.expanded == true or action.ciExpanded == true
	elseif kind == "open_finding_actions" or kind == "finding_menu_opened" then
		nextState.findingActionMenuFor = action.findingActionMenuFor or action.findingId or action.id
	elseif kind == "close_finding_actions" or kind == "finding_menu_closed" or kind == "dismiss_finding_menu" then
		nextState.findingActionMenuFor = nil
	elseif kind == "mr_tab_changed" or kind == "mr_subtab_changed" then
		nextState.mrTab = action.tab or action.mrTab or s.mrTab or "mr"
	end

	return nextState
end

M.applyEvent = M.reduce
M.update = M.reduce

return M
