--!nonstrict
-- Window-side MR range review + Git annotations overlay + annotation click resolution.
-- Pure data builders + guarded cx.git:review / cx.git:annotate calls.

local common = require("./annotate-common")

local M = {}

local STRICT_SOURCE_OPTS = { allowNil = false, allowUnknownKind = false }

local function cleanLineText(raw, maxBytes, fallback)
	local s = common.stripControls(raw)
	s = string.gsub(s, "^%s+", "")
	s = string.gsub(s, "%s+$", "")
	if s == "" then
		s = fallback
	end
	local t = common.truncateUtf8(s, maxBytes)
	if t == "" then
		return fallback
	end
	return t
end

function M.buildRangeSource(input)
	local t = type(input) == "table" and input or {}
	local oldest = t.mergeBaseSha or t.merge_base_sha or t.oldest or t.baseSha
	local newest = t.headSha or t.head_sha or t.newest
	if type(oldest) ~= "string" or oldest == "" or type(newest) ~= "string" or newest == "" then
		return nil
	end
	return { kind = "range", oldest = oldest, newest = newest }
end

function M.isPaneSourceMatch(currentReview, expectedRepo, expectedSource)
	if type(currentReview) ~= "table" then
		return false
	end
	if type(expectedRepo) == "string" and expectedRepo ~= "" and currentReview.repo ~= expectedRepo then
		return false
	end
	if expectedSource ~= nil and not common.sourcesMatch(currentReview.source, expectedSource, STRICT_SOURCE_OPTS) then
		return false
	end
	return true
end

function M.noteIdForFinding(findingId)
	local raw = tostring(findingId or "")
	local hex = common.toHexBytes(raw)
	if #hex > 110 then
		hex = string.sub(hex, 1, 110)
	end
	local id = "workstation-mr-f-" .. hex
	if #id > common.MAX_NOTE_ID_BYTES then
		id = string.sub(id, 1, common.MAX_NOTE_ID_BYTES)
	end
	return id
end

function M.findingIdFromNoteId(noteId)
	if type(noteId) ~= "string" then
		return nil
	end
	local hex = string.match(noteId, "^workstation%-mr%-f%-([0-9a-f]+)$")
	if not hex then
		return nil
	end
	return common.fromHexBytes(hex)
end

function M.noteIdForDiscussion(discussionId)
	local hex = common.toHexBytes(tostring(discussionId or ""))
	if #hex > 106 then
		hex = string.sub(hex, 1, 106)
	end
	return "workstation-mr-d-" .. hex
end

function M.discussionIdFromNoteId(noteId)
	if type(noteId) ~= "string" then
		return nil
	end
	local hex = string.match(noteId, "^workstation%-mr%-d%-([0-9a-f]+)$")
	return hex and common.fromHexBytes(hex) or nil
end

local function discussionPosition(d)
	if type(d.position) == "table" then
		return d.position
	end
	if type(d.notes) == "table" and type(d.notes[1]) == "table" and type(d.notes[1].position) == "table" then
		return d.notes[1].position
	end
	return nil
end

function M.buildMrAnnotations(reviewState)
	local rs = type(reviewState) == "table" and reviewState or {}
	local repoRoot = rs.repo or rs.repoRoot
	local expectedSource = rs.source or M.buildRangeSource(rs)
	local headSha = rs.headSha or (expectedSource and expectedSource.newest) or (type(rs.diffRefs) == "table" and rs.diffRefs.head_sha)

	local notes = {}
	local files = {}
	local fileCounts = {}
	local noteToTarget = {}
	local targetToNoteId = {}
	local usedNoteIds = {}

	local function addNoteNoteUnique(baseId)
		local candidate = baseId
		local suffix = 2
		while usedNoteIds[candidate] do
			local extra = "-" .. tostring(suffix)
			candidate = string.sub(baseId, 1, common.MAX_NOTE_ID_BYTES - #extra) .. extra
			suffix += 1
		end
		usedNoteIds[candidate] = true
		return candidate
	end

	-- 1. Discussions: unresolved counts feed per-file badges; only current-head positions become inline notes.
	local discussions = type(rs.discussions) == "table" and rs.discussions or {}
	for i, d in ipairs(discussions) do
		if type(d) == "table" then
			local did = tostring(d.id or d.discussionId or ("disc-" .. tostring(i)))
			local notesArr = type(d.notes) == "table" and d.notes or {}
			local firstNote = type(notesArr[1]) == "table" and notesArr[1] or {}
			local resolved = d.resolved == true or firstNote.resolved == true
			local pos = discussionPosition(d)
			local posPath = type(pos) == "table" and (pos.new_path or pos.newPath or pos.old_path or pos.oldPath) or d.path
			local relPath = common.normalizeRelPath(posPath, repoRoot)

			if not resolved and relPath ~= nil then
				fileCounts[relPath] = (fileCounts[relPath] or 0) + 1
			end

			local posHead = type(pos) == "table" and (pos.head_sha or pos.headSha) or nil
			local posType = type(pos) == "table" and (pos.position_type or pos.positionType) or nil
			local outdated = d.outdatedPosition == true or d.outdated == true
			if posHead ~= nil and headSha ~= nil and posHead ~= headSha then
				outdated = true
			end
			local line = type(pos) == "table" and (pos.new_line or pos.newLine or pos.old_line or pos.oldLine) or d.line
			local fromLine = common.toPositiveInt(line)
			if posType ~= nil and posType ~= "text" then
				outdated = true
			end

			if not resolved and not outdated and relPath ~= nil and fromLine ~= nil and #notes < common.MAX_NOTES then
				local noteId = addNoteNoteUnique(M.noteIdForDiscussion(did))
				local bodyText = firstNote.body or d.body or "Discussion comment"
				local title = cleanLineText(bodyText, common.MAX_TITLE_BYTES, "Discussion")
				local text = cleanLineText(bodyText, common.MAX_TEXT_BYTES, "Discussion comment")
				local note = {
					id = noteId,
					path = relPath,
					side = (type(pos) == "table" and pos.new_line or pos.newLine) ~= nil and "new" or (d.side == "old" and "old" or "new"),
					from = fromLine,
					to = fromLine,
					title = title,
					text = text,
					tone = "info",
				}
				table.insert(notes, note)
				local target = {
					kind = "discussion",
					type = "discussion",
					discussionId = did,
					commentId = firstNote.id or d.noteId or did,
					noteId = noteId,
					mrIid = rs.mrIid or rs.iid,
					path = relPath,
					line = fromLine,
					from = fromLine,
					to = fromLine,
					side = note.side,
				}
				noteToTarget[noteId] = target
				targetToNoteId["discussion:" .. did] = noteId
				if target.commentId ~= nil then
					targetToNoteId["comment:" .. tostring(target.commentId)] = noteId
				end
			end
		end
	end

	-- 2. AI findings: merge into notes with collision-free noteIds mapped to findingId.
	local findings = type(rs.findings) == "table" and rs.findings or {}
	for i, f in ipairs(findings) do
		if type(f) == "table" and f.outdated ~= true and f.outdatedPosition ~= true and #notes < common.MAX_NOTES then
			local fid = tostring(f.findingId or f.id or ("finding-" .. tostring(i)))
			local relPath = common.normalizeRelPath(f.path or f.newPath or f.filePath or f.file, repoRoot)
			local fromLine = common.toPositiveInt(f.from or f.startLine or f.line or f.newLine)
			local toLineNum = common.toPositiveInt(f.to or f.endLine) or fromLine
			if relPath ~= nil and fromLine ~= nil and toLineNum ~= nil and toLineNum >= fromLine then
				local noteId = addNoteNoteUnique(M.noteIdForFinding(fid))
				local note = {
					id = noteId,
					path = relPath,
					side = f.side == "old" and "old" or "new",
					from = fromLine,
					to = toLineNum,
					title = cleanLineText(f.title or f.rule or f.severity or "AI finding", common.MAX_TITLE_BYTES, "AI finding"),
					text = cleanLineText(f.text or f.body or f.message or f.description, common.MAX_TEXT_BYTES, "AI finding"),
					tone = common.toneForSeverity(f.severity or f.tone),
				}
				table.insert(notes, note)
				noteToTarget[noteId] = {
					kind = "finding",
					type = "finding",
					findingId = fid,
					noteId = noteId,
					mrIid = rs.mrIid or rs.iid,
					path = relPath,
					line = fromLine,
					from = fromLine,
					to = toLineNum,
					side = note.side,
				}
				targetToNoteId["finding:" .. fid] = noteId
			end
		end
	end

	local filesCount = 0
	for path, count in pairs(fileCounts) do
		if filesCount >= common.MAX_FILES then
			break
		end
		if count > 0 then
			files[path] = { badge = count > 99 and "99+" or tostring(count) }
			filesCount += 1
		end
	end

	local out = {
		notes = notes,
		files = files,
		noteToTarget = noteToTarget,
		targetToNoteId = targetToNoteId,
		noteIds = usedNoteIds,
	}
	if type(repoRoot) == "string" and repoRoot ~= "" then
		out.repo = repoRoot
	end
	if expectedSource ~= nil then
		out.source = expectedSource
	end
	return out
end

local function resolvePaneAndRepo(cx, paneSpec, reviewState)
	local ps: any = paneSpec
	local cxAny: any = cx
	local rs = type(reviewState) == "table" and reviewState or {}
	local targetPane: any = "@focused"
	local expectedRepo = rs.repo or rs.repoRoot
	local expectedSource = rs.source or M.buildRangeSource(rs)

	if type(ps) == "number" then
		targetPane = ps
	elseif type(ps) == "string" and ps ~= "" then
		if string.sub(tostring(ps), 1, 1) == "@" then
			targetPane = ps
		else
			targetPane = rs.pane or "@focused"
			expectedRepo = expectedRepo or ps
		end
	elseif type(ps) == "table" then
		targetPane = ps.pane or ps.paneId or ps.target or rs.pane or "@focused"
		expectedRepo = ps.repo or ps.repoRoot or expectedRepo
		expectedSource = ps.source or expectedSource
	end

	if type(expectedSource) ~= "table" and (type(cxAny) == "table" or type(cxAny) == "userdata") and (type(cxAny.git) == "table" or type(cxAny.git) == "userdata") and type(cxAny.git.review) == "function" then
		expectedSource = nil
	end

	return targetPane, expectedRepo, expectedSource
end

function M.annotateMrOnPane(cx, paneSpec, reviewState)
	if (type(cx) ~= "table" and type(cx) ~= "userdata") or (type(cx.git) ~= "table" and type(cx.git) ~= "userdata") or type(cx.git.review) ~= "function" then
		return { applied = false, reason = "pane_mismatch", detail = "cx.git.review unavailable" }
	end

	local targetPane, expectedRepo, expectedSource = resolvePaneAndRepo(cx, paneSpec, reviewState)
	local okCall, current = pcall(function()
		return cx.git:review(targetPane)
	end)
	if not okCall or type(current) ~= "table" then
		return { applied = false, reason = "pane_mismatch" }
	end

	if not M.isPaneSourceMatch(current, expectedRepo, expectedSource) then
		return {
			applied = false,
			reason = "pane_mismatch",
			currentRepo = current.repo,
			currentSource = current.source,
		}
	end

	local built = M.buildMrAnnotations(reviewState)
	local annotateArg = {
		repo = current.repo,
		source = current.source,
		notes = built.notes,
		files = built.files,
	}

	local annotateOk = true
	local okAnnotate, annotateRes = pcall(function()
		return cx.git:annotate(targetPane, annotateArg)
	end)
	if not okAnnotate then
		return { applied = false, reason = "annotate_error", error = tostring(annotateRes) }
	end
	if annotateRes == false then
		annotateOk = false
	end

	local reason: string? = nil
	if not annotateOk then
		reason = "annotate_rejected"
	end
	return {
		applied = annotateOk,
		reason = reason,
		pane = targetPane,
		repo = current.repo,
		source = current.source,
		notes = built.notes,
		files = built.files,
		noteCount = #built.notes,
		noteToTarget = built.noteToTarget,
		targetToNoteId = built.targetToNoteId,
	}
end

local function lookupTarget(noteId, indexOrState)
	if type(noteId) ~= "string" then
		return nil
	end
	if type(indexOrState) == "table" then
		if type(indexOrState.noteToTarget) == "table" and type(indexOrState.noteToTarget[noteId]) == "table" then
			return indexOrState.noteToTarget[noteId]
		end
		-- Raw reviewState or array of notes: rebuild mapping
		if type(indexOrState.discussions) == "table" or type(indexOrState.findings) == "table" then
			local built = M.buildMrAnnotations(indexOrState)
			if type(built.noteToTarget[noteId]) == "table" then
				return built.noteToTarget[noteId]
			end
		end
	end

	local fid = M.findingIdFromNoteId(noteId)
	if fid ~= nil then
		return { kind = "finding", type = "finding", findingId = fid, noteId = noteId }
	end
	local did = M.discussionIdFromNoteId(noteId)
	if did ~= nil then
		return { kind = "discussion", type = "discussion", discussionId = did, noteId = noteId }
	end
	return nil
end

function M.handleAnnotationEvent(ev, indexOrState, _cx)
	if type(ev) ~= "table" then
		return nil
	end
	local isClick = ev.act == "click" or ev.ev == "click" or ev.type == "annotation_click" or ev.type == "annotation"
	if not isClick and ev.act ~= nil then
		return nil
	end
	local noteId = ev.id or ev.noteId
	if type(noteId) ~= "string" then
		return nil
	end
	local target = lookupTarget(noteId, indexOrState)
	if target == nil then
		return nil
	end

	local pane = ev.pane
	if target.kind == "finding" then
		return {
			intent = "open_finding",
			action = "openFinding",
			type = "open_finding",
			kind = "finding",
			findingId = target.findingId,
			noteId = noteId,
			mrIid = target.mrIid,
			path = target.path or (type(ev.path) == "string" and ev.path or nil),
			line = target.line or target.from,
			from = target.from,
			to = target.to,
			side = target.side,
			pane = pane,
			requiresConfirmation = false,
		}
	end

	return {
		intent = "open_mr_discussion",
		action = "openDiscussion",
		type = "open_mr_discussion",
		kind = "discussion",
		discussionId = target.discussionId,
		commentId = target.commentId or target.discussionId,
		noteId = noteId,
		mrIid = target.mrIid,
		path = target.path or (type(ev.path) == "string" and ev.path or nil),
		line = target.line or target.from,
		from = target.from,
		to = target.to,
		side = target.side,
		pane = pane,
		requiresConfirmation = false,
	}
end

M.decodeAnnotationClick = M.handleAnnotationEvent
M.onAnnotationEvent = M.handleAnnotationEvent
M.findingIdFromNote = M.findingIdFromNoteId

return M
