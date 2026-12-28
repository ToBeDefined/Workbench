--!nonstrict
-- Evidence tab: iOS/Android verification gate states, failure summary and evidence items. Pure Luau.

local M = {}

local function fallbackClass(status): string
	local s = tostring(status or ""):lower()
	if s == "passed" or s == "succeeded" or s == "ok" or s == "done" then
		return "ok"
	end
	if s == "failed" or s == "error" or s == "blocked" then
		return "failed"
	end
	return "muted"
end

local function collectChecks(platform)
	local out = {}
	if type(platform) ~= "table" then
		return out
	end
	local checks = platform.checks or platform.gates
	if type(checks) == "table" then
		local isArray = #checks > 0
		if isArray then
			for _, c in checks do
				if type(c) == "table" then
					table.insert(out, {
						name = tostring(c.name or c.id or c.kind or "check"),
						status = tostring(c.status or c.result or "unknown"),
					})
				else
					table.insert(out, { name = tostring(c), status = "unknown" })
				end
			end
			return out
		end
		local keys = {}
		for k in checks do
			table.insert(keys, tostring(k))
		end
		table.sort(keys)
		for _, k in keys do
			local v = checks[k]
			table.insert(out, {
				name = k,
				status = type(v) == "table" and tostring(v.status or "unknown") or tostring(v),
			})
		end
		return out
	end
	local keys = {}
	for k, v in platform do
		if k ~= "status" and k ~= "summary" and (type(v) == "string" or type(v) == "table") then
			table.insert(keys, tostring(k))
		end
	end
	table.sort(keys)
	for _, k in keys do
		local v = platform[k]
		table.insert(out, { name = k, status = type(v) == "table" and tostring(v.status or "unknown") or tostring(v) })
	end
	return out
end

local function renderPlatform(ui, model, prefix, parent, title, platform)
	local sh = nil
	ui.el(prefix .. "-sec", parent, "section")
	ui.classes(prefix .. "-sec", "wb-evidence-platform wb-evidence-" .. prefix)
	ui.el(prefix .. "-title", prefix .. "-sec", "h3")
	ui.text(prefix .. "-title", title)

	local status = tostring(type(platform) == "table" and platform.status or "unverified")
	ui.el(prefix .. "-status", prefix .. "-sec", "span")
	ui.classes(prefix .. "-status", "wb-badge wb-status-" .. status)
	ui.attr(prefix .. "-status", "data-status", status)
	ui.text(prefix .. "-status", status)

	local checks = collectChecks(platform)
	for _, c in checks do
		local cKey = prefix .. "-check-" .. c.name
		ui.el(cKey, prefix .. "-sec", "div")
		ui.classes(cKey, "wb-evidence-check wb-check-" .. c.status)
		ui.attr(cKey, "data-status", c.status)
		ui.text(cKey, c.name .. ": " .. c.status)
	end
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local mobile = type(m.mobile) == "table" and m.mobile or {}

	ui.el("ev-root", "", "section")
	ui.classes("ev-root", "wb-view wb-view-evidence")

	renderPlatform(ui, m, "ios", "ev-root", "iOS verification", mobile.ios or m.ios)
	renderPlatform(ui, m, "android", "ev-root", "Android verification", mobile.android or m.android)

	ui.el("ev-failures-title", "ev-root", "h3")
	ui.text("ev-failures-title", "Failure summary")
	local failures = m.failures or {}
	if #failures == 0 then
		ui.el("ev-failures-empty", "ev-root", "p")
		ui.classes("ev-failures-empty", "wb-muted")
		ui.text("ev-failures-empty", "No verification failures recorded.")
	else
		ui.el("ev-failures", "ev-root", "div")
		for i, f in failures do
			local fKey = "ev-fail-" .. tostring(i)
			ui.el(fKey, "ev-failures", "p")
			ui.classes(fKey, "wb-evidence-failure")
			ui.text(fKey, type(f) == "table" and tostring(f.summary or f.message or f.reason or i) or tostring(f))
		end
	end

	ui.el("ev-list-title", "ev-root", "h3")
	ui.text("ev-list-title", "Evidence items (" .. tostring(#(m.evidence or {})) .. ")")
	ui.el("ev-list", "ev-root", "div")
	local items = m.evidence or {}
	if #items == 0 then
		ui.el("ev-empty", "ev-list", "p")
		ui.classes("ev-empty", "wb-muted")
		ui.text("ev-empty", "No evidence artifacts attached yet.")
	end
	local shown = 0
	for i, item in items do
		if type(item) == "table" and shown < 100 then
			shown += 1
			local id = tostring(item.id or item.artifactId or i)
			local rowKey = "ev-item-" .. id
			ui.el(rowKey, "ev-list", "div")
			ui.classes(rowKey, "wb-evidence-item")
			ui.attr(rowKey, "data-kind", tostring(item.kind or "artifact"))

			ui.el("ev-label-" .. id, rowKey, "span")
			ui.text("ev-label-" .. id, tostring(item.label or item.kind or item.name or "Evidence"))

			local st = tostring(item.status or "available")
			local tone = type(deps) == "table" and deps.shared and deps.shared.statusClass and deps.shared.statusClass(st) or fallbackClass(st)
			ui.el("ev-status-" .. id, rowKey, "span")
			ui.classes("ev-status-" .. id, "wb-badge " .. tostring(tone))
			ui.text("ev-status-" .. id, st)

			ui.el("ev-summary-" .. id, rowKey, "p")
			ui.classes("ev-summary-" .. id, "wb-muted")
			ui.text("ev-summary-" .. id, tostring(item.summary or item.detail or ""))

			local openKey = "evidence-open-" .. id
			ui.el(openKey, rowKey, "button")
			ui.classes(openKey, "wb-btn wb-evidence-open")
			ui.attr(openKey, "type", "button")
			ui.attr(openKey, "data-artifact", tostring(item.artifactId or item.path or id))
			ui.text(openKey, "Open report")
			ui.bind(openKey, "click")
		end
	end
end

return M
