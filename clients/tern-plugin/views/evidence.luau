--!nonstrict
-- Evidence tab: iOS/Android platform verification cards, failure summary and evidence artifacts.

local M = {}

local function fallbackClass(status): string
	local s = tostring(status or ""):lower()
	if s == "passed" or s == "succeeded" or s == "ok" or s == "done" then
		return "ok"
	end
	if s == "failed" or s == "error" or s == "blocked" then
		return "bad"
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

local function renderPlatform(ui, model, prefix, parent, title, platform, sh)
	ui.el(prefix .. "-sec", parent, "section")
	ui.classes(prefix .. "-sec", "workstation-evidence-platform workstation-evidence-" .. prefix)
	ui.el(prefix .. "-head", prefix .. "-sec", "div")
	ui.classes(prefix .. "-head", "workstation-card-head")
	ui.el(prefix .. "-title", prefix .. "-head", "h3")
	ui.classes(prefix .. "-title", "workstation-card-title")
	ui.text(prefix .. "-title", title)

	local status = tostring(type(platform) == "table" and platform.status or "unverified")
	local tone = sh and sh.toneForStatus and sh.toneForStatus(status) or fallbackClass(status)
	ui.el(prefix .. "-status", prefix .. "-head", "span")
	ui.classes(prefix .. "-status", "workstation-badge tone-" .. tostring(tone))
	ui.attr(prefix .. "-status", "data-status", status)
	ui.text(prefix .. "-status", sh and sh.statusTextCn and sh.statusTextCn(status) or status)

	local checks = collectChecks(platform)
	if #checks == 0 then
		ui.el(prefix .. "-nochecks", prefix .. "-sec", "p")
		ui.classes(prefix .. "-nochecks", "workstation-field-hint")
		ui.text(prefix .. "-nochecks", "尚未绑定验证检查项。")
	end
	for _, c in checks do
		local cKey = prefix .. "-check-" .. c.name
		ui.el(cKey, prefix .. "-sec", "div")
		ui.classes(cKey, "workstation-evidence-check workstation-check-" .. c.status)
		ui.attr(cKey, "data-status", c.status)
		ui.text(cKey, c.name .. "：" .. c.status)
	end
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local mobile = type(m.mobile) == "table" and m.mobile or {}

	ui.el("ev-root", "", "section")
	ui.classes("ev-root", "workstation-view workstation-evidence")

	ui.el("ev-page-head", "ev-root", "div")
	ui.classes("ev-page-head", "workstation-page-head")
	ui.el("ev-head", "ev-page-head", "div")
	ui.classes("ev-head", "workstation-head-titles")
	ui.el("ev-title", "ev-head", "h2")
	ui.classes("ev-title", "workstation-page-title")
	ui.text("ev-title", "验证证据")
	ui.el("ev-sub", "ev-head", "p")
	ui.classes("ev-sub", "workstation-page-sub")
	ui.text("ev-sub", "证据严格绑定 Git treeHash：代码改动后旧验证结果自动失效，需重新验证。")
	ui.el("evidence-refresh", "ev-page-head", "button")
	ui.classes("evidence-refresh", "workstation-btn workstation-btn-quiet")
	ui.attr("evidence-refresh", "type", "button")
	ui.text("evidence-refresh", "刷新证据")
	ui.bind("evidence-refresh", "click")

	if type(m.lastError) == "string" and m.lastError ~= "" then
		if sh and sh.liveBanner then
			sh.liveBanner(ui, "ev-error", "ev-root", m.lastError, "alert", "workstation-alert workstation-alert-bad")
		else
			ui.el("ev-error", "ev-root", "p")
			ui.classes("ev-error", "workstation-alert workstation-alert-bad")
			ui.attr("ev-error", "role", "alert")
			ui.text("ev-error", m.lastError)
		end
	end

	ui.el("ev-platform-grid", "ev-root", "div")
	ui.classes("ev-platform-grid", "workstation-ev-hero-grid")
	renderPlatform(ui, m, "ios", "ev-platform-grid", "iOS 验证", mobile.ios or m.ios, sh)
	renderPlatform(ui, m, "android", "ev-platform-grid", "Android 验证", mobile.android or m.android, sh)

	ui.el("ev-failures-card", "ev-root", "section")
	ui.classes("ev-failures-card", "workstation-card")
	ui.el("ev-failures-title", "ev-failures-card", "h3")
	ui.classes("ev-failures-title", "workstation-card-title")
	ui.text("ev-failures-title", "失败摘要")
	local failures = m.failures or {}
	if #failures == 0 then
		ui.el("ev-failures-empty", "ev-failures-card", "p")
		ui.classes("ev-failures-empty", "workstation-field-hint")
		ui.text("ev-failures-empty", "当前没有验证失败记录。")
	else
		ui.el("ev-failures", "ev-failures-card", "div")
		for i, f in failures do
			local fKey = "ev-fail-" .. tostring(i)
			ui.el(fKey, "ev-failures", "p")
			ui.classes(fKey, "workstation-evidence-failure")
			ui.text(fKey, type(f) == "table" and tostring(f.summary or f.message or f.reason or i) or tostring(f))
		end
	end

	ui.el("ev-items-card", "ev-root", "section")
	ui.classes("ev-items-card", "workstation-card")
	ui.el("ev-list-head", "ev-items-card", "div")
	ui.classes("ev-list-head", "workstation-card-head")
	ui.el("ev-list-title", "ev-list-head", "h3")
	ui.classes("ev-list-title", "workstation-card-title")
	ui.text("ev-list-title", "证据产物")
	ui.el("ev-list-count", "ev-list-head", "span")
	ui.classes("ev-list-count", "workstation-card-meta")
	ui.text("ev-list-count", tostring(#(m.evidence or {})) .. " 项")

	ui.el("ev-list", "ev-items-card", "div")
	ui.classes("ev-list", "workstation-stack")
	local items = m.evidence or {}
	if #items == 0 then
		ui.el("ev-empty", "ev-list", "p")
		ui.classes("ev-empty", "workstation-field-hint")
		ui.text("ev-empty", "运行构建、单测或模拟器验证后，截图与报告会出现在这里。")
	end
	local shown = 0
	for i, item in items do
		if type(item) == "table" and shown < 100 then
			shown += 1
			local id = tostring(item.id or item.artifactId or i)
			local rowKey = "ev-item-" .. id
			ui.el(rowKey, "ev-list", "div")
			ui.classes(rowKey, "workstation-evidence-item")
			ui.attr(rowKey, "data-kind", tostring(item.kind or "artifact"))

			ui.el(rowKey .. "-top", rowKey, "div")
			ui.classes(rowKey .. "-top", "workstation-card-head")
			ui.el("ev-label-" .. id, rowKey .. "-top", "span")
			ui.classes("ev-label-" .. id, "workstation-section-title")
			ui.text("ev-label-" .. id, tostring(item.label or item.kind or item.name or "证据"))

			local st = tostring(item.status or item.verdict or "available")
			local tone = sh and sh.toneForStatus and sh.toneForStatus(st) or fallbackClass(st)
			ui.el("ev-status-" .. id, rowKey .. "-top", "span")
			ui.classes("ev-status-" .. id, "workstation-badge tone-" .. tostring(tone))
			ui.text("ev-status-" .. id, st)

			local summaryText = tostring(item.summary or item.detail or item.kind or "")
			if summaryText ~= "" then
				ui.el("ev-summary-" .. id, rowKey, "p")
				ui.classes("ev-summary-" .. id, "workstation-field-hint")
				ui.text("ev-summary-" .. id, summaryText)
			end

			local openKey = "evidence-open-" .. id
			ui.el(openKey, rowKey, "button")
			ui.classes(openKey, "workstation-btn")
			ui.attr(openKey, "type", "button")
			ui.attr(openKey, "data-artifact", tostring(item.artifactId or item.path or id))
			ui.text(openKey, "查看报告")
			ui.bind(openKey, "click")
		end
	end
end

return M
