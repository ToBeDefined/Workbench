--!nonstrict
-- Pure review-findings -> Tern `cx.git:annotate` mapper with repo/source guards and size limits.

local common = require("./annotate-common")

local M = {}

local SOURCE_OPTS = { allowNil = true, allowUnknownKind = true }

local function encodeFindingHex(findingId: string): string
	return common.toHexBytes(common.truncateUtf8(findingId, 48))
end

function M.noteIdForFinding(findingId: any, index: number?): string
	local fid = tostring(findingId or "")
	local idx = tostring(index or 1)
	local id = "workstation-f-" .. encodeFindingHex(fid) .. "-" .. idx
	if #id > common.MAX_NOTE_ID_BYTES then
		id = string.sub(id, 1, common.MAX_NOTE_ID_BYTES)
	end
	return id
end

function M.findingIdFromNoteId(noteId: any): string?
	if type(noteId) ~= "string" then
		return nil
	end
	local hexPart, _idxPart = string.match(noteId, "^workstation%-f%-([0-9a-f]+)%-(%d+)$")
	if not hexPart then
		return nil
	end
	return common.fromHexBytes(hexPart)
end

function M.decodeAnnotationClick(ev: any): { [string]: any }?
	if type(ev) ~= "table" or ev.act ~= "click" then
		return nil
	end
	local findingId = M.findingIdFromNoteId(ev.id)
	if not findingId then
		return nil
	end
	return { action = "openFinding", findingId = findingId, pane = ev.pane, path = ev.path }
end

function M.toAnnotations(findings, repoRoot, currentSource)
	local notes = {}
	local files = {}
	local filesCount = 0
	local fileCounts = {}

	local repoValid = true
	if repoRoot ~= nil and repoRoot ~= "" then
		if type(repoRoot) ~= "string" or string.sub(repoRoot, 1, 1) ~= "/" or string.find(repoRoot, "%c") ~= nil then
			repoValid = false
		end
	end
	if not common.validSource(currentSource, SOURCE_OPTS) then
		repoValid = false
	end
	if not repoValid then
		return { notes = {}, files = {} }
	end

	if type(findings) ~= "table" then
		local emptyOut: { [string]: any } = { notes = notes, files = files }
		if type(repoRoot) == "string" and repoRoot ~= "" then
			emptyOut.repo = repoRoot
		end
		if currentSource ~= nil then
			emptyOut.source = currentSource
		end
		return emptyOut
	end

	for _, f in findings do
		if #notes >= common.MAX_NOTES then
			break
		end
		if type(f) == "table" and f.outdated ~= true and f.isOutdated ~= true then
			local findingRepo = f.repo or f.repoRoot
			local repoMatches = true
			if type(repoRoot) == "string" and repoRoot ~= "" and findingRepo ~= nil and findingRepo ~= repoRoot then
				repoMatches = false
			end
			if type(findingRepo) == "string" and repoRoot == nil and string.sub(findingRepo, 1, 1) == "/" then
				repoMatches = false
			end

			local fSource = f.source or f.diffSource
			local sourceMatches = common.sourcesMatch(fSource, currentSource, SOURCE_OPTS)
			local relPath = common.normalizeRelPath(f.path or f.file or f.filePath or f.newPath, repoRoot)

			if relPath and repoMatches and sourceMatches then
				local fromLine = common.toPositiveInt(f.from or f.startLine or f.line)
				local toLineNum = common.toPositiveInt(f.to or f.endLine or f.line) or fromLine
				if fromLine and toLineNum and toLineNum >= fromLine then
					local rawFid = f.id or f.findingId or f.discussionId
					if rawFid == nil then
						rawFid = tostring(relPath) .. ":" .. tostring(fromLine)
					end
					local titleRaw = common.stripControls(tostring(f.title or f.rule or f.category or "Review finding"))
					titleRaw = string.gsub(titleRaw, "^%s+", "")
					titleRaw = string.gsub(titleRaw, "%s+$", "")
					if titleRaw == "" then
						titleRaw = "Review finding"
					end
					local title = common.truncateUtf8(titleRaw, common.MAX_TITLE_BYTES)
					local bodyRaw = common.stripControls(tostring(f.text or f.body or f.message or f.description or f.summary or title))
					bodyRaw = string.gsub(bodyRaw, "^%s+", "")
					bodyRaw = string.gsub(bodyRaw, "%s+$", "")
					if bodyRaw == "" then
						bodyRaw = title
					end
					local text = common.truncateUtf8(bodyRaw, common.MAX_TEXT_BYTES)
					if text == "" then
						text = "Finding"
					end
					local noteId = M.noteIdForFinding(rawFid, #notes + 1)
					local note: { [string]: any } = {
						id = noteId,
						path = relPath,
						side = f.side == "old" and "old" or "new",
						from = fromLine,
						to = toLineNum,
						title = title,
						text = text,
						tone = common.toneForSeverity(f.severity or f.tone),
					}
					table.insert(notes, note)
					fileCounts[relPath] = (fileCounts[relPath] or 0) + 1
				end
			end
		end
	end

	for _, note in notes do
		local p = note.path
		if files[p] == nil and filesCount < common.MAX_FILES then
			local count = fileCounts[p] or 1
			local badge = count > 99 and "99+" or tostring(count)
			files[p] = { badge = badge }
			filesCount += 1
		end
	end

	local out: { [string]: any } = { notes = notes, files = files }
	if type(repoRoot) == "string" and repoRoot ~= "" then
		out.repo = repoRoot
	end
	if currentSource ~= nil then
		out.source = currentSource
	end
	return out
end

return M
