--!nonstrict
-- Domain formatting, status/tone mapping, and model-kind detection helpers.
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

local STATUS_TEXT_CN = {
	running = "进行中",
	in_progress = "进行中",
	ready = "就绪",
	draft = "草稿",
	planning = "规划中",
	verifying = "验证中",
	waiting_gate = "待审批",
	waiting_human = "待人工确认",
	blocked = "阻塞",
	done = "已完成",
	completed = "已完成",
	succeeded = "已通过",
	passed = "已通过",
	failed = "失败",
	cancelled = "已取消",
	canceled = "已取消",
	open = "待审批",
	resolved = "已处理",
	opened = "进行中",
	merged = "已合并",
	closed = "已关闭",
	success = "通过",
	manual = "手动",
	pending = "等待中",
}

local MR_STATUS_TEXT_CN_OVERRIDES = {
	open = "进行中",
	passed = "通过",
	running = "运行中",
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

function M.isBlockModel(model): boolean
	if type(model) ~= "table" then
		return false
	end
	return model.nativeLeaves ~= nil or model.loading ~= nil or type(model.summary) == "string"
end

function M.isStatusbarModel(model): boolean
	if type(model) ~= "table" then
		return false
	end
	return model.activeTab == nil and type(model.text) == "string"
end

-- Semantic tone and Chinese label helpers for Workstation views.
function M.toneForStatus(status): string
	local s = tostring(status or ""):lower()
	if s == "done" or s == "completed" or s == "succeeded" or s == "passed" or s == "approved" or s == "resolved" then
		return "ok"
	end
	if s == "failed" or s == "rejected" or s == "error" then
		return "bad"
	end
	if s == "cancelled" or s == "canceled" or s == "expired" then
		return "muted"
	end
	if s == "blocked" or s == "waiting_gate" or s == "awaiting_approval" or s == "waiting_human" or s == "open" then
		return "warn"
	end
	if s == "running" or s == "in_progress" or s == "active" or s == "verifying" then
		return "accent"
	end
	if s == "planning" or s == "pending" or s == "queued" then
		return "live"
	end
	return "muted"
end

function M.statusTextCn(status): string
	local s = tostring(status or ""):lower()
	return STATUS_TEXT_CN[s] or (tostring(status or "") ~= "" and tostring(status) or "未知")
end

function M.mrStatusTextCn(status): string
	local s = tostring(status or ""):lower()
	return MR_STATUS_TEXT_CN_OVERRIDES[s] or STATUS_TEXT_CN[s] or (tostring(status or "") ~= "" and tostring(status) or "未知")
end

return M
