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

return M
