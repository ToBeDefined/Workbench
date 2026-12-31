--!nonstrict
-- Window-side bridge logic between Tern window half, plugin host half (cx.hosts:send) and Core RPCs.
-- Zero module requires and zero top-level side effects: pure helpers and injected dependencies.

local M = {}

function M.buildSummaryModel(tasks, gates, _selectedTaskId)
	local activeTasks = {}
	local totalActive = 0
	for _, t in tasks or {} do
		if type(t) == "table" and t.id ~= nil then
			local s = tostring(t.status or t.state or ""):lower()
			local isDone = s == "done" or s == "completed" or s == "cancelled"
			if not isDone then
				totalActive += 1
				if #activeTasks < 50 then
					table.insert(activeTasks, {
						id = tostring(t.id),
						title = tostring(t.title or t.goal or t.id):sub(1, 120),
						status = tostring(t.status or "open"),
					})
				end
			end
		end
	end

	local pendingGateCount = 0
	for _, g in gates or {} do
		if type(g) == "table" then
			local s = tostring(g.status or "open"):lower()
			if s == "open" or s == "pending" or s == "waiting" or s == "awaiting_approval" then
				pendingGateCount += 1
			end
		end
	end

	return {
		activeTasks = activeTasks,
		pendingGateCount = pendingGateCount,
		totalActive = totalActive,
	}
end

function M.statusbarModel(summary)
	local s = summary or {}
	local pending = tonumber(s.pendingGateCount) or 0
	local text = "WS " .. tostring(s.totalActive or 0) .. " active"
	if pending > 0 then
		text = text .. " · " .. tostring(pending) .. " gates"
	end
	return { text = text, pendingGateCount = pending }
end

local function isObj(v: any): boolean
	return type(v) == "table" or type(v) == "userdata"
end

-- Sends a message to this plugin's host half on the current host (`cx.hosts:send(nil, data, { timeout_ms })`).
-- Non-blocking: hooks async Awaitable `:next` or handles a synchronous mock return value.
function M.sendToHost(cx, data, onAnswer, timeoutMs)
	local cb = onAnswer
	if not isObj(cx) or not isObj(cx.hosts) or type(cx.hosts.send) ~= "function" then
		if cb then
			pcall(cb, nil, { message = "cx.hosts:send is unavailable in this context" })
		end
		return false
	end

	local ok, awaitable = pcall(function()
		return cx.hosts:send(nil, data, { timeout_ms = timeoutMs or 3000 })
	end)
	if not ok then
		if cb then
			pcall(cb, nil, { message = tostring(awaitable) })
		end
		return false
	end

	if isObj(awaitable) and type(awaitable.next) == "function" then
		local nextOk = pcall(function()
			awaitable:next(function(answer, err, _freshCx)
				if cb then
					pcall(cb, answer, err, _freshCx)
				end
			end)
		end)
		if not nextOk and cb then
			pcall(cb, nil, { message = "host message awaitable failed" })
		end
		return nextOk
	end

	if cb then
		pcall(cb, awaitable, nil)
	end
	return true
end

function M.requestCoreRpc(cx, method, params, onAnswer, timeoutMs)
	return M.sendToHost(
		cx,
		{ op = "workstation.core_rpc", method = tostring(method), params = type(params) == "table" and params or {} },
		onAnswer,
		timeoutMs
	)
end

-- Pure URL router for `workstation://task/<id>` and `workstation://mr/<id>`; unknown URLs return false.
function M.routeDecisionForUrl(url)
	if type(url) ~= "string" then
		return false
	end
	local taskId = string.match(url, "^workstation:///*task/([^/?#]+)")
	if taskId and taskId ~= "" then
		return { action = "open_task", taskId = taskId }
	end
	local mrId = string.match(url, "^workstation:///*mr/([^/?#]+)")
	if mrId and mrId ~= "" then
		return { action = "open_mr", mrId = mrId }
	end
	return false
end

function M.handleRouteLink(cx, link, deps)
	local url = isObj(link) and link.url or nil
	local decision = M.routeDecisionForUrl(url)
	if decision == false then
		-- Tern route.link passes through on nil return (never return false to Tern's route hook).
		return nil
	end

	if decision.action == "open_task" then
		if type(deps) == "table" and type(deps.openTask) == "function" then
			pcall(deps.openTask, cx, decision.taskId)
		end
		return { handled = true }
	end

	if decision.action == "open_mr" then
		if type(deps) == "table" and type(deps.openMr) == "function" then
			pcall(deps.openMr, cx, decision.mrId)
		end
		return { handled = true }
	end

	return nil
end

-- Handles window `annotation` events (`{act='click', id=<noteId>}`) and forwards findingId to Core via host.
function M.handleAnnotationEvent(cx, ev, deps)
	if type(ev) ~= "table" or ev.act ~= "click" then
		return nil
	end
	local d = deps or {}
	local decoded = nil
	if type(d.decodeAnnotationClick) == "function" then
		decoded = d.decodeAnnotationClick(ev)
	end
	if type(decoded) ~= "table" or type(decoded.findingId) ~= "string" or decoded.findingId == "" then
		return nil
	end

	local coreMessage = {
		op = "workstation.finding_action",
		action = decoded.action or "openFinding",
		findingId = decoded.findingId,
		pane = ev.pane,
		path = ev.path or decoded.path,
	}

	if type(d.sendCoreMessage) == "function" then
		pcall(d.sendCoreMessage, cx, coreMessage)
	else
		M.sendToHost(cx, coreMessage, d.onCoreAnswer, 3000)
	end
	return true
end

function M.applyFindingsToPane(cx, paneTarget, findings, repoRoot, currentSource, deps)
	local d = deps or {}
	if type(d.toAnnotations) ~= "function" then
		return false
	end
	local okBuild, spec = pcall(d.toAnnotations, findings, repoRoot, currentSource)
	if not okBuild or type(spec) ~= "table" then
		return false
	end
	if not isObj(cx) or not isObj(cx.git) or type(cx.git.annotate) ~= "function" then
		return false
	end
	local target = paneTarget
	if target == nil then
		target = "@focused"
	end
	local okCall, res = pcall(function()
		return cx.git:annotate(target, spec)
	end)
	if not okCall then
		return false
	end
	return res ~= false
end

-- Called when Core/host signals `review_findings_changed` (or on Tern `review_changed`/`git_changed` triggers).
function M.onReviewFindingsChanged(cx, findings, paneTarget, repoRoot, currentSource, deps)
	local ok, _applied = pcall(M.applyFindingsToPane, cx, paneTarget, findings, repoRoot, currentSource, deps)
	return ok
end

return M
