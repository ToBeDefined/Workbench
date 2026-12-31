--!nonstrict
-- Pure review-findings -> Tern `cx.git:annotate` mapper with repo/source guards and size limits.

local M = {}

local MAX_NOTES = 256
local MAX_FILES = 512
local MAX_TITLE_BYTES = 200
local MAX_TEXT_BYTES = 2048
local MAX_NOTE_ID_BYTES = 128
local MAX_PATH_BYTES = 4096
local HEX_DIGITS = "0123456789abcdef"

local function stripControls(s: string): string
	local cleaned = string.gsub(s, "\r\n", " ")
	cleaned = string.gsub(cleaned, "\n", " ")
	cleaned = string.gsub(cleaned, "%c", "")
	return cleaned
end

local function truncateUtf8(s: string, maxBytes: number): string
	if #s <= maxBytes then
		return s
	end
	local out = {}
	local total = 0
	for _, code in utf8.codes(s) do
		local ch = utf8.char(code)
		if total + #ch > maxBytes then
			break
		end
		table.insert(out, ch)
		total += #ch
	end
	return table.concat(out)
end

local function isPositiveInteger(n): boolean
	return type(n) == "number" and n >= 1 and n == math.floor(n) and n < math.huge
end

local function toLine(v): number?
	local n = tonumber(v)
	if n == nil then
		return nil
	end
	return isPositiveInteger(n) and n or nil
end

local function normalizeRelPath(rawPath: any, repoRoot: string?): string?
	if type(rawPath) ~= "string" or rawPath == "" then
		return nil
	end
	local p = string.gsub(rawPath, "\\", "/")
	p = string.gsub(p, "^%./", "")
	if string.sub(p, 1, 1) == "/" then
		if type(repoRoot) == "string" and repoRoot ~= "" then
			local rootPrefix = repoRoot
			if string.sub(rootPrefix, -1) ~= "/" then
				rootPrefix = rootPrefix .. "/"
			end
			if string.sub(p, 1, #rootPrefix) ~= rootPrefix then
				return nil
			end
			p = string.sub(p, #rootPrefix + 1)
		else
			return nil
		end
	end
	if p == "" or string.sub(p, 1, 1) == "/" or string.sub(p, -1) == "/" then
		return nil
	end
	for segment in string.gmatch(p, "[^/]+") do
		if segment == ".." or segment == "." then
			return nil
		end
	end
	if string.find(p, "%c") or string.find(p, "%z") then
		return nil
	end
	if #p > MAX_PATH_BYTES then
		return nil
	end
	return p
end

local function validSource(src: any): boolean
	if src == nil then
		return true
	end
	if type(src) ~= "table" or type(src.kind) ~= "string" or src.kind == "" then
		return false
	end
	if src.kind == "commit" and type(src.commit) ~= "string" then
		return false
	end
	if src.kind == "range" and (type(src.oldest) ~= "string" or type(src.newest) ~= "string") then
		return false
	end
	if src.kind == "branch" and type(src.tip) ~= "string" then
		return false
	end
	return true
end

local function sourcesMatch(findingSource: any, currentSource: any): boolean
	if findingSource == nil or currentSource == nil then
		return true
	end
	if not validSource(findingSource) or not validSource(currentSource) then
		return false
	end
	if findingSource.kind ~= currentSource.kind then
		return false
	end
	if findingSource.side ~= nil and currentSource.side ~= nil and findingSource.side ~= currentSource.side then
		return false
	end
	if findingSource.kind == "commit" and findingSource.commit ~= currentSource.commit then
		return false
	end
	if findingSource.kind == "range" then
		if findingSource.oldest ~= currentSource.oldest or findingSource.newest ~= currentSource.newest then
			return false
		end
	end
	if findingSource.kind == "branch" then
		if findingSource.tip ~= currentSource.tip then
			return false
		end
		if findingSource.base ~= nil and currentSource.base ~= nil and findingSource.base ~= currentSource.base then
			return false
		end
	end
	return true
end

local function byteToHex(b: number): string
	local hi = math.floor(b / 16) + 1
	local lo = (b % 16) + 1
	return string.sub(HEX_DIGITS, hi, hi) .. string.sub(HEX_DIGITS, lo, lo)
end

local function encodeFindingHex(findingId: string): string
	local raw = truncateUtf8(findingId, 48)
	local parts = {}
	for i = 1, #raw do
		table.insert(parts, byteToHex(string.byte(raw, i)))
	end
	return table.concat(parts)
end

function M.noteIdForFinding(findingId: any, index: number?): string
	local fid = tostring(findingId or "")
	local idx = tostring(index or 1)
	local id = "workstation-f-" .. encodeFindingHex(fid) .. "-" .. idx
	if #id > MAX_NOTE_ID_BYTES then
		id = string.sub(id, 1, MAX_NOTE_ID_BYTES)
	end
	return id
end

function M.findingIdFromNoteId(noteId: any): string?
	if type(noteId) ~= "string" then
		return nil
	end
	local hexPart, _idxPart = string.match(noteId, "^workstation%-f%-([0-9a-f]+)%-(%d+)$")
	if not hexPart or #hexPart % 2 ~= 0 then
		return nil
	end
	local bytes = {}
	for i = 1, #hexPart, 2 do
		local b = tonumber(string.sub(hexPart, i, i + 1), 16)
		if not b then
			return nil
		end
		table.insert(bytes, string.char(b))
	end
	local decoded = table.concat(bytes)
	if decoded == "" then
		return nil
	end
	return decoded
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

local function toneForSeverity(severity: any): string
	local s = tostring(severity or "info"):lower()
	if s == "error" or s == "critical" or s == "high" or s == "blocker" then
		return "error"
	end
	if s == "warning" or s == "warn" or s == "medium" then
		return "warning"
	end
	return "info"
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
	if not validSource(currentSource) then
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
		if #notes >= MAX_NOTES then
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
			local sourceMatches = sourcesMatch(fSource, currentSource)
			local relPath = normalizeRelPath(f.path or f.file or f.filePath or f.newPath, repoRoot)

			if relPath and repoMatches and sourceMatches then
				local fromLine = toLine(f.from or f.startLine or f.line)
				local toLineNum = toLine(f.to or f.endLine or f.line) or fromLine
				if fromLine and toLineNum and toLineNum >= fromLine then
					local rawFid = f.id or f.findingId or f.discussionId
					if rawFid == nil then
						rawFid = tostring(relPath) .. ":" .. tostring(fromLine)
					end
					local titleRaw = stripControls(tostring(f.title or f.rule or f.category or "Review finding"))
					titleRaw = string.gsub(titleRaw, "^%s+", "")
					titleRaw = string.gsub(titleRaw, "%s+$", "")
					if titleRaw == "" then
						titleRaw = "Review finding"
					end
					local title = truncateUtf8(titleRaw, MAX_TITLE_BYTES)
					local bodyRaw = stripControls(tostring(f.text or f.body or f.message or f.description or f.summary or title))
					bodyRaw = string.gsub(bodyRaw, "^%s+", "")
					bodyRaw = string.gsub(bodyRaw, "%s+$", "")
					if bodyRaw == "" then
						bodyRaw = title
					end
					local text = truncateUtf8(bodyRaw, MAX_TEXT_BYTES)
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
						tone = toneForSeverity(f.severity or f.tone),
					}
					table.insert(notes, note)
					fileCounts[relPath] = (fileCounts[relPath] or 0) + 1
				end
			end
		end
	end

	for _, note in notes do
		local p = note.path
		if files[p] == nil and filesCount < MAX_FILES then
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
