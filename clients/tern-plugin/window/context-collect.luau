--!nonstrict
-- Local (<50ms) Tern context collector for Omni: focused pane cwd, selection text and open agent pane info.

local M = {}

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

function M.collect(cx: any): { cwd: string, chips: { { label: string, detail: string? } } }
	local out = { cwd = "", chips = {} }
	if not isObj(cx) then
		return out
	end

	local paneId = nil
	pcall(function()
		if isObj(cx.session) and type(cx.session.focused) == "function" then
			paneId = cx.session:focused()
		end
	end)

	if type(paneId) == "number" then
		local okP, info = pcall(function()
			return cx.session:pane(paneId)
		end)
		if okP and isObj(info) then
			if type(info.cwd) == "string" and info.cwd ~= "" then
				out.cwd = info.cwd
				table.insert(out.chips, { label = "目录 " .. info.cwd, detail = "当前聚焦工作目录" })
			end
			if type(info.title) == "string" and info.title ~= "" and #info.title <= 120 then
				table.insert(out.chips, { label = "窗格 " .. info.title, detail = info.program and tostring(info.program) or nil })
			end
		end
		local okS, sel = pcall(function()
			return cx.session:selection(paneId, { max_chars = 3000 })
		end)
		if okS and isObj(sel) and type(sel.text) == "string" and sel.text ~= "" then
			table.insert(out.chips, { label = "选中 " .. tostring(#sel.text) .. " 字", detail = sel.text })
		end
	end

	return out
end

return M
