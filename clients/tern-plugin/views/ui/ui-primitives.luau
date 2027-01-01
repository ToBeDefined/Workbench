--!nonstrict
-- Encapsulated Tern UI Kit primitives (Button, Badge, Card, EmptyState, Banner, Form Fields, KV rows).
-- Zero requires; pure Luau and restricted-bundle safe.

local M = {}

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

function M.elText(ui, key, parent, tag, cls, text)
	ui.el(key, parent, tag)
	if cls ~= nil and cls ~= "" then
		ui.classes(key, cls)
	end
	ui.text(key, tostring(text or ""))
	return key
end

function M.button(ui, key, parent, label, className, attrs)
	ui.el(key, parent, "button")
	ui.classes(key, className or "workstation-btn")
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
	ui.classes(key, "workstation-badge " .. tostring(tone or ""))
	ui.attr(key, "data-tone", tostring(tone or "muted"))
	ui.text(key, tostring(label))
	return key
end

function M.labeledField(ui, opts)
	local o = type(opts) == "table" and opts or {}
	local controlKey = tostring(o.controlKey or o.key or "")
	local controlId = tostring(o.controlId or o.id or controlKey)
	local parent = tostring(o.parent or "")
	local tag = tostring(o.tag or "input")

	if o.labelKey ~= nil then
		local lKey = tostring(o.labelKey)
		ui.el(lKey, tostring(o.labelParent or parent), tostring(o.labelTag or "label"))
		if o.labelClass ~= nil and o.labelClass ~= "" then
			ui.classes(lKey, tostring(o.labelClass))
		end
		ui.attr(lKey, "for", controlId)
		ui.text(lKey, tostring(o.labelText or ""))
	end

	ui.el(controlKey, parent, tag)
	if o.classes ~= nil and o.classes ~= "" then
		ui.classes(controlKey, tostring(o.classes))
	end
	if o.labelKey ~= nil or o.id ~= nil or o.controlId ~= nil then
		ui.attr(controlKey, "id", controlId)
	end
	if o.ariaLabel ~= nil and o.ariaLabel ~= "" then
		ui.attr(controlKey, "aria-label", tostring(o.ariaLabel))
	end
	if type(o.attrs) == "table" then
		for name, val in o.attrs do
			if val ~= nil then
				ui.attr(controlKey, tostring(name), tostring(val))
			end
		end
	end
	if o.bind ~= false then
		ui.bind(controlKey, tostring(o.bind or "input"))
	end
	return controlKey
end

function M.toggleButton(ui, key, parent, label, active, opts)
	local o = type(opts) == "table" and opts or {}
	local baseClass = tostring(o.baseClass or "workstation-seg-btn")
	local activeClass = tostring(o.activeClass or "is-active")
	local isActive = active == true

	ui.el(key, parent, "button")
	ui.attr(key, "type", "button")
	ui.classes(key, isActive and (baseClass .. " " .. activeClass) or baseClass)
	ui.attr(key, "aria-pressed", isActive and "true" or "false")
	if type(o.attrs) == "table" then
		for name, val in o.attrs do
			if val ~= nil then
				ui.attr(key, tostring(name), tostring(val))
			end
		end
	end
	ui.text(key, tostring(label or ""))
	ui.bind(key, "click")
	return key
end

function M.busyButton(ui, key, parent, label, busy, opts)
	local o = type(opts) == "table" and opts or {}
	local baseClass = tostring(o.baseClass or "workstation-btn")
	local isBusy = busy == true

	ui.el(key, parent, "button")
	ui.attr(key, "type", "button")
	ui.classes(key, isBusy and (baseClass .. " is-disabled") or baseClass)
	if isBusy then
		ui.attr(key, "disabled", "true")
		ui.attr(key, "aria-disabled", "true")
	end
	if type(o.attrs) == "table" then
		for name, val in o.attrs do
			if val ~= nil then
				ui.attr(key, tostring(name), tostring(val))
			end
		end
	end
	ui.text(key, tostring(label or ""))
	ui.bind(key, "click")
	return key
end

function M.disclosureButton(ui, key, parent, label, expanded, opts)
	local o = type(opts) == "table" and opts or {}
	local isExpanded = expanded == true
	local stateStr = isExpanded and "true" or "false"

	ui.el(key, parent, "button")
	if o.classes ~= nil and o.classes ~= "" then
		ui.classes(key, tostring(o.classes))
	end
	ui.attr(key, "type", "button")
	ui.attr(key, "aria-expanded", stateStr)
	if o.dataExpanded ~= false then
		ui.attr(key, "data-expanded", stateStr)
	end
	if type(o.attrs) == "table" then
		for name, val in o.attrs do
			if val ~= nil then
				ui.attr(key, tostring(name), tostring(val))
			end
		end
	end
	ui.text(key, tostring(label or ""))
	ui.bind(key, "click")
	return key
end

function M.liveBanner(ui, key, parent, text, role, className, tag)
	local r = tostring(role or "status")
	ui.el(key, parent, tostring(tag or "p"))
	if className ~= nil and className ~= "" then
		ui.classes(key, tostring(className))
	end
	ui.attr(key, "role", r)
	if r == "status" then
		ui.attr(key, "aria-live", "polite")
	end
	ui.text(key, tostring(text or ""))
	return key
end

-- Semantic tone banner ("ok" | "warn" | "bad" | "info") with accessible live region role.
function M.banner(ui, key, parent, text, tone, opts)
	local o = type(opts) == "table" and opts or {}
	local t = tostring(tone or "info"):lower()
	if t ~= "ok" and t ~= "warn" and t ~= "bad" and t ~= "info" then
		t = "info"
	end
	local role = o.role or (t == "bad" and "alert" or "status")
	local extra = (type(o.classes) == "string" and o.classes ~= "") and (" " .. o.classes) or ""
	local cls = "workstation-alert workstation-alert-" .. t .. extra
	M.liveBanner(ui, key, parent, text, role, cls, o.tag)
	ui.attr(key, "data-tone", t)
	return key
end

-- Card container with optional header (title + meta).
function M.card(ui, key, parent, opts)
	local o = type(opts) == "table" and opts or {}
	local tag = tostring(o.tag or "section")
	local cls = (type(o.classes) == "string" and o.classes ~= "") and ("workstation-card " .. o.classes) or "workstation-card"
	ui.el(key, parent or "", tag)
	ui.classes(key, cls)
	if type(o.attrs) == "table" then
		for name, val in o.attrs do
			if val ~= nil then
				ui.attr(key, tostring(name), tostring(val))
			end
		end
	end
	if o.title ~= nil or o.meta ~= nil then
		local headKey = tostring(o.headKey or (key .. "-head"))
		ui.el(headKey, key, "div")
		ui.classes(headKey, "workstation-card-head")
		if o.title ~= nil then
			local titleKey = tostring(o.titleKey or (key .. "-title"))
			local titleTag = tostring(o.titleTag or "h2")
			M.elText(ui, titleKey, headKey, titleTag, "workstation-card-title", o.title)
		end
		if o.meta ~= nil then
			local metaKey = tostring(o.metaKey or (key .. "-meta"))
			M.elText(ui, metaKey, headKey, "span", "workstation-card-meta", o.meta)
		end
	end
	return key
end

-- Empty state placeholder box with title, optional description, and optional CTA button.
function M.emptyState(ui, key, parent, opts)
	local o = type(opts) == "table" and opts or {}
	local cls = (type(o.classes) == "string" and o.classes ~= "") and ("workstation-empty-box " .. o.classes) or "workstation-empty-box"
	ui.el(key, parent or "", tostring(o.tag or "div"))
	ui.classes(key, cls)
	if o.title ~= nil then
		M.elText(ui, tostring(o.titleKey or (key .. "-title")), key, "div", "workstation-empty-title", o.title)
	end
	if o.description ~= nil and o.description ~= "" then
		M.elText(ui, tostring(o.descKey or (key .. "-desc")), key, "div", "workstation-empty-desc", o.description)
	end
	if type(o.action) == "table" and o.action.key ~= nil then
		M.button(
			ui,
			tostring(o.action.key),
			key,
			tostring(o.action.label or ""),
			o.action.classes or "workstation-btn workstation-btn-primary",
			o.action.attrs
		)
	end
	return key
end

function M.kvRow(ui, key, parent, label, value, mono)
	ui.el(key, parent, "div")
	ui.classes(key, "workstation-kv-row")
	M.elText(ui, key .. "-k", key, "span", "workstation-kv-k", label)
	M.elText(ui, key .. "-v", key, "span", mono and "workstation-kv-v workstation-mono" or "workstation-kv-v", value)
	return key
end

return M
