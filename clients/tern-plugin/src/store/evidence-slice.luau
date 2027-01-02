--!nonstrict
-- Evidence & mobile verification store slice.
-- Aggregates mobile.runs + mobile.devices into platform checks, failures, and artifact items.

local M = {}

function M.buildEvidenceFromMobile(runs, devices)
	local ios = { status = "unverified", checks = {} }
	local android = { status = "unverified", checks = {} }
	local failures = {}
	local evidence = {}

	local iosHasRun = false
	local androidHasRun = false

	for i, run in runs or {} do
		if type(run) == "table" then
			local plat = tostring(run.platform or ""):lower()
			local runId = tostring(run.id or ("run-" .. tostring(i)))
			local status = tostring(run.status or (run.passed == true and "passed" or "failed"))
			local summary = tostring(run.summary or "")
			local platLabel = if plat == "ios" then "iOS" elseif plat == "android" then "Android" else tostring(run.platform or "Mobile")
			local steps = type(run.steps) == "table" and run.steps or {}

			local targetPlat = nil
			if plat == "ios" and not iosHasRun then
				iosHasRun = true
				targetPlat = ios
			elseif plat == "android" and not androidHasRun then
				androidHasRun = true
				targetPlat = android
			end
			if targetPlat ~= nil then
				targetPlat.status = status
				if summary ~= "" then
					targetPlat.summary = summary
				end
				if #steps > 0 then
					for sIdx, step in steps do
						if type(step) == "table" then
							table.insert(targetPlat.checks, {
								name = tostring(step.label or step.action or ("step-" .. tostring(sIdx))),
								status = tostring(step.status or "unknown"),
							})
						end
					end
				else
					table.insert(targetPlat.checks, {
						name = tostring(run.deviceId or platLabel),
						status = status,
					})
				end
			end

			local failedStatus = status:lower()
			if run.passed == false or failedStatus == "failed" or failedStatus == "error" or failedStatus == "infra_busy" then
				local failText = if summary ~= "" then ("[" .. platLabel .. "] " .. summary) else ("[" .. platLabel .. "] 验证失败（" .. status .. "）")
				table.insert(failures, { summary = failText, runId = runId, platform = plat })
			end
			for _, step in steps do
				if type(step) == "table" and tostring(step.status or ""):lower() == "failed" then
					local detail = tostring(step.detail or "")
					local label = tostring(step.label or step.action or "步骤")
					local msg = "[" .. platLabel .. "] " .. label .. (detail ~= "" and ("：" .. detail) or " 失败")
					table.insert(failures, { summary = msg, runId = runId, platform = plat })
				end
			end

			local seenShots = {}
			local shotIdx = 0
			local function addShot(shotPath, stepLabel)
				if type(shotPath) ~= "string" or shotPath == "" or seenShots[shotPath] then
					return
				end
				seenShots[shotPath] = true
				shotIdx += 1
				table.insert(evidence, {
					id = runId .. "-shot-" .. tostring(shotIdx),
					artifactId = shotPath,
					path = shotPath,
					kind = "screenshot",
					label = "[" .. platLabel .. "] " .. (stepLabel ~= nil and stepLabel ~= "" and stepLabel or ("截图 #" .. tostring(shotIdx))),
					status = status,
					summary = shotPath,
					runId = runId,
					taskId = run.taskId,
				})
			end

			if type(run.screenshots) == "table" then
				for _, sp in run.screenshots do
					addShot(sp, nil)
				end
			end
			for _, step in steps do
				if type(step) == "table" and type(step.screenshotPath) == "string" and step.screenshotPath ~= "" then
					addShot(step.screenshotPath, tostring(step.label or step.action or ""))
				end
			end

			table.insert(evidence, {
				id = runId,
				artifactId = runId,
				kind = "mobile_run",
				label = "[" .. platLabel .. "] " .. tostring(run.deviceId or "验证运行"),
				status = status,
				summary = summary ~= "" and summary or ("共 " .. tostring(#steps) .. " 个步骤"),
				runId = runId,
				taskId = run.taskId,
			})
		end
	end

	for _, dev in devices or {} do
		if type(dev) == "table" then
			local plat = tostring(dev.platform or ""):lower()
			local devName = tostring(dev.name or dev.id or "device")
			local devState = tostring(dev.state or "unknown")
			if plat == "ios" and not iosHasRun then
				table.insert(ios.checks, { name = devName, status = devState })
			elseif plat == "android" and not androidHasRun then
				table.insert(android.checks, { name = devName, status = devState })
			end
		end
	end

	return { ios = ios, android = android }, failures, evidence
end

function M.create(ctx)
	local store = ctx.store
	local slice = {}

	local evidenceFetchAtByPane: { [any]: number } = {}
	local cachedMobileRuns = nil
	local cachedMobileDevices = nil

	local function resolvePaneKey(state, inst): any
		local targetInst = inst or (type(store.byState) == "table" and store.byState[state] or nil)
		if type(targetInst) == "table" and targetInst.key ~= nil then
			return targetInst.key
		end
		if state ~= nil then
			return state
		end
		return "__default__"
	end

	function slice.clearInstance(inst)
		if type(inst) ~= "table" then
			return
		end
		if inst.key ~= nil then
			evidenceFetchAtByPane[inst.key] = nil
		end
		if inst.state ~= nil then
			evidenceFetchAtByPane[inst.state] = nil
		end
	end

	local function applyMobileEvidenceToInstances(state)
		local mobileObj, failures, evidence = M.buildEvidenceFromMobile(cachedMobileRuns, cachedMobileDevices)
		state.mobile = mobileObj
		state.failures = failures
		state.evidence = evidence
		for _, target in store.instances do
			if not target.closed then
				target.state.mobile = mobileObj
				target.state.failures = failures
				target.state.evidence = evidence
				ctx.scheduleRender(target)
			end
		end
	end

	function slice.refreshEvidenceData(state, inst, force)
		local paneKey = resolvePaneKey(state, inst)
		local now = ctx.nowFn()
		local lastEvidenceFetchAt = evidenceFetchAtByPane[paneKey] or -100000
		if not force and now - lastEvidenceFetchAt < 1000 then
			return
		end
		evidenceFetchAtByPane[paneKey] = now

		ctx.bridgeRequest("mobile.runs", { limit = 20 }, function(res, err)
			if err ~= nil then
				state.lastError = "获取验证运行记录失败：" .. tostring(type(err) == "table" and (err.message or err.code) or err)
				ctx.scheduleStateRender(state, inst)
				return
			end
			if type(res) == "table" and type(res.runs) == "table" then
				cachedMobileRuns = res.runs
				state.lastError = nil
				applyMobileEvidenceToInstances(state)
			end
		end)

		ctx.bridgeRequest("mobile.devices", {}, function(res, _err)
			if type(res) == "table" and type(res.devices) == "table" then
				cachedMobileDevices = res.devices
				applyMobileEvidenceToInstances(state)
			end
		end)
	end

	function slice.handleIntent(state, inst, intent): boolean
		if intent.kind == "refresh_evidence" then
			slice.refreshEvidenceData(state, inst, true)
			return true
		end

		if intent.kind == "open_evidence_report" then
			local evId = tostring(intent.evidenceId or "")
			local found = nil
			for _, item in state.evidence or {} do
				if type(item) == "table" and tostring(item.id or item.artifactId or "") == evId then
					found = item
					break
				end
			end
			local path = type(found) == "table" and (found.reportPath or found.path or found.artifactPath or found.filePath) or nil
			local isPng = type(path) == "string" and string.match(path:lower(), "%.png$") ~= nil
			if isPng then
				ctx.bridgeRequest("mobile.artifact", { path = path }, function(res, err)
					if err ~= nil then
						local errMsg = tostring(type(err) == "table" and (err.message or err.code) or err)
						state.lastError = "读取截图产物失败：" .. errMsg
						ctx.safeToast(inst, "error", "无法打开截图产物", errMsg)
						ctx.scheduleStateRender(state, inst)
						return
					end
					local resolvedPath = tostring(type(res) == "table" and type(res.path) == "string" and res.path or path or "")
					local cxNow = inst.cx
					if cxNow ~= nil and type(cxNow.open) == "function" and string.sub(resolvedPath, 1, 1) == "/" and string.find(resolvedPath, "[%z\r\n]") == nil then
						pcall(function()
							cxNow:open(resolvedPath, "tab")
						end)
					end
					local sizeNote = type(res) == "table" and type(res.bytes) == "number" and (" (" .. tostring(res.bytes) .. " bytes)") or ""
					ctx.safeToast(inst, "info", "已打开截图产物", tostring(found.label or evId) .. sizeNote)
				end)
				return true
			end
			if type(path) == "string" and string.sub(path, 1, 1) == "/" and string.find(path, "[%z\r\n]") == nil then
				local cxNow = inst.cx
				if cxNow ~= nil and type(cxNow.open) == "function" then
					pcall(function()
						cxNow:open(path, "tab")
					end)
					ctx.safeToast(inst, "info", "已打开验证报告", tostring(found.label or evId))
					return true
				end
			end
			local msg = type(found) == "table" and tostring(found.summary or found.label or found.status or "已生成报告") or ("未找到证据记录 " .. evId)
			ctx.safeToast(inst, "info", "验证证据", msg)
			return true
		end

		return false
	end

	return slice
end

return M
