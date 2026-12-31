--!nonstrict
-- Keyed declarative UI tree reconciler (beginTree / applyTree) and in-memory fake UI recorder for tests.
-- Zero requires; pure Luau and restricted-bundle safe.

local M = {}

-- createFakeUi builds an in-memory recorder matching the bundle `ui` API used by views.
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

local function hasClass(cls, needle)
	return string.find(" " .. tostring(cls or "") .. " ", " " .. needle .. " ", 1, true) ~= nil
end

local function withExtraClass(cls, extra)
	if hasClass(cls, extra) then
		return cls
	end
	if cls == nil or cls == "" then
		return extra
	end
	return cls .. " " .. extra
end

local function domClasses(tag, cls)
	local out = tostring(cls or "")
	if tag == "button" then
		if hasClass(out, "workstation-btn-approve") then
			out = withExtraClass(out, "btn")
			out = withExtraClass(out, "sm")
			out = withExtraClass(out, "tint")
		elseif hasClass(out, "workstation-btn-reject") then
			out = withExtraClass(out, "btn")
			out = withExtraClass(out, "sm")
			out = withExtraClass(out, "quiet")
		elseif hasClass(out, "workstation-tab") then
			out = withExtraClass(out, "btn")
			out = withExtraClass(out, "sm")
			if hasClass(out, "selected") then
				out = withExtraClass(out, "tint")
			else
				out = withExtraClass(out, "quiet")
			end
		else
			out = withExtraClass(out, "btn")
			out = withExtraClass(out, "sm")
		end
	end
	if hasClass(out, "workstation-badge") then
		out = withExtraClass(out, "badge")
	end
	return out
end

function M.beginTree()
	local ctx = { nodes = {}, order = {} }
	local rec: { [string]: any } = {}

	function rec.el(key, parent, tag)
		local k = tostring(key)
		local p = tostring(parent or "")
		local tg = tostring(tag or "div")
		local node = ctx.nodes[k]
		if node == nil then
			node = { key = k, parent = p, tag = tg, attrs = {}, classes = "", text = nil, binds = {}, domClasses = nil }
			ctx.nodes[k] = node
			table.insert(ctx.order, k)
		else
			node.parent = p
			node.tag = tg
		end
	end

	function rec.text(key, text)
		local node = ctx.nodes[tostring(key)]
		if node ~= nil then
			node.text = tostring(text or "")
		end
	end

	function rec.classes(key, cls)
		local node = ctx.nodes[tostring(key)]
		if node ~= nil then
			node.classes = tostring(cls or "")
		end
	end

	function rec.attr(key, name, value)
		local node = ctx.nodes[tostring(key)]
		if node ~= nil and tostring(name) ~= "style" then
			node.attrs[tostring(name)] = value == nil and "" or tostring(value)
		end
	end

	function rec.bind(key, evName)
		local node = ctx.nodes[tostring(key)]
		if node ~= nil then
			node.binds[tostring(evName)] = true
		end
	end

	function rec.remove(key)
		local k = tostring(key)
		if ctx.nodes[k] ~= nil then
			ctx.nodes[k] = nil
		end
	end

	function rec.send(_key, _name, _value)
	end

	function rec.embed(key, kind, token)
		local node = ctx.nodes[tostring(key)]
		if node ~= nil then
			node.attrs["data-embed-kind"] = tostring(kind)
			node.attrs["data-embed-token"] = tostring(token)
		end
	end

	function rec.canvas(_key, _items)
	end

	function rec.scroll_into_view(_key, _block)
	end

	function rec.shortcut(_key, _chord, _action, _opts)
	end

	return rec, ctx
end

local function applyValue(realUi, node)
	local v = node.attrs.value
	if v == nil then
		return
	end
	if (node.tag == "input" or node.tag == "textarea") and type(realUi.field) == "function" then
		pcall(realUi.field, node.key, v)
	else
		realUi.attr(node.key, "value", v)
	end
end

local function isSafeAttrName(name)
	return name ~= "style" and name ~= "src" and not string.find(name:lower(), "href", 1, true)
end

local function fillNewNode(realUi, node)
	node.domClasses = domClasses(node.tag, node.classes)
	realUi.el(node.key, node.parent, node.tag)
	for name, val in pairs(node.attrs) do
		if name ~= "value" and isSafeAttrName(name) then
			realUi.attr(node.key, name, val)
		end
	end
	if node.tag == "input" and node.attrs.autocomplete == nil then
		realUi.attr(node.key, "autocomplete", "off")
	end
	applyValue(realUi, node)
	if node.domClasses ~= "" then
		realUi.classes(node.key, node.domClasses)
	end
	if node.text ~= nil then
		realUi.text(node.key, node.text)
	end
	for ev in pairs(node.binds) do
		realUi.bind(node.key, ev)
	end
end

local function updateExistingNode(realUi, old, node)
	for name, val in pairs(node.attrs) do
		if name ~= "value" and isSafeAttrName(name) and old.attrs[name] ~= val then
			realUi.attr(node.key, name, val)
		end
	end
	for name, _ in pairs(old.attrs) do
		if name ~= "value" and isSafeAttrName(name) and node.attrs[name] == nil then
			if type(realUi.unset) == "function" then
				realUi.unset(node.key, name)
			else
				realUi.attr(node.key, name, "")
			end
		end
	end
	if node.attrs.value ~= old.attrs.value then
		if node.attrs.value ~= nil then
			applyValue(realUi, node)
		elseif (node.tag == "input" or node.tag == "textarea") and type(realUi.field) == "function" then
			realUi.field(node.key, "")
		else
			realUi.attr(node.key, "value", "")
		end
	end
	node.domClasses = domClasses(node.tag, node.classes)
	if old.domClasses ~= node.domClasses then
		realUi.classes(node.key, node.domClasses)
	end
	if old.text ~= node.text and (node.text ~= nil or old.text ~= nil) then
		realUi.text(node.key, node.text or "")
	end
	for ev in pairs(node.binds) do
		if not old.binds[ev] then
			realUi.bind(node.key, ev)
		end
	end
end

function M.applyTree(realUi, prevState, frameCtx)
	local prevNodes = (type(prevState) == "table" and type(prevState.nodes) == "table") and prevState.nodes or {}
	local prevOrder = (type(prevState) == "table" and type(prevState.order) == "table") and prevState.order or {}

	local childrenOf = {}
	local roots = {}
	local seenKey = {}
	for _, k in ipairs(frameCtx.order or {}) do
		local node = frameCtx.nodes[k]
		if node ~= nil and not seenKey[k] then
			seenKey[k] = true
			local p = node.parent or ""
			if p ~= "" and frameCtx.nodes[p] ~= nil and p ~= k then
				childrenOf[p] = childrenOf[p] or {}
				table.insert(childrenOf[p], k)
			else
				table.insert(roots, k)
			end
		end
	end

	local orderedKeys = {}
	local visited = {}
	local function visit(k)
		if visited[k] then return end
		visited[k] = true
		table.insert(orderedKeys, k)
		local kids = childrenOf[k]
		if kids ~= nil then
			for _, ck in ipairs(kids) do
				visit(ck)
			end
		end
	end
	for _, rk in ipairs(roots) do
		visit(rk)
	end

	local cleanNodes = {}
	for _, k in ipairs(orderedKeys) do
		cleanNodes[k] = frameCtx.nodes[k]
	end

	local hasChildren = {}
	for _, k in ipairs(orderedKeys) do
		local p = cleanNodes[k].parent or ""
		if p ~= "" and cleanNodes[p] ~= nil then
			hasChildren[p] = true
		end
	end
	for _, k in ipairs(orderedKeys) do
		local node = cleanNodes[k]
		if hasChildren[k] and node.text ~= nil then
			frameCtx.invalidText = frameCtx.invalidText or {}
			table.insert(frameCtx.invalidText, k)
			node.text = nil
		end
	end

	local prevChildren = {}
	for k, old in pairs(prevNodes) do
		local p = (type(old) == "table" and old.parent) or ""
		prevChildren[p] = prevChildren[p] or {}
		table.insert(prevChildren[p], k)
	end
	local gone = {}
	local function markGone(k)
		if gone[k] then return end
		gone[k] = true
		for _, ck in ipairs(prevChildren[k] or {}) do
			markGone(ck)
		end
	end
	for k, old in pairs(prevNodes) do
		local cur = cleanNodes[k]
		if type(old) ~= "table" or cur == nil or old.tag ~= cur.tag or old.parent ~= cur.parent then
			markGone(k)
		end
	end

	local function prevDepth(k)
		local d = 0
		local cur = prevNodes[k]
		local guard = 0
		while type(cur) == "table" and cur.parent ~= nil and cur.parent ~= "" and prevNodes[cur.parent] ~= nil and guard < 256 do
			d += 1
			cur = prevNodes[cur.parent]
			guard += 1
		end
		return d
	end
	local allGone = {}
	for k in pairs(gone) do
		table.insert(allGone, k)
	end
	table.sort(allGone, function(a, b)
		local da, db = prevDepth(a), prevDepth(b)
		if da ~= db then return da > db end
		return tostring(a) < tostring(b)
	end)
	local effectivePrev = {}
	for k, v in pairs(prevNodes) do
		if not gone[k] then
			effectivePrev[k] = v
		end
	end
	for _, k in ipairs(allGone) do
		realUi.remove(k)
	end

	local created = {}
	for _, k in ipairs(orderedKeys) do
		local node = cleanNodes[k]
		local old = effectivePrev[k]
		if old == nil then
			created[k] = true
			fillNewNode(realUi, node)
		else
			updateExistingNode(realUi, old, node)
		end
	end

	if type(realUi.insert) == "function" then
		local prevByParent = {}
		for _, k in ipairs(prevOrder) do
			local old = effectivePrev[k]
			if old ~= nil and cleanNodes[k] ~= nil and not created[k] then
				local p = old.parent or ""
				prevByParent[p] = prevByParent[p] or {}
				table.insert(prevByParent[p], k)
			end
		end
		local prevNext = {}
		for _, list in pairs(prevByParent) do
			for i = 1, #list - 1 do
				prevNext[list[i]] = list[i + 1]
			end
			if #list > 0 then
				prevNext[list[#list]] = false
			end
		end

		local nextDesired = {}
		local lastByParent = {}
		for i = #orderedKeys, 1, -1 do
			local k = orderedKeys[i]
			local p = cleanNodes[k].parent or ""
			nextDesired[k] = lastByParent[p]
			lastByParent[p] = k
		end
		for i = #orderedKeys, 1, -1 do
			local k = orderedKeys[i]
			local node = cleanNodes[k]
			local want = nextDesired[k]
			if created[k] then
				if want ~= nil then
					realUi.insert(k, node.parent or "", want)
				end
			elseif prevNext[k] ~= nil and prevNext[k] ~= (want or false) then
				realUi.insert(k, node.parent or "", want)
			end
		end
	end

	return { nodes = cleanNodes, order = orderedKeys }
end

return M
