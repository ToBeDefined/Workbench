--!nonstrict
-- Test-only in-memory fake UI recorder matching the Tern bundle `ui` API used by views.

local M = {}

function M.createFakeUi()
	local nodes = {}
	local order = {}
	local calls = {}
	local sent = {}
	local state = {
		nodes = nodes,
		order = order,
		calls = calls,
		sent = sent,
		duplicateEl = 0,
		removed = {},
	}

	local ui = {}

	function ui.el(key, parent, tag)
		key = tostring(key)
		if nodes[key] and not nodes[key].removed then
			state.duplicateEl += 1
		end
		local node = {
			key = key,
			parent = tostring(parent or ""),
			tag = tostring(tag or "div"),
			text = nil,
			classes = "",
			attrs = {},
			binds = {},
			removed = false,
		}
		if not nodes[key] then
			table.insert(order, key)
		end
		nodes[key] = node
		table.insert(calls, { method = "el", key = key, parent = node.parent, tag = node.tag })
	end

	function ui.text(key, text)
		key = tostring(key)
		if not nodes[key] then
			nodes[key] = { key = key, parent = "", tag = "span", text = nil, classes = "", attrs = {}, binds = {}, removed = false }
			table.insert(order, key)
		end
		nodes[key].text = tostring(text)
		table.insert(calls, { method = "text", key = key, text = nodes[key].text })
	end

	function ui.classes(key, cls)
		key = tostring(key)
		if nodes[key] then
			nodes[key].classes = tostring(cls or "")
		end
		table.insert(calls, { method = "classes", key = key, value = tostring(cls or "") })
	end

	function ui.attr(key, name, value)
		key = tostring(key)
		if nodes[key] then
			nodes[key].attrs[tostring(name)] = tostring(value)
		end
		table.insert(calls, { method = "attr", key = key, name = tostring(name), value = tostring(value) })
	end

	function ui.unset(key, name)
		key = tostring(key)
		if nodes[key] then
			nodes[key].attrs[tostring(name)] = nil
		end
		table.insert(calls, { method = "unset", key = key, name = tostring(name) })
	end

	function ui.bind(key, evName)
		key = tostring(key)
		if nodes[key] then
			nodes[key].binds[tostring(evName)] = true
		end
		table.insert(calls, { method = "bind", key = key, event = tostring(evName) })
	end

	function ui.remove(key)
		key = tostring(key)
		if nodes[key] then
			nodes[key].removed = true
		end
		state.removed[key] = true
		table.insert(calls, { method = "remove", key = key })
	end

	function ui.send(key, name, value)
		local entry = { key = tostring(key), name = tostring(name), value = value == nil and "" or tostring(value) }
		table.insert(sent, entry)
		table.insert(calls, { method = "send", key = entry.key, name = entry.name, value = entry.value })
	end

	function ui.embed(key, kind, token)
		if nodes[key] then
			nodes[key].embed = { kind = tostring(kind), token = tostring(token) }
		end
		table.insert(calls, { method = "embed", key = key, kind = kind, token = token })
	end

	function ui.canvas(key, items)
		table.insert(calls, { method = "canvas", key = key, count = #(items or {}) })
	end

	function ui.scroll_into_view(key, block)
		table.insert(calls, { method = "scroll_into_view", key = key, block = block })
	end

	function ui.shortcut(key, chord, action, _opts)
		table.insert(calls, { method = "shortcut", key = key, chord = chord, action = action })
	end

	function ui.allActiveKeys()
		local keys = {}
		for _, k in order do
			if nodes[k] and not nodes[k].removed then
				table.insert(keys, k)
			end
		end
		return keys
	end

	function ui.assertUniqueKeys()
		local seen = {}
		for _, k in ui.allActiveKeys() do
			assert(type(k) == "string" and k ~= "", "element key must be non-empty string")
			assert(not seen[k], "duplicate element key: " .. k)
			seen[k] = true
		end
		assert(state.duplicateEl == 0, "ui.el called twice for same key without removal: count=" .. tostring(state.duplicateEl))
		return true
	end

	state.ui = ui
	return state
end

return M
