--!nonstrict
-- Shared pure constants and helpers for Git review annotation builders.
-- Zero top-level side effects.

local M = {}

M.MAX_NOTES = 256
M.MAX_FILES = 512
M.MAX_TITLE_BYTES = 200
M.MAX_TEXT_BYTES = 2048
M.MAX_NOTE_ID_BYTES = 128
M.MAX_PATH_BYTES = 4096

local HEX_DIGITS = "0123456789abcdef"

function M.stripControls(s: any): string
	local cleaned = string.gsub(tostring(s or ""), "\r\n", " ")
	cleaned = string.gsub(cleaned, "\n", " ")
	cleaned = string.gsub(cleaned, "%c", "")
	return cleaned
end

function M.truncateUtf8(s: string, maxBytes: number): string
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

function M.toPositiveInt(v: any): number?
	local n = tonumber(v)
	if n == nil or n < 1 or n ~= math.floor(n) or n >= math.huge then
		return nil
	end
	return n
end

function M.normalizeRelPath(rawPath: any, repoRoot: string?): string?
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
	if #p > M.MAX_PATH_BYTES then
		return nil
	end
	return p
end

local function byteToHex(b: number): string
	local hi = math.floor(b / 16) + 1
	local lo = (b % 16) + 1
	return string.sub(HEX_DIGITS, hi, hi) .. string.sub(HEX_DIGITS, lo, lo)
end

function M.toHexBytes(s: string): string
	local out = {}
	for i = 1, #s do
		table.insert(out, byteToHex(string.byte(s, i)))
	end
	return table.concat(out)
end

function M.fromHexBytes(hex: string): string?
	if type(hex) ~= "string" or #hex == 0 or #hex % 2 ~= 0 or string.find(hex, "[^0-9a-f]") then
		return nil
	end
	local out = {}
	for i = 1, #hex, 2 do
		local b = tonumber(string.sub(hex, i, i + 1), 16)
		if b == nil then
			return nil
		end
		table.insert(out, string.char(b))
	end
	local decoded = table.concat(out)
	if decoded == "" then
		return nil
	end
	return decoded
end

function M.toneForSeverity(severity: any): string
	local s = tostring(severity or "info"):lower()
	if s == "error" or s == "critical" or s == "high" or s == "blocker" then
		return "error"
	elseif s == "warning" or s == "warn" or s == "medium" then
		return "warning"
	end
	return "info"
end

function M.validSource(src: any, opts: { allowNil: boolean? }?): boolean
	local allowNil = type(opts) == "table" and opts.allowNil == true
	if src == nil then
		return allowNil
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

function M.sourcesMatch(a: any, b: any, opts: { allowNil: boolean?, allowUnknownKind: boolean? }?): boolean
	local allowNil = type(opts) == "table" and opts.allowNil == true
	local allowUnknownKind = type(opts) == "table" and opts.allowUnknownKind == true
	if a == nil or b == nil then
		return allowNil
	end
	if not M.validSource(a) or not M.validSource(b) then
		return false
	end
	if a.kind ~= b.kind then
		return false
	end
	if a.kind == "commit" then
		if a.side ~= nil and b.side ~= nil and a.side ~= b.side then
			return false
		end
		return a.commit == b.commit
	elseif a.kind == "range" then
		if a.side ~= nil and b.side ~= nil and a.side ~= b.side then
			return false
		end
		return a.oldest == b.oldest and a.newest == b.newest
	elseif a.kind == "branch" then
		if a.side ~= nil and b.side ~= nil and a.side ~= b.side then
			return false
		end
		if a.tip ~= b.tip then
			return false
		end
		if a.base ~= nil and b.base ~= nil and a.base ~= b.base then
			return false
		end
		return true
	elseif a.kind == "worktree" then
		if a.side ~= nil and b.side ~= nil and a.side ~= b.side then
			return false
		end
		return true
	end
	if not allowUnknownKind then
		return false
	end
	if a.side ~= nil and b.side ~= nil and a.side ~= b.side then
		return false
	end
	return true
end

return M
