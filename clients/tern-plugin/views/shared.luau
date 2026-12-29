--!nonstrict
-- Shared status mappings, small render helpers and a fake bundle `ui` recorder for tests.
-- Zero requires; pure Luau and restricted-bundle safe.

local M = {}

local STATUS_LABELS = {
	running = "Running",
	in_progress = "Running",
	queued = "Queued",
	active = "Active",
	blocked = "Needs input",
	waiting_gate = "Awaiting approval",
	awaiting_approval = "Awaiting approval",
	attention = "Needs input",
	open = "Open",
	pending = "Pending",
	done = "Done",
	completed = "Completed",
	succeeded = "Passed",
	passed = "Passed",
	failed = "Failed",
	cancelled = "Cancelled",
	rejected = "Rejected",
	approved = "Approved",
	resolved = "Resolved",
	expired = "Expired",
	offline = "Offline",
}

function M.statusLabel(status): string
	local s = tostring(status or ""):lower()
	if STATUS_LABELS[s] then
		return STATUS_LABELS[s]
	end
	if s == "" then
		return "Unknown"
	end
	return s:sub(1, 1):upper() .. s:sub(2)
end

function M.statusClass(status): string
	local s = tostring(status or ""):lower()
	if s == "done" or s == "completed" or s == "succeeded" or s == "passed" or s == "approved" or s == "resolved" then
		return "ok"
	end
	if s == "failed" or s == "rejected" or s == "expired" or s == "error" then
		return "failed"
	end
	if s == "blocked" or s == "waiting_gate" or s == "awaiting_approval" or s == "open" or s == "pending" or s == "attention" then
		return "warn"
	end
	if s == "running" or s == "in_progress" or s == "active" or s == "queued" then
		return "accent"
	end
	return "muted"
end

function M.taskGroup(task): string
	if type(task) ~= "table" then
		return "running"
	end
	local s = tostring(task.status or task.state or ""):lower()
	if s == "done" or s == "completed" or s == "succeeded" or s == "failed" or s == "cancelled" then
		return "done"
	end
	if s == "blocked" or s == "waiting_gate" or s == "awaiting_approval" or task.hasOpenGate == true then
		return "attention"
	end
	return "running"
end

function M.riskLabel(risk): string
	local r = tostring(risk or ""):upper()
	if r == "A0" or r == "A1" then
		return "Low risk"
	elseif r == "A2" then
		return "Medium risk"
	elseif r == "A3" then
		return "Elevated risk"
	elseif r == "A4" then
		return "High risk · human required"
	end
	return "Risk " .. r
end

function M.truncateBytes(text, maxBytes): string
	local s = tostring(text or "")
	local limit = tonumber(maxBytes) or 0
	if limit <= 0 then
		return ""
	end
	if #s <= limit then
		return s
	end
	local out = {}
	local total = 0
	for _, code in utf8.codes(s) do
		local ch = utf8.char(code)
		local b = #ch
		if total + b > limit then
			break
		end
		table.insert(out, ch)
		total += b
	end
	return table.concat(out)
end

function M.el(ui, key, parent, tag, opts)
	ui.el(key, parent or "", tag or "div")
	if opts == nil then
		return key
	end
	if opts.classes then
		ui.classes(key, opts.classes)
	end
	if opts.attrs then
		for name, val in opts.attrs do
			if val ~= nil then
				ui.attr(key, name, tostring(val))
			end
		end
	end
	if opts.text ~= nil then
		ui.text(key, tostring(opts.text))
	end
	if opts.bind then
		local events = opts.bind
		if type(events) == "string" then
			ui.bind(key, events)
		else
			for _, evName in events do
				ui.bind(key, evName)
			end
		end
	end
	return key
end

function M.text(ui, key, parent, value, className)
	ui.el(key, parent or "", "span")
	if className and className ~= "" then
		ui.classes(key, className)
	end
	ui.text(key, tostring(value or ""))
	return key
end

function M.button(ui, key, parent, label, className, attrs)
	ui.el(key, parent, "button")
	ui.classes(key, className or "wb-btn")
	ui.attr(key, "type", "button")
	if attrs then
		for name, val in attrs do
			if val ~= nil then
				ui.attr(key, name, tostring(val))
			end
		end
	end
	ui.text(key, tostring(label))
	ui.bind(key, "click")
	return key
end

function M.badge(ui, key, parent, label, tone)
	ui.el(key, parent, "span")
	ui.classes(key, "wb-badge " .. tostring(tone or ""))
	ui.attr(key, "data-tone", tostring(tone or "muted"))
	ui.text(key, tostring(label))
	return key
end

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

	function ui.shortcut(key, chord, action, opts)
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

function M.styleFor(tag, cls)
	local t = tostring(tag or "div")
	local c = tostring(cls or "")
	local s = ""
	if hasClass(c, "wb-mission-root") then
		s = "display:flex;flex-direction:column;gap:10px;padding:14px 16px;color:var(--t1);font-size:13px;line-height:1.45;box-sizing:border-box;width:100%;overflow-y:auto"
	elseif hasClass(c, "wb-tabs") then
		s = "display:flex;flex-direction:row;align-items:center;gap:4px;padding-bottom:8px;border-bottom:1px solid var(--l2);margin-bottom:2px"
	elseif hasClass(c, "wb-tab") then
		s = "padding:4px 11px;border-radius:6px;border:1px solid transparent;background:transparent;color:var(--t2);font-size:12.5px;cursor:pointer"
		if hasClass(c, "selected") then
			s = s .. ";background:var(--bg-2);color:var(--t1);border-color:var(--l2);font-weight:600"
		end
	elseif hasClass(c, "wb-view") then
		s = "display:flex;flex-direction:column;gap:8px"
	elseif hasClass(c, "wb-gate-row") then
		s = "display:flex;flex-direction:column;gap:5px;padding:10px 12px;border:1px solid var(--l2);border-radius:8px;background:var(--bg-4)"
	elseif hasClass(c, "wb-gate-pending") then
		s = "margin:2px 0 0 0;font-size:12px;color:var(--t2)"
	elseif hasClass(c, "wb-gate-recommended") then
		s = "font-size:12px;color:var(--t2)"
	elseif hasClass(c, "wb-gate-question") then
		s = "margin:0;font-weight:600;color:var(--t1)"
	elseif hasClass(c, "wb-gate-note") or hasClass(c, "wb-filter-input") or t == "input" then
		s = "padding:5px 9px;border:1px solid var(--l2);border-radius:6px;background:var(--bg-1);color:var(--t1);font-size:12.5px;box-sizing:border-box;width:320px;max-width:100%;margin:2px 0"
	elseif hasClass(c, "wb-btn-approve") then
		s = "padding:4px 12px;border-radius:6px;border:1px solid transparent;background:var(--accent);color:#ffffff;font-size:12.5px;cursor:pointer;margin-right:6px"
	elseif hasClass(c, "wb-btn-reject") then
		s = "padding:4px 12px;border-radius:6px;border:1px solid var(--l2);background:var(--bg-2);color:var(--t1);font-size:12.5px;cursor:pointer;margin-right:6px"
	elseif hasClass(c, "wb-btn") then
		s = "padding:4px 12px;border-radius:6px;border:1px solid var(--l2);background:var(--bg-2);color:var(--t1);font-size:12.5px;cursor:pointer;margin-right:6px"
	elseif hasClass(c, "wb-task-row") then
		s = "display:flex;flex-direction:row;align-items:center;gap:10px;padding:6px 10px;border:1px solid var(--l1);border-radius:6px;background:var(--bg-1);cursor:pointer"
		if hasClass(c, "selected") then
			s = s .. ";border-color:var(--accent);background:var(--bg-2)"
		end
	elseif hasClass(c, "wb-group") then
		s = "display:flex;flex-direction:column;gap:5px"
	elseif hasClass(c, "wb-muted") or hasClass(c, "wb-badge") then
		s = "font-size:12px;color:var(--t2);margin:0"
	elseif hasClass(c, "wb-banner") then
		s = "margin:0;padding:6px 10px;border-radius:6px;background:var(--bg-2);color:var(--t1);font-size:12.5px"
	elseif hasClass(c, "wb-sidebar-root") then
		s = "display:flex;flex-direction:column;gap:6px;padding:8px 10px;font-size:12px;color:var(--t1)"
	elseif hasClass(c, "wb-statusbar-widget") then
		s = "font-size:11.5px;color:var(--t2);padding:0 6px"
	elseif t == "h2" then
		s = "margin:6px 0 2px 0;font-size:14px;font-weight:600;color:var(--t1)"
	elseif t == "h3" then
		s = "margin:4px 0 2px 0;font-size:13px;font-weight:600;color:var(--t1)"
	elseif t == "p" then
		s = "margin:0;color:var(--t1)"
	elseif t == "ul" then
		s = "margin:0;padding-left:18px;display:flex;flex-direction:column;gap:3px"
	end
	return s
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
			node = { key = k, parent = p, tag = tg, attrs = {}, classes = "", text = nil, binds = {}, __style = nil }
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
		if node ~= nil then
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

local function computedStyle(node)
	local s = M.styleFor(node.tag, node.classes)
	if node.attrs.style ~= nil and node.attrs.style ~= "" then
		s = s .. ";" .. node.attrs.style
	end
	return s
end

local function applyValue(realUi, node)
	local v = node.attrs.value
	if v == nil then
		return
	end
	if node.tag == "input" and type(realUi.field) == "function" then
		pcall(realUi.field, node.key, v)
	else
		realUi.attr(node.key, "value", v)
	end
end

local function fillNewNode(realUi, node)
	realUi.el(node.key, node.parent, node.tag)
	for name, val in pairs(node.attrs) do
		if name ~= "style" and name ~= "value" then
			realUi.attr(node.key, name, val)
		end
	end
	applyValue(realUi, node)
	local st = computedStyle(node)
	node.__style = st
	if st ~= "" then
		realUi.attr(node.key, "style", st)
	end
	if node.classes ~= "" then
		realUi.classes(node.key, node.classes)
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
		if name ~= "style" and name ~= "value" and old.attrs[name] ~= val then
			realUi.attr(node.key, name, val)
		end
	end
	for name, _ in pairs(old.attrs) do
		if name ~= "style" and name ~= "value" and node.attrs[name] == nil then
			if type(realUi.unset) == "function" then
				pcall(realUi.unset, node.key, name)
			else
				realUi.attr(node.key, name, "")
			end
		end
	end
	if node.attrs.value ~= old.attrs.value then
		if node.attrs.value ~= nil then
			applyValue(realUi, node)
		elseif type(realUi.field) == "function" and node.tag == "input" then
			pcall(realUi.field, node.key, "")
		else
			realUi.attr(node.key, "value", "")
		end
	end
	local st = computedStyle(node)
	node.__style = st
	if old.__style ~= st then
		realUi.attr(node.key, "style", st)
	end
	if old.classes ~= node.classes then
		realUi.classes(node.key, node.classes)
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
	local effectivePrev = {}
	for k, v in pairs(prevNodes) do
		effectivePrev[k] = v
	end
	local removed = {}
	for k, node in pairs(prevNodes) do
		if frameCtx.nodes[k] == nil then
			removed[k] = true
		end
	end
	local rootsToRemove = {}
	for k, _ in pairs(removed) do
		local cur = prevNodes[k]
		local hasRemovedAncestor = false
		local guard = 0
		while cur ~= nil and cur.parent ~= nil and cur.parent ~= "" and guard < 64 do
			if removed[cur.parent] then
				hasRemovedAncestor = true
				break
			end
			cur = prevNodes[cur.parent]
			guard += 1
		end
		if not hasRemovedAncestor then
			table.insert(rootsToRemove, k)
		end
	end
	for _, k in ipairs(rootsToRemove) do
		pcall(realUi.remove, k)
	end

	for k, node in pairs(frameCtx.nodes) do
		local old = prevNodes[k]
		if old ~= nil and (old.tag ~= node.tag or old.parent ~= node.parent) then
			pcall(realUi.remove, k)
			local dropSet = { [k] = true }
			local changed = true
			while changed do
				changed = false
				for pk, pv in pairs(prevNodes) do
					if dropSet[pk] == nil and dropSet[pv.parent] ~= nil then
						dropSet[pk] = true
						changed = true
					end
				end
			end
			for dk, _ in pairs(dropSet) do
				effectivePrev[dk] = nil
			end
		end
	end

	for _, k in ipairs(frameCtx.order) do
		local node = frameCtx.nodes[k]
		if node ~= nil then
			local old = effectivePrev[k]
			if old == nil then
				fillNewNode(realUi, node)
			else
				updateExistingNode(realUi, old, node)
			end
		end
	end

	return { nodes = frameCtx.nodes }
end

function M.isBlockModel(model)
	if type(model) ~= "table" then
		return false
	end
	return model.nativeLeaves ~= nil or model.loading ~= nil or type(model.summary) == "string"
end

function M.isStatusbarModel(model)
	if type(model) ~= "table" then
		return false
	end
	return model.activeTab == nil and type(model.text) == "string"
end

return M
