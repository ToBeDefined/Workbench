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
		return "error", "严重"
	elseif s == "warning" or s == "warn" or s == "medium" then
		return "warning", "警告"
	end
	return "info", "提示"
end

local function statusTextCn(st)
	local s = tostring(st or ""):lower()
	if s == "opened" or s == "open" then
		return "进行中"
	elseif s == "merged" then
		return "已合并"
	elseif s == "closed" then
		return "已关闭"
	elseif s == "success" or s == "passed" then
		return "通过"
	elseif s == "failed" then
		return "失败"
	elseif s == "running" then
		return "运行中"
	elseif s == "manual" then
		return "手动"
	elseif s == "pending" then
		return "等待中"
	end
	return tostring(st or "未知")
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

local function resolveWebUrl(m, selectedMr)
	if type(m.mrWebUrl) == "string" and m.mrWebUrl ~= "" then
		return m.mrWebUrl
	end
	if type(selectedMr) == "table" and type(selectedMr.webUrl) == "string" and selectedMr.webUrl ~= "" then
		return selectedMr.webUrl
	end
	if type(m.mr) == "table" and type(m.mr.webUrl) == "string" and m.mr.webUrl ~= "" then
		return m.mr.webUrl
	end
	if type(m.mrConfig) == "table" and type(m.mrConfig.baseUrl) == "string" and m.mrConfig.baseUrl ~= "" then
		return m.mrConfig.baseUrl
	end
	return nil
end

local function hasGitopsCapability(m, deps): boolean
	if type(deps) == "table" and type(deps.viewModel) == "table" and type(deps.viewModel.hasCapability) == "function" then
		return deps.viewModel.hasCapability(m, "gitops")
	end
	if type(m) ~= "table" then
		return true
	end
	if m.offline == true or m.bridgeConnected == false or m.capabilitiesLoaded ~= true then
		return true
	end
	local caps = m.capabilities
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

function M.renderMrTab(ui, model, deps)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local mrViewState = type(m.mrState) == "table" and m.mrState or m

	local projects = m.projects or {}
	if type(projects) ~= "table" then
		projects = {}
	end
	local selectedProjectId = m.selectedProjectId or mrViewState.selectedProjectId

	local mrs = m.mrs or m.mergeRequests or m.mrList or {}
	if type(mrs) ~= "table" then
		mrs = {}
	end
	local files = extractFiles(m)
	local selectedMrIid = m.selectedMrIid or mrViewState.selectedMrIid or (type(m.mr) == "table" and (m.mr.iid or m.mr.mrIid)) or m.mrIid

	local selectedMr = type(m.mr) == "table" and m.mr or nil
	if selectedMr == nil and selectedMrIid ~= nil then
		for _, item in ipairs(mrs) do
			if type(item) == "table" and tostring(item.iid or item.mrIid) == tostring(selectedMrIid) then
				selectedMr = item
				break
			end
		end
	end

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
	ui.attr("mr-root", "data-project-id", selectedProjectId ~= nil and tostring(selectedProjectId) or "")

	ui.el("mr-head", "mr-root", "div")
	ui.classes("mr-head", "workstation-page-head")
	ui.el("mr-head-titles", "mr-head", "div")
	ui.classes("mr-head-titles", "workstation-head-titles")
	elText(ui, "mr-page-title", "mr-head-titles", "h2", "合并请求", "workstation-page-title")
	elText(ui, "mr-page-sub", "mr-head-titles", "p", "浏览 GitLab 项目合并请求、变更文件与审查状态。", "workstation-page-sub")

	local gitopsEnabled = hasGitopsCapability(m, deps)

	ui.el("mr-head-actions", "mr-head", "div")
	ui.classes("mr-head-actions", "workstation-btn-row")
	local webUrl = resolveWebUrl(m, selectedMr)
	if webUrl ~= nil then
		ui.el("mr-open-browser", "mr-head-actions", "button")
		ui.classes("mr-open-browser", "workstation-btn workstation-mr-open-browser")
		ui.attr("mr-open-browser", "type", "button")
		ui.attr("mr-open-browser", "data-action", "open_browser")
		ui.attr("mr-open-browser", "data-url", webUrl)
		ui.text("mr-open-browser", selectedMr ~= nil and "在浏览器中打开 MR" or "在浏览器中打开 GitLab")
		ui.bind("mr-open-browser", "click")
	end
	if gitopsEnabled then
		ui.el("mr-refresh", "mr-head-actions", "button")
		ui.classes("mr-refresh", "workstation-btn workstation-btn-quiet")
		ui.attr("mr-refresh", "type", "button")
		ui.attr("mr-refresh", "data-action", "refresh")
		ui.text("mr-refresh", m.mrLoading == true and "刷新中…" or "刷新")
		ui.bind("mr-refresh", "click")
	end

	if not gitopsEnabled then
		local unavailMsg = "当前连接的 Core 未启用 gitops 能力模块，合并请求与审查功能已自动停用。"
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "mr-cap-unavailable", "mr-root", unavailMsg, "status", "workstation-alert workstation-alert-warn")
		else
			elText(ui, "mr-cap-unavailable", "mr-root", "p", unavailMsg, "workstation-alert workstation-alert-warn")
			ui.attr("mr-cap-unavailable", "role", "status")
		end
		return {
			embedToken = nil,
			embedKey = nil,
			selectedDiffFile = selectedDiffFile,
			tokensByFile = {},
			renderedFindings = {},
		}
	end

	if type(m.mrError) == "string" and m.mrError ~= "" then
		local isConfigErr = type(m.mrConfig) == "table" and m.mrConfig.hasToken == false
		local errClass = isConfigErr and "workstation-alert workstation-alert-warn" or "workstation-alert workstation-alert-bad"
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "mr-error", "mr-root", m.mrError, "alert", errClass)
		else
			elText(ui, "mr-error", "mr-root", "p", m.mrError, errClass)
			ui.attr("mr-error", "role", "alert")
		end
	end
	if type(m.mrNotice) == "string" and m.mrNotice ~= "" then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "mr-notice", "mr-root", m.mrNotice, "status", "workstation-alert workstation-alert-info")
		else
			elText(ui, "mr-notice", "mr-root", "p", m.mrNotice, "workstation-alert workstation-alert-info")
			ui.attr("mr-notice", "role", "status")
		end
	end

	-- Project selector section
	if #projects > 0 or (type(m.mrConfig) == "table" and m.mrConfig.hasToken == true) then
		ui.el("mr-projects-section", "mr-root", "section")
		elText(ui, "mr-projects-title", "mr-projects-section", "h2", "GitLab 项目 (" .. tostring(#projects) .. ")")
		if #projects == 0 then
			elText(ui, "mr-projects-empty", "mr-projects-section", "p", "暂无可用 GitLab 项目，请确认访问令牌权限或项目成员身份。", "workstation-field-hint")
		else
			ui.el("mr-projects-list", "mr-projects-section", "div")
			ui.classes("mr-projects-list", "workstation-btn-row")
			for i, proj in ipairs(projects) do
				if i > 30 then
					break
				end
				if type(proj) == "table" and proj.id ~= nil then
					local pid = tostring(proj.id)
					local pKey = "mr-project:" .. pid
					local isSel = selectedProjectId ~= nil and tostring(selectedProjectId) == pid
					local pLabel = tostring(proj.pathWithNamespace or proj.name or ("项目 #" .. pid))
					if sh and sh.toggleButton then
						sh.toggleButton(ui, pKey, "mr-projects-list", pLabel, isSel, {
							baseClass = "workstation-seg-btn workstation-mr-project",
							activeClass = "is-active selected",
							attrs = {
								["data-project-id"] = pid,
								["data-action"] = "select_project",
							},
						})
					else
						ui.el(pKey, "mr-projects-list", "button")
						ui.classes(pKey, isSel and "workstation-seg-btn is-active workstation-mr-project selected" or "workstation-seg-btn workstation-mr-project")
						ui.attr(pKey, "type", "button")
						ui.attr(pKey, "aria-pressed", isSel and "true" or "false")
						ui.attr(pKey, "data-project-id", pid)
						ui.attr(pKey, "data-action", "select_project")
						ui.text(pKey, pLabel)
						ui.bind(pKey, "click")
					end
				end
			end
		end
	end

	ui.el("mr-list-section", "mr-root", "section")
	elText(ui, "mr-list-title", "mr-list-section", "h2", "合并请求 (" .. tostring(#mrs) .. ")")

	if #mrs == 0 then
		local emptyMsg = if m.mrLoading == true
			then "正在加载合并请求…"
			elseif type(m.mrError) == "string" and m.mrError ~= "" then "完成 GitLab 配置或解决上方错误后，点击“刷新”即可加载合并请求。"
			else "当前项目暂无打开的合并请求。"
		elText(ui, "mr-list-empty", "mr-list-section", "p", emptyMsg, "workstation-field-hint")
	end

	for i, item in ipairs(mrs) do
		if i > 100 then
			break
		end
		if type(item) == "table" and (item.iid ~= nil or item.mrIid ~= nil) then
			local iid = tostring(item.iid or item.mrIid)
			local key = "mr-row:" .. iid
			local isSel = selectedMrIid ~= nil and tostring(selectedMrIid) == iid
			local label = (tostring(item.title or ("合并请求 !" .. iid))) .. " (!" .. iid .. ")"
			if sh and sh.toggleButton then
				sh.toggleButton(ui, key, "mr-list-section", label, isSel, {
					baseClass = "workstation-btn workstation-mr-row",
					activeClass = "selected",
					attrs = {
						["data-mr-iid"] = iid,
						["data-action"] = "select_mr",
					},
				})
			else
				ui.el(key, "mr-list-section", "button")
				ui.classes(key, isSel and "workstation-btn workstation-mr-row selected" or "workstation-btn workstation-mr-row")
				ui.attr(key, "type", "button")
				ui.attr(key, "aria-pressed", isSel and "true" or "false")
				ui.attr(key, "data-mr-iid", iid)
				ui.attr(key, "data-action", "select_mr")
				ui.text(key, label)
				ui.bind(key, "click")
			end
		end
	end

	if selectedMr ~= nil then
		ui.el("mr-meta-section", "mr-root", "section")
		elText(ui, "mr-meta-title", "mr-meta-section", "h2", "合并请求详情")
		local metaParts = {}
		if selectedMr.author ~= nil and tostring(selectedMr.author) ~= "" then
			table.insert(metaParts, "作者：" .. tostring(selectedMr.author))
		end
		if selectedMr.sourceBranch ~= nil and selectedMr.targetBranch ~= nil then
			table.insert(metaParts, "分支：" .. tostring(selectedMr.sourceBranch) .. " → " .. tostring(selectedMr.targetBranch))
		end
		if selectedMr.state ~= nil then
			table.insert(metaParts, "状态：" .. statusTextCn(selectedMr.state))
		end
		if #metaParts > 0 then
			elText(ui, "mr-meta-line", "mr-meta-section", "p", table.concat(metaParts, " · "), "workstation-field-hint")
		end
	end

	ui.el("mr-diff-section", "mr-root", "section")
	elText(ui, "mr-files-title", "mr-diff-section", "h2", "变更文件 (" .. tostring(#files) .. ")")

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
					baseClass = "workstation-btn workstation-mr-file",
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
				ui.classes(fKey, isSel and "workstation-btn workstation-mr-file selected" or "workstation-btn workstation-mr-file")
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
		elText(ui, "mr-diff-empty", "mr-diff-section", "p", "请选择文件以查看变更内容。", "workstation-field-hint")
	end

	-- Pipeline controls are hidden until workstation-server exposes GitLab pipeline endpoints (only shown if ciJobs provided).
	local ciJobs = m.ciJobs or m.jobs or (type(m.ci) == "table" and m.ci.jobs) or {}
	if type(ciJobs) ~= "table" then
		ciJobs = {}
	end
	if #ciJobs > 0 then
		local ciExpanded = m.ciExpanded == true or mrViewState.ciExpanded == true
		ui.el("mr-ci-section", "mr-root", "section")
		local ciToggleKey = "mr-ci-toggle"
		local ciToggleLabel = ciExpanded and "流水线任务（已展开）" or "流水线任务（已收起）"
		if sh and sh.disclosureButton then
			sh.disclosureButton(ui, ciToggleKey, "mr-ci-section", ciToggleLabel, ciExpanded, {
				classes = "workstation-btn workstation-mr-ci-toggle",
				attrs = { ["data-action"] = "toggle_ci" },
			})
		else
			ui.el(ciToggleKey, "mr-ci-section", "button")
			ui.classes(ciToggleKey, "workstation-btn workstation-mr-ci-toggle")
			ui.attr(ciToggleKey, "type", "button")
			ui.attr(ciToggleKey, "data-action", "toggle_ci")
			ui.attr(ciToggleKey, "aria-expanded", ciExpanded and "true" or "false")
			ui.attr(ciToggleKey, "data-expanded", ciExpanded and "true" or "false")
			ui.text(ciToggleKey, ciToggleLabel)
			ui.bind(ciToggleKey, "click")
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
					elText(ui, rowKey .. "-name", rowKey, "span", tostring(job.name or "任务"))
					local st = tostring(job.status or job.normalized or "unknown")
					local badgeKey = rowKey .. "-status"
					ui.el(badgeKey, rowKey, "span")
					ui.classes(badgeKey, "workstation-badge workstation-ci-" .. st)
					ui.attr(badgeKey, "data-status", st)
					ui.text(badgeKey, statusTextCn(st))
				end
			end
		end
	end

	-- Findings list (rendered when findings are available).
	local findings = m.findings or m.annotations or {}
	if type(findings) ~= "table" then
		findings = {}
	end
	local renderedFindings = 0
	if #findings > 0 then
		ui.el("mr-findings-section", "mr-root", "section")
		elText(ui, "mr-findings-title", "mr-findings-section", "h2", "审查发现 (" .. tostring(#findings) .. ")")

		local menuFor = m.findingActionMenuFor or mrViewState.findingActionMenuFor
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
				ui.text(rowKey .. "-sev", sevLabel)

				elText(ui, rowKey .. "-text", rowKey, "p", tostring(f.title or f.body or f.text or "审查发现"))

				if outdated then
					elText(ui, rowKey .. "-outdated", rowKey, "span", "位置已过期")
				end

				if menuFor ~= nil and tostring(menuFor) == fid then
					local menuKey = rowKey .. "-menu"
					ui.el(menuKey, rowKey, "div")
					ui.attr(menuKey, "data-menu-for", fid)
				end

				local adoptKey = "mr-adopt:" .. fid
				ui.el(adoptKey, rowKey, "button")
				ui.classes(adoptKey, "workstation-btn")
				ui.attr(adoptKey, "type", "button")
				ui.attr(adoptKey, "data-action", "adopt_finding")
				ui.attr(adoptKey, "data-finding-id", fid)
				ui.text(adoptKey, "采纳")
				ui.bind(adoptKey, "click")

				local dismissKey = "mr-dismiss:" .. fid
				ui.el(dismissKey, rowKey, "button")
				ui.classes(dismissKey, "workstation-btn workstation-btn-quiet")
				ui.attr(dismissKey, "type", "button")
				ui.attr(dismissKey, "data-action", "dismiss_finding")
				ui.attr(dismissKey, "data-finding-id", fid)
				ui.text(dismissKey, "忽略")
				ui.bind(dismissKey, "click")
			end
		end
	end

	-- Discussions list (read-only until workstation-server implements GitLab discussion reply endpoints).
	local discussions = m.discussions or {}
	if type(discussions) == "table" and #discussions > 0 then
		ui.el("mr-discussions-section", "mr-root", "section")
		elText(ui, "mr-discussions-title", "mr-discussions-section", "h2", "讨论记录 (" .. tostring(#discussions) .. ")")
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
				local firstBody = tostring(disc.body or (type(disc.notes) == "table" and type(disc.notes[1]) == "table" and disc.notes[1].body) or "讨论")
				elText(ui, rowKey .. "-body", rowKey, "p", firstBody)
				if outdated then
					elText(ui, rowKey .. "-badge", rowKey, "span", "已过期")
				else
					local line = tonumber(disc.line or (type(disc.position) == "table" and (disc.position.new_line or disc.position.newLine)) or 0) or 0
					if line > 0 then
						ui.attr(rowKey, "data-line", tostring(line))
						ui.attr(rowKey, "data-path", tostring(disc.path or (type(disc.position) == "table" and disc.position.new_path) or ""))
					end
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
