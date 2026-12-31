--!nonstrict
-- Pure Mission Control MR tab renderer against passed-in `ui` bundle/recorder object.
-- Uses ui.el / ui.text / ui.attr / ui.classes / ui.bind / ui.embed. Zero require.

local M = {}

local function nativeTokenForFile(fileOrPath, index)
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

local function resolveNativeToken(file, index, model)
	if type(file) == "table" then
		if type(file.nativeToken) == "string" and file.nativeToken ~= "" then
			return file.nativeToken
		end
		if type(file.nativeLeafToken) == "string" and file.nativeLeafToken ~= "" then
			return file.nativeLeafToken
		end
	end
	if type(model) == "table" and type(model.nativeLeafTokens) == "table" and type(file) == "table" then
		local p = file.newPath or file.path or file.oldPath
		if p ~= nil and type(model.nativeLeafTokens[p]) == "string" then
			return model.nativeLeafTokens[p]
		end
	end
	return nativeTokenForFile(file, index)
end

M.nativeTokenForFile = nativeTokenForFile
M.resolveNativeToken = resolveNativeToken

local function elText(ui, key, parent, tag, text, classes)
	ui.el(key, parent, tag)
	if classes ~= nil then
		ui.classes(key, classes)
	end
	ui.text(key, tostring(text))
end

local function severityTone(sev)
	local s = tostring(sev or "info"):lower()
	if s == "critical" or s == "high" or s == "blocker" or s == "error" or s == "danger" then
		return "error", "critical"
	elseif s == "warning" or s == "warn" or s == "medium" then
		return "warning", "warning"
	end
	return "info", "info"
end

local function isOutdated(item)
	if type(item) ~= "table" then
		return false
	end
	if item.outdatedPosition == true or item.outdated == true or item.isOutdated == true then
		return true
	end
	if type(item.annotations) == "table" and #item.annotations == 0 and item.annotatable == false then
		return true
	end
	return false
end

local function extractFiles(m)
	if type(m.files) == "table" and #m.files > 0 then
		return m.files
	end
	if type(m.diffFiles) == "table" then
		return m.diffFiles
	end
	if type(m.mrDiff) == "table" and type(m.mrDiff.files) == "table" then
		return m.mrDiff.files
	end
	if type(m.diff) == "table" and type(m.diff.files) == "table" then
		return m.diff.files
	end
	return {}
end

function M.renderMrTab(ui, model, deps)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local mrViewState = type(m.mrState) == "table" and m.mrState or m

	local mrs = m.mrs or m.mergeRequests or m.mrList or {}
	if type(mrs) ~= "table" then
		mrs = {}
	end
	local files = extractFiles(m)
	local selectedMrIid = m.selectedMrIid or mrViewState.selectedMrIid or (type(m.mr) == "table" and (m.mr.iid or m.mr.mrIid)) or m.mrIid

	local selectedDiffFile = m.selectedDiffFile or m.selectedFile or mrViewState.selectedDiffFile or mrViewState.selectedFile
	if selectedDiffFile ~= nil then
		selectedDiffFile = tostring(selectedDiffFile)
	end

	local selFile = nil
	for i, f in ipairs(files) do
		if type(f) == "table" then
			local p = tostring(f.newPath or f.path or f.oldPath or "")
			if selectedDiffFile == nil and i == 1 then
				selectedDiffFile = p
				selFile = f
			elseif selectedDiffFile ~= nil and (p == selectedDiffFile or tostring(f.oldPath or "") == selectedDiffFile) then
				selectedDiffFile = p
				selFile = f
				break
			end
		end
	end

	ui.el("mr-root", "", "section")
	ui.classes("mr-root", "workstation-view workstation-mr-tab")
	ui.attr("mr-root", "data-mr-iid", selectedMrIid ~= nil and tostring(selectedMrIid) or "")

	ui.el("mr-list-section", "mr-root", "section")
	elText(ui, "mr-list-title", "mr-list-section", "h2", "Merge requests (" .. tostring(#mrs) .. ")")

	for i, item in ipairs(mrs) do
		if i > 100 then
			break
		end
		if type(item) == "table" and (item.iid ~= nil or item.mrIid ~= nil) then
			local iid = tostring(item.iid or item.mrIid)
			local key = "mr-row:" .. iid
			local isSel = selectedMrIid ~= nil and tostring(selectedMrIid) == iid
			local label = (tostring(item.title or "MR !" .. iid)) .. " (!" .. iid .. ")"
			if sh and sh.toggleButton then
				sh.toggleButton(ui, key, "mr-list-section", label, isSel, {
					baseClass = "workstation-mr-row",
					activeClass = "selected",
					attrs = {
						["data-mr-iid"] = iid,
						["data-action"] = "select_mr",
					},
				})
			else
				ui.el(key, "mr-list-section", "button")
				ui.classes(key, isSel and "workstation-mr-row selected" or "workstation-mr-row")
				ui.attr(key, "type", "button")
				ui.attr(key, "aria-pressed", isSel and "true" or "false")
				ui.attr(key, "data-mr-iid", iid)
				ui.attr(key, "data-action", "select_mr")
				ui.text(key, label)
				ui.bind(key, "click")
			end
		end
	end

	ui.el("mr-diff-section", "mr-root", "section")
	elText(ui, "mr-files-title", "mr-diff-section", "h2", "Changed files (" .. tostring(#files) .. ")")

	local tokensByFile = {}
	local selectedToken = nil
	local selectedEmbedKey = "mr-native-embed"

	for i, f in ipairs(files) do
		if i > 500 then
			break
		end
		if type(f) == "table" then
			local p = tostring(f.newPath or f.path or f.oldPath or "")
			local token = resolveNativeToken(f, i, m)
			tokensByFile[p] = token
			local fKey = "mr-file:" .. tostring(i) .. ":" .. p
			local isSel = p == selectedDiffFile
			if sh and sh.toggleButton then
				sh.toggleButton(ui, fKey, "mr-diff-section", p, isSel, {
					baseClass = "workstation-mr-file",
					activeClass = "selected",
					attrs = {
						["data-file-path"] = p,
						["data-path"] = p,
						["data-native-token"] = token,
						["data-action"] = "select_diff_file",
					},
				})
			else
				ui.el(fKey, "mr-diff-section", "button")
				ui.classes(fKey, isSel and "workstation-mr-file selected" or "workstation-mr-file")
				ui.attr(fKey, "type", "button")
				ui.attr(fKey, "aria-pressed", isSel and "true" or "false")
				ui.attr(fKey, "data-file-path", p)
				ui.attr(fKey, "data-path", p)
				ui.attr(fKey, "data-native-token", token)
				ui.attr(fKey, "data-action", "select_diff_file")
				ui.text(fKey, p)
				ui.bind(fKey, "click")
			end

			if isSel then
				selectedToken = token
			end
		end
	end

	if selFile ~= nil and selectedToken ~= nil then
		ui.el(selectedEmbedKey, "mr-diff-section", "div")
		ui.classes(selectedEmbedKey, "workstation-mr-native-embed")
		ui.attr(selectedEmbedKey, "data-native-token", selectedToken)
		ui.attr(selectedEmbedKey, "data-file-path", selectedDiffFile or "")
		ui.embed(selectedEmbedKey, "native", selectedToken)
	else
		elText(ui, "mr-diff-empty", "mr-diff-section", "p", "Select a file to view its diff.")
	end

	local nativeBtnKey = "mr-open-native-review"
	ui.el(nativeBtnKey, "mr-diff-section", "button")
	ui.classes(nativeBtnKey, "workstation-btn workstation-mr-open-native")
	ui.attr(nativeBtnKey, "type", "button")
	ui.attr(nativeBtnKey, "data-action", "open_native_review")
	ui.attr(nativeBtnKey, "data-path", selectedDiffFile or "")
	ui.text(nativeBtnKey, "Open native review")
	ui.bind(nativeBtnKey, "click")

	-- CI jobs section (expandable via model.ciExpanded)
	local ciExpanded = m.ciExpanded == true or mrViewState.ciExpanded == true
	ui.el("mr-ci-section", "mr-root", "section")
	local ciToggleKey = "mr-ci-toggle"
	local ciToggleLabel = ciExpanded and "CI jobs (expanded)" or "CI jobs (collapsed)"
	if sh and sh.disclosureButton then
		sh.disclosureButton(ui, ciToggleKey, "mr-ci-section", ciToggleLabel, ciExpanded, {
			classes = "workstation-mr-ci-toggle",
			attrs = { ["data-action"] = "toggle_ci" },
		})
	else
		ui.el(ciToggleKey, "mr-ci-section", "button")
		ui.classes(ciToggleKey, "workstation-mr-ci-toggle")
		ui.attr(ciToggleKey, "type", "button")
		ui.attr(ciToggleKey, "data-action", "toggle_ci")
		ui.attr(ciToggleKey, "aria-expanded", ciExpanded and "true" or "false")
		ui.attr(ciToggleKey, "data-expanded", ciExpanded and "true" or "false")
		ui.text(ciToggleKey, ciToggleLabel)
		ui.bind(ciToggleKey, "click")
	end

	local ciJobs = m.ciJobs or m.jobs or (type(m.ci) == "table" and m.ci.jobs) or {}
	if type(ciJobs) ~= "table" then
		ciJobs = {}
	end
	if ciExpanded then
		ui.el("mr-ci-table", "mr-ci-section", "div")
		ui.classes("mr-ci-table", "workstation-mr-ci-table")
		for i, job in ipairs(ciJobs) do
			if i > 200 then
				break
			end
			if type(job) == "table" then
				local jid = tostring(job.id or i)
				local rowKey = "mr-ci-row:" .. jid
				ui.el(rowKey, "mr-ci-table", "div")
				ui.classes(rowKey, "workstation-mr-ci-row")
				ui.attr(rowKey, "data-job-id", jid)
				elText(ui, rowKey .. "-name", rowKey, "span", tostring(job.name or "job"))
				local st = tostring(job.status or job.normalized or "unknown")
				local badgeKey = rowKey .. "-status"
				ui.el(badgeKey, rowKey, "span")
				ui.classes(badgeKey, "workstation-badge workstation-ci-" .. st)
				ui.attr(badgeKey, "data-status", st)
				ui.text(badgeKey, st)
			end
		end
	end

	-- Findings list with severity badges, outdated markers and action intents.
	local findings = m.findings or m.annotations or {}
	if type(findings) ~= "table" then
		findings = {}
	end
	ui.el("mr-findings-section", "mr-root", "section")
	elText(ui, "mr-findings-title", "mr-findings-section", "h2", "Findings (" .. tostring(#findings) .. ")")

	local menuFor = m.findingActionMenuFor or mrViewState.findingActionMenuFor
	local renderedFindings = 0
	for i, f in ipairs(findings) do
		if i > 200 then
			break
		end
		if type(f) == "table" then
			renderedFindings += 1
			local fid = tostring(f.findingId or f.id or ("idx-" .. tostring(i)))
			local rowKey = "mr-finding:" .. fid
			local outdated = isOutdated(f)
			ui.el(rowKey, "mr-findings-section", "div")
			ui.classes(rowKey, outdated and "workstation-mr-finding outdated" or "workstation-mr-finding")
			ui.attr(rowKey, "data-finding-id", fid)
			ui.attr(rowKey, "data-outdated", outdated and "true" or "false")
			if not outdated and (f.path or f.newPath) ~= nil then
				ui.attr(rowKey, "data-path", tostring(f.path or f.newPath))
			end

			local tone, sevLabel = severityTone(f.severity or f.tone)
			ui.attr(rowKey, "data-tone", tone)
			ui.el(rowKey .. "-sev", rowKey, "span")
			ui.classes(rowKey .. "-sev", "workstation-badge workstation-sev-" .. tone)
			ui.attr(rowKey .. "-sev", "data-tone", tone)
			ui.text(rowKey .. "-sev", tostring(f.severity or sevLabel))

			elText(ui, rowKey .. "-text", rowKey, "p", tostring(f.title or f.body or f.text or "Finding"))

			if outdated then
				elText(ui, rowKey .. "-outdated", rowKey, "span", "outdated position")
			end

			if menuFor ~= nil and tostring(menuFor) == fid then
				local menuKey = rowKey .. "-menu"
				ui.el(menuKey, rowKey, "div")
				ui.attr(menuKey, "data-menu-for", fid)
			end

			local adoptKey = "mr-adopt:" .. fid
			ui.el(adoptKey, rowKey, "button")
			ui.attr(adoptKey, "type", "button")
			ui.attr(adoptKey, "data-action", "adopt_finding")
			ui.attr(adoptKey, "data-finding-id", fid)
			ui.text(adoptKey, "Adopt")
			ui.bind(adoptKey, "click")

			local dismissKey = "mr-dismiss:" .. fid
			ui.el(dismissKey, rowKey, "button")
			ui.attr(dismissKey, "type", "button")
			ui.attr(dismissKey, "data-action", "dismiss_finding")
			ui.attr(dismissKey, "data-finding-id", fid)
			ui.text(dismissKey, "Dismiss")
			ui.bind(dismissKey, "click")
		end
	end

	-- Discussions list: outdated positions stay list-only (never emit line jump action).
	local discussions = m.discussions or {}
	if type(discussions) == "table" and #discussions > 0 then
		ui.el("mr-discussions-section", "mr-root", "section")
		elText(ui, "mr-discussions-title", "mr-discussions-section", "h2", "Discussions (" .. tostring(#discussions) .. ")")
		for i, disc in ipairs(discussions) do
			if i > 200 then
				break
			end
			if type(disc) == "table" then
				local did = tostring(disc.id or disc.discussionId or i)
				local rowKey = "mr-discussion:" .. did
				local outdated = isOutdated(disc)
				ui.el(rowKey, "mr-discussions-section", "div")
				ui.classes(rowKey, outdated and "workstation-mr-discussion outdated" or "workstation-mr-discussion")
				ui.attr(rowKey, "data-discussion-id", did)
				ui.attr(rowKey, "data-outdated", outdated and "true" or "false")
				local firstBody = tostring(disc.body or (type(disc.notes) == "table" and type(disc.notes[1]) == "table" and disc.notes[1].body) or "Discussion")
				elText(ui, rowKey .. "-body", rowKey, "p", firstBody)
				if outdated then
					elText(ui, rowKey .. "-badge", rowKey, "span", "outdated")
				else
					local line = tonumber(disc.line or (type(disc.position) == "table" and (disc.position.new_line or disc.position.newLine)) or 0) or 0
					if line > 0 then
						ui.attr(rowKey, "data-line", tostring(line))
						ui.attr(rowKey, "data-path", tostring(disc.path or (type(disc.position) == "table" and disc.position.new_path) or ""))
					end
					local replyKey = "mr-reply:" .. did
					ui.el(replyKey, rowKey, "button")
					ui.attr(replyKey, "type", "button")
					ui.attr(replyKey, "data-action", "reply_mr_discussion")
					ui.attr(replyKey, "data-discussion-id", did)
					ui.text(replyKey, "Reply (confirm)")
					ui.bind(replyKey, "click")
				end
			end
		end
	end

	return {
		embedToken = selectedToken,
		embedKey = selectedToken ~= nil and selectedEmbedKey or nil,
		selectedDiffFile = selectedDiffFile,
		tokensByFile = tokensByFile,
		renderedFindings = renderedFindings,
	}
end

M.render = M.renderMrTab

return M
