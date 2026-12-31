--!nonstrict
-- Pure URL route codec for host -> window action dispatch (`tern-workstation:action/<name>?...`).
-- Pure Lua string functions only (zero `tern.*` calls), safe to require from host, window or unit specs.

local M = {}

local ACTION_SCHEME = "tern-workstation:action/"

local function isSafeActionName(name: any): boolean
	return type(name) == "string" and string.match(name, "^[a-z][a-z0-9_]*$") ~= nil and #name <= 48
end

local function urlEncode(s: string): string
	return (string.gsub(s, "([^A-Za-z0-9_%.~%-])", function(c)
		return string.format("%%%02X", string.byte(c))
	end))
end

local function urlDecode(s: string): string
	local ok, res = pcall(function()
		return (string.gsub(s, "%%(%x%x)", function(h)
			return string.char(tonumber(h, 16))
		end))
	end)
	return ok and res or s
end

function M.urlEncode(s: string): string
	return urlEncode(tostring(s))
end

function M.urlDecode(s: string): string
	return urlDecode(tostring(s))
end

function M.buildRouteUrl(action: string, params: any?): string
	if not isSafeActionName(action) then
		error("url-route: invalid action name '" .. tostring(action) .. "'", 2)
	end
	local queryParts = {}
	if type(params) == "table" then
		local keys = {}
		for k, v in pairs(params) do
			local tk = type(v)
			if type(k) == "string" and (tk == "string" or tk == "number" or tk == "boolean") and v ~= nil and v ~= "" then
				table.insert(keys, k)
			end
		end
		table.sort(keys)
		for _, k in ipairs(keys) do
			table.insert(queryParts, urlEncode(k) .. "=" .. urlEncode(tostring(params[k])))
		end
	end
	local url = ACTION_SCHEME .. action
	if #queryParts > 0 then
		url = url .. "?" .. table.concat(queryParts, "&")
	end
	return url
end

function M.parseRouteUrl(url: any): { action: string, params: { [string]: string } }?
	if type(url) ~= "string" or #url > 8192 then
		return nil
	end
	local rest = nil
	if string.sub(url, 1, #ACTION_SCHEME) == ACTION_SCHEME then
		rest = string.sub(url, #ACTION_SCHEME + 1)
	else
		local altPrefix = "workstation://action/"
		if string.sub(url, 1, #altPrefix) == altPrefix then
			rest = string.sub(url, #altPrefix + 1)
		end
	end
	if type(rest) ~= "string" then
		return nil
	end
	local qIdx = string.find(rest, "?", 1, true)
	local actionPart = qIdx and string.sub(rest, 1, qIdx - 1) or rest
	local queryPart = qIdx and string.sub(rest, qIdx + 1) or ""
	actionPart = string.gsub(actionPart, "%s+", "")
	if not isSafeActionName(actionPart) then
		return nil
	end
	local params = {}
	for pair in string.gmatch(queryPart, "[^&]+") do
		local k, v = string.match(pair, "^([^=]+)=(.*)$")
		if k == nil then
			k = pair
			v = ""
		end
		local dk = urlDecode(k)
		if dk ~= "" then
			params[dk] = urlDecode(v)
		end
	end
	return { action = actionPart, params = params }
end

return M
