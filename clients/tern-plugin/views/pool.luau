--!nonstrict
-- Pool & Resources tab: directory pool slots (parallel mutex) and mobile device leases.

local M = {}

local function statusTone(status: string, sh: any): string
	local s = status:lower()
	if s == "idle" or s == "clean" or s == "available" or s == "ready" then return "ok" end
	if s == "leased" or s == "active" or s == "busy" or s == "running" then return "accent" end
	if s == "quarantined" or s == "failed" or s == "dirty" then return "bad" end
	if s == "draining" or s == "releasing" or s == "pending" then return "warn" end
	return "muted"
end

function M.render(ui: any, model: any, deps: any)
	local m = type(model) == "table" and model or {}
	local sh = type(deps) == "table" and deps.shared or nil
	local data = type(m.resourcesData) == "table" and m.resourcesData or {}
	local slots = type(data.poolSlots) == "table" and data.poolSlots or {}
	local devices = type(data.devices) == "table" and data.devices or {}

	ui.el("pool-root", "", "section")
	ui.classes("pool-root", "workstation-view workstation-pool")

	ui.el("pool-head", "pool-root", "div")
	ui.classes("pool-head", "workstation-page-head")
	ui.el("pool-head-titles", "pool-head", "div")
	ui.classes("pool-head-titles", "workstation-head-titles")
	ui.el("pool-title", "pool-head-titles", "h2")
	ui.classes("pool-title", "workstation-page-title")
	ui.text("pool-title", "工作区、目录池与设备互斥")
	ui.el("pool-sub", "pool-head-titles", "p")
	ui.classes("pool-sub", "workstation-page-sub")
	ui.text("pool-sub", "本地目录池承接 FutuClient1..N 并行工程模式；全局加锁顺序：writer lease → 目录槽位 → 设备租约 → 编译 lane。")

	ui.el("pool-refresh", "pool-head", "button")
	ui.attr("pool-refresh", "type", "button")
	ui.classes("pool-refresh", "workstation-btn")
	ui.text("pool-refresh", "刷新资源")
	ui.bind("pool-refresh", "click")

	ui.el("pool-slots-card", "pool-root", "section")
	ui.classes("pool-slots-card", "workstation-card")
	ui.el("pool-slots-head", "pool-slots-card", "div")
	ui.classes("pool-slots-head", "workstation-card-head")
	ui.el("pool-slots-title", "pool-slots-head", "h3")
	ui.classes("pool-slots-title", "workstation-card-title")
	ui.text("pool-slots-title", "目录池槽位 (Directory Pool)")
	ui.el("pool-slots-count", "pool-slots-head", "span")
	ui.classes("pool-slots-count", "workstation-card-meta")
	ui.text("pool-slots-count", tostring(#slots) .. " 个槽位")

	if #slots == 0 then
		ui.el("pool-empty", "pool-slots-card", "p")
		ui.classes("pool-empty", "workstation-field-hint")
		ui.text("pool-empty", "当前尚未导入目录池槽位。可通过 workstation pool import 或配置多工程目录池后在此查看并行互斥状态。")
	end
	for i, s in ipairs(slots) do
		if type(s) == "table" then
			local id = tostring(s.id or s.slotId or i)
			local st = tostring(s.state or s.status or "idle")
			local tone = statusTone(st, sh)
			local key = "pool-slot-" .. tostring(i)
			ui.el(key, "pool-slots-card", "div")
			ui.classes(key, "workstation-kv-row")
			ui.el(key .. "-id", key, "span")
			ui.classes(key .. "-id", "workstation-mono")
			ui.text(key .. "-id", id)
			ui.el(key .. "-st", key, "span")
			ui.classes(key .. "-st", "workstation-badge tone-" .. tone)
			ui.text(key .. "-st", st)
			ui.el(key .. "-p", key, "span")
			ui.classes(key .. "-p", "workstation-kv-v workstation-muted")
			ui.text(key .. "-p", tostring(s.path or s.dir or s.rootPath or s.cwd or ""))
		end
	end

	ui.el("pool-devices-card", "pool-root", "section")
	ui.classes("pool-devices-card", "workstation-card")
	ui.el("pool-devices-title", "pool-devices-card", "h3")
	ui.classes("pool-devices-title", "workstation-card-title")
	ui.text("pool-devices-title", "移动设备租约 (iOS / Android)")
	if #devices == 0 then
		ui.el("pool-dev-empty", "pool-devices-card", "p")
		ui.classes("pool-dev-empty", "workstation-field-hint")
		ui.text("pool-dev-empty", "当前无登记模拟器设备或活跃设备租约。")
	end
	for i, d in ipairs(devices) do
		if type(d) == "table" then
			local key = "pool-dev-" .. tostring(i)
			ui.el(key, "pool-devices-card", "div")
			ui.classes(key, "workstation-kv-row")
			ui.el(key .. "-n", key, "span")
			ui.text(key .. "-n", tostring(d.name or d.deviceId or d.id or d.udid or i))
			ui.el(key .. "-p", key, "span")
			ui.classes(key .. "-p", "workstation-badge tone-muted")
			ui.text(key .. "-p", tostring(d.platform or d.kind or "device"))
		end
	end
end

return M
