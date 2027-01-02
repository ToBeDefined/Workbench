--!nonstrict
-- Automated Luau DOM accessibility test suite for Tern Workstation plugin.
-- Renders the shell (ui.luau), all 8 tab views, sidebar mount, and Omni modal (omni.luau)
-- through fakeUi.createFakeUi() and asserts WCAG 2.2 Level A / AA structural invariants.

local shared = require("../views/shared")
local fakeUi = require("./helpers/fake-ui")
local shellUi = require("../ui")
local omniUi = require("../omni")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("A11Y_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("A11Y_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

local INTERACTIVE_TAGS = {
	button = true,
	input = true,
	textarea = true,
	select = true,
	a = true,
}

local HEADING_LEVEL = {
	h1 = 1,
	h2 = 2,
	h3 = 3,
	h4 = 4,
	h5 = 5,
	h6 = 6,
}

local function activeNodes(fake)
	local out = {}
	for _, k in ipairs(fake.order) do
		local n = fake.nodes[k]
		if n ~= nil and not n.removed then
			table.insert(out, n)
		end
	end
	return out
end

local function assertNoClickableDivButtons(fake, scope)
	for _, n in ipairs(activeNodes(fake)) do
		if n.tag == "div" and n.attrs["role"] == "button" then
			error("A11Y [" .. scope .. "] found div[role=button]: " .. n.key, 2)
		end
		if n.tag == "div" and n.binds["click"] then
			error("A11Y [" .. scope .. "] found clickable div without native button: " .. n.key, 2)
		end
	end
end

local function assertNoNestedInteractiveInButtons(fake, scope)
	for _, n in ipairs(activeNodes(fake)) do
		if INTERACTIVE_TAGS[n.tag] then
			local cur = n.parent
			local guard = 0
			while cur ~= nil and cur ~= "" and guard < 64 do
				local p = fake.nodes[cur]
				if p == nil or p.removed then
					break
				end
				if p.tag == "button" then
					error("A11Y [" .. scope .. "] interactive <" .. n.tag .. "> (" .. n.key .. ") nested inside <button> (" .. p.key .. ")", 2)
				end
				cur = p.parent
				guard += 1
			end
		end
	end
end

local function assertAllFormControlsLabeled(fake, scope)
	local labelFor = {}
	for _, n in ipairs(activeNodes(fake)) do
		if n.tag == "label" then
			local target = n.attrs["for"]
			if target ~= nil and target ~= "" and n.text ~= nil and n.text ~= "" then
				labelFor[target] = n.text
			end
		end
	end

	local controlCount = 0
	for _, n in ipairs(activeNodes(fake)) do
		if n.tag == "input" or n.tag == "textarea" then
			controlCount += 1
			local ariaLabel = n.attrs["aria-label"]
			local id = n.attrs["id"]
			local hasAriaLabel = ariaLabel ~= nil and ariaLabel ~= ""
			local hasLabelFor = id ~= nil and id ~= "" and labelFor[id] ~= nil
			if not (hasAriaLabel or hasLabelFor) then
				error("A11Y [" .. scope .. "] unlabeled form control <" .. n.tag .. "> key=" .. n.key, 2)
			end
		end
	end
	return controlCount
end

local function assertOrderedHeadings(fake, scope, requireH1)
	local prevLevel = 0
	local h1Count = 0
	for _, n in ipairs(activeNodes(fake)) do
		local lvl = HEADING_LEVEL[n.tag]
		if lvl ~= nil then
			if lvl == 1 then
				h1Count += 1
			end
			if prevLevel == 0 then
				if requireH1 and lvl ~= 1 then
					error("A11Y [" .. scope .. "] first heading must be h1, got " .. n.tag .. " (" .. n.key .. ")", 2)
				end
			elseif lvl > prevLevel + 1 then
				error("A11Y [" .. scope .. "] skipped heading level from h" .. tostring(prevLevel) .. " to h" .. tostring(lvl) .. " (" .. n.key .. ")", 2)
			end
			prevLevel = lvl
		end
	end
	if requireH1 then
		eq(h1Count, 1, scope .. " has exactly one h1")
	end
end

local function assertNoPersonalPaths(fake, scope)
	for _, n in ipairs(activeNodes(fake)) do
		local txt = tostring(n.text or "")
		if string.find(txt, "/Users/", 1, true) ~= nil or string.find(txt, "FutuClient", 1, true) ~= nil then
			error("COPY_HYGIENE [" .. scope .. "] node " .. n.key .. " text contains personal path or private repo: " .. txt, 2)
		end
		for attrName, attrVal in pairs(n.attrs) do
			local v = tostring(attrVal or "")
			if string.find(v, "/Users/", 1, true) ~= nil or string.find(v, "FutuClient", 1, true) ~= nil then
				error("COPY_HYGIENE [" .. scope .. "] node " .. n.key .. " attr[" .. attrName .. "] contains personal path or private repo: " .. v, 2)
			end
		end
	end
end

local function assertLabeledGroup(fake, labelKey, groupKey, scope)
	local lbl = fake.nodes[labelKey]
	local grp = fake.nodes[groupKey]
	truthy(lbl ~= nil and not lbl.removed, scope .. " label exists: " .. labelKey)
	truthy(grp ~= nil and not grp.removed, scope .. " group exists: " .. groupKey)
	eq(lbl.attrs["id"], labelKey, scope .. " " .. labelKey .. " id matches key")
	eq(grp.attrs["role"], "group", scope .. " " .. groupKey .. " has role=group")
	eq(grp.attrs["aria-labelledby"], labelKey, scope .. " " .. groupKey .. " aria-labelledby=" .. labelKey)
end

local function makeRichModel(overrides)
	local m = {
		mountKind = "block",
		activeTab = "overview",
		selectedTab = "overview",
		selectedTaskId = "t1",
		selectedGateId = "g1",
		offline = false,
		bridgeConnected = true,
		filter = "",
		tasks = {
			{ id = "t1", title = "Fix keyboard navigation", status = "running", objective = "Replace div rows with buttons" },
			{ id = "t2", title = "Audit form controls", status = "waiting_gate", objective = "Associate all labels" },
			{ id = "t3", title = "Verify focus rings", status = "done", objective = "Add focus-visible rules" },
		},
		gates = {
			{ id = "g1", taskId = "t2", status = "open", title = "Approve push", summary = "Push accessibility fix", riskClass = "A2" },
		},
		evidence = {
			{ id = "e1", kind = "test_report", label = "A11y Spec", status = "passed", summary = "All checks passed" },
		},
		failures = {},
		plan = {
			{ id = "p1", title = "Add shared ARIA helpers", status = "done" },
		},
		timeline = {},
		cost = { usd = 0.42, tokens = 12000 },
		mobile = {
			ios = { status = "passed", checks = { build = "passed" } },
			android = { status = "passed", checks = { build = "passed" } },
		},
		launchForm = {
			goal = "Add accessible controls",
			cwd = "/tmp/repo",
			driverKind = "omp-rpc",
			verifyText = "luau tests/a11y_spec.luau",
			mode = "autonomy",
			isolationMode = "worktree",
			autonomyProfile = "A2",
		},
		launchBusy = false,
		lastError = "",
		steerMode = "auto",
		steerDraft = "",
		steerNotice = "Queued steer message",
		taskActivity = { events = { { id = "a1", text = "Started" } } },
		attentionItems = {
			{ id = "att1", kind = "gate", severity = "high", title = "Approve push", gateId = "g1", taskId = "t2" },
		},
		missionLedger = {
			hypotheses = { { id = "h1", statement = "Native buttons fix keyboard activation", status = "supported" } },
			decisions = { { title = "Use native buttons", rationale = "WCAG 2.1.1" } },
			workUnits = { { id = "w1", title = "UI refactor", status = "running" } },
			verifications = { { verification = { status = "passed", treeHash = "1234567890abcdef" } } },
			bindings = { { threadId = "th1" } },
			steerQueue = { queuedCount = 1, turnInFlight = true },
		},
		resourcesData = {
			poolSlots = { { id = "slot-1", state = "leased", path = "/tmp/slot-1" } },
			devices = { { name = "iPhone 16", platform = "ios" } },
		},
		mrs = {
			{ iid = 7, title = "Accessibility overhaul" },
			{ iid = 8, title = "Follow-up polish" },
		},
		files = {
			{ newPath = "ui.luau", status = "modified", nativeToken = "tok-ui" },
			{ newPath = "omni.luau", status = "modified", nativeToken = "tok-omni" },
		},
		selectedMrIid = 7,
		selectedDiffFile = "ui.luau",
		ciExpanded = true,
		ciJobs = {
			{ id = 1, name = "luau-a11y", status = "success" },
		},
		findings = {
			{ findingId = "F-1", severity = "high", title = "Missing label", path = "omni.luau", line = 53 },
		},
		discussions = {
			{ id = "D-1", body = "Looks good", line = 10, path = "ui.luau" },
		},
	}
	if type(overrides) == "table" then
		for k, v in pairs(overrides) do
			m[k] = v
		end
	end
	return m
end

-- 1. Render full shell across all 8 tabs and verify universal invariants + tab-specific semantics.
local ALL_TABS = { "attention", "overview", "launch", "detail", "pool", "gates", "evidence", "mr" }
local totalFormControlsSeen = {}

for _, tab in ipairs(ALL_TABS) do
	local fake = fakeUi.createFakeUi()
	local model = makeRichModel({
		activeTab = tab,
		selectedTab = tab,
		offline = (tab == "overview" or tab == "detail" or tab == "gates" or tab == "attention"),
		lastError = (tab == "launch") and "Goal cannot be empty" or "",
	})
	shellUi.mount(fake.ui, model)

	-- Universal checks on every tab
	assertNoClickableDivButtons(fake, "shell:" .. tab)
	assertNoNestedInteractiveInButtons(fake, "shell:" .. tab)
	assertAllFormControlsLabeled(fake, "shell:" .. tab)
	assertOrderedHeadings(fake, "shell:" .. tab, true)
	assertNoPersonalPaths(fake, "shell:" .. tab)

	-- Shell brand h1 and nav landmark + aria-current="page"
	eq(fake.nodes["workstation-brand-title"].tag, "h1", "shell:" .. tab .. " workstation-brand-title is h1")
	eq(fake.nodes["workstation-rail"].tag, "nav", "shell:" .. tab .. " workstation-rail is nav")
	truthy(fake.nodes["workstation-rail"].attrs["aria-label"] ~= nil and fake.nodes["workstation-rail"].attrs["aria-label"] ~= "", "shell:" .. tab .. " workstation-rail has aria-label")
	for _, otherTab in ipairs(ALL_TABS) do
		local navNode = fake.nodes["tab-" .. otherTab]
		truthy(navNode ~= nil, "shell:" .. tab .. " nav item exists: " .. otherTab)
		if otherTab == tab then
			eq(navNode.attrs["aria-current"], "page", "shell:" .. tab .. " active tab has aria-current=page")
		else
			eq(navNode.attrs["aria-current"], nil, "shell:" .. tab .. " inactive tab " .. otherTab .. " omits aria-current")
		end
	end

	-- Track form controls seen
	for _, n in ipairs(activeNodes(fake)) do
		if n.tag == "input" or n.tag == "textarea" then
			totalFormControlsSeen[n.key] = true
		end
	end

	-- Tab-specific checks
	if tab == "overview" then
		eq(fake.nodes["ov-offline"].attrs["role"], "status", "ov-offline has role=status")
		local row1 = fake.nodes["task-row-t1"]
		local row2 = fake.nodes["task-row-t2"]
		eq(row1.tag, "button", "task-row-t1 is native button")
		eq(row1.attrs["type"], "button", "task-row-t1 type=button")
		eq(row1.attrs["role"], nil, "task-row-t1 omits redundant role=button")
		eq(row1.attrs["tabindex"], nil, "task-row-t1 omits redundant tabindex")
		eq(row1.attrs["aria-pressed"], "true", "selected task-row-t1 has aria-pressed=true")
		eq(row1.binds.click, true, "task-row-t1 binds click")
		eq(row2.attrs["aria-pressed"], "false", "unselected task-row-t2 has aria-pressed=false")
		eq(fake.nodes["task-acts-t1"].parent, "task-shell-t1", "task-acts-t1 stays sibling of task-row-t1 inside task-shell-t1")
	elseif tab == "launch" then
		eq(fake.nodes["ln-cwd-label"].tag, "label", "ln-cwd-label is label")
		eq(fake.nodes["ln-cwd-label"].attrs["for"], "launch-cwd", "ln-cwd-label for=launch-cwd")
		eq(fake.nodes["launch-cwd"].attrs["id"], "launch-cwd", "launch-cwd id=launch-cwd")
		eq(fake.nodes["ln-driver-label"].attrs["for"], "launch-driver", "ln-driver-label for=launch-driver")
		eq(fake.nodes["launch-driver"].attrs["id"], "launch-driver", "launch-driver id=launch-driver")
		eq(fake.nodes["ln-verify-label"].attrs["for"], "launch-verify", "ln-verify-label for=launch-verify")
		eq(fake.nodes["launch-verify"].attrs["id"], "launch-verify", "launch-verify id=launch-verify")
		eq(fake.nodes["launch-mode:autonomy"].attrs["aria-pressed"], "true", "launch-mode:autonomy aria-pressed=true")
		eq(fake.nodes["launch-mode:workflow"].attrs["aria-pressed"], "false", "launch-mode:workflow aria-pressed=false")
		eq(fake.nodes["launch-iso:worktree"].attrs["aria-pressed"], "true", "launch-iso:worktree aria-pressed=true")
		eq(fake.nodes["launch-iso:auto"].attrs["aria-pressed"], "false", "launch-iso:auto aria-pressed=false")
		eq(fake.nodes["launch-auto:A2"].attrs["aria-pressed"], "true", "launch-auto:A2 aria-pressed=true")
		eq(fake.nodes["launch-auto:A4"].attrs["aria-pressed"], "false", "launch-auto:A4 aria-pressed=false")
		eq(fake.nodes["ln-error"].attrs["role"], "alert", "ln-error has role=alert")
		assertLabeledGroup(fake, "ln-c-mode-label", "ln-c-mode-row", "launch:mode")
		assertLabeledGroup(fake, "ln-c-iso-label", "ln-c-iso-row", "launch:iso")
		assertLabeledGroup(fake, "ln-c-auto-label", "ln-c-auto-row", "launch:auto")
		assertLabeledGroup(fake, "ln-c-driver-label", "ln-c-driver-row", "launch:driver")
		truthy(string.find(fake.nodes["launch-cwd"].attrs["placeholder"] or "", "/path/to/repo", 1, true) ~= nil, "launch-cwd uses generic /path/to/repo placeholder")
		eq(fake.nodes["launch-submit"].attrs["disabled"], nil, "idle launch-submit omits disabled")
		eq(fake.nodes["launch-submit"].attrs["aria-disabled"], nil, "idle launch-submit omits aria-disabled")

		-- Update to busy and verify disabled + aria-disabled
		shellUi.update(fake.ui, makeRichModel({ activeTab = "launch", launchBusy = true }))
		eq(fake.nodes["launch-submit"].attrs["disabled"], "true", "busy launch-submit sets disabled=true")
		eq(fake.nodes["launch-submit"].attrs["aria-disabled"], "true", "busy launch-submit sets aria-disabled=true")
		-- Return to idle and verify unset
		shellUi.update(fake.ui, makeRichModel({ activeTab = "launch", launchBusy = false }))
		eq(fake.nodes["launch-submit"].attrs["disabled"], nil, "re-enabled launch-submit unsets disabled")
		eq(fake.nodes["launch-submit"].attrs["aria-disabled"], nil, "re-enabled launch-submit unsets aria-disabled")
	elseif tab == "detail" then
		eq(fake.nodes["dt-offline"].attrs["role"], "status", "dt-offline has role=status")
		eq(fake.nodes["dt-offline"].attrs["aria-live"], "polite", "dt-offline has aria-live=polite")
		eq(fake.nodes["dt-steer-notice"].attrs["role"], "status", "dt-steer-notice has role=status")
		eq(fake.nodes["dt-steer-notice"].attrs["aria-live"], "polite", "dt-steer-notice has aria-live=polite")
		eq(fake.nodes["steer-mode:auto"].attrs["aria-pressed"], "true", "steer-mode:auto aria-pressed=true")
		eq(fake.nodes["steer-mode:steer"].attrs["aria-pressed"], "false", "steer-mode:steer aria-pressed=false")
		eq(fake.nodes["steer-mode:interrupt"].attrs["aria-pressed"], "false", "steer-mode:interrupt aria-pressed=false")
		truthy(fake.nodes["steer-text"].attrs["aria-label"] ~= nil and fake.nodes["steer-text"].attrs["aria-label"] ~= "", "steer-text has aria-label")

		-- Stage spine: running task (t1 -> stage 6 "write")
		eq(fake.nodes["dt-stage-write"].attrs["aria-current"], "step", "running task sets aria-current=step on active stage")
		eq(fake.nodes["dt-stage-intake"].attrs["aria-current"], nil, "running task omits aria-current on completed stage")
		eq(fake.nodes["dt-stage-verify"].attrs["aria-current"], nil, "running task omits aria-current on pending stage")
		eq(fake.nodes["dt-stage-intake-glyph"].attrs["aria-hidden"], "true", "done stage glyph is aria-hidden")
		eq(fake.nodes["dt-stage-intake-glyph"].text, "✓", "done stage glyph is ✓")
		eq(fake.nodes["dt-stage-intake-status"].classes, "workstation-sr-only", "done stage status uses workstation-sr-only")
		eq(fake.nodes["dt-stage-intake-status"].text, "已完成", "done stage sr-only text")
		eq(fake.nodes["dt-stage-write-glyph"].attrs["aria-hidden"], "true", "active stage glyph is aria-hidden")
		eq(fake.nodes["dt-stage-write-glyph"].text, "•", "active stage glyph is •")
		eq(fake.nodes["dt-stage-write-status"].text, "进行中", "active stage sr-only text")
		eq(fake.nodes["dt-stage-verify-status"].text, "未开始", "pending stage sr-only text")

		-- Stage spine: waiting_gate task (t2)
		shellUi.update(fake.ui, makeRichModel({ activeTab = "detail", selectedTaskId = "t2" }))
		eq(fake.nodes["dt-stage-write"].attrs["aria-current"], "step", "waiting_gate sets aria-current=step on active stage")
		eq(fake.nodes["dt-stage-write-glyph"].text, "!", "waiting_gate stage glyph is !")
		eq(fake.nodes["dt-stage-write-status"].text, "等待确认", "waiting_gate stage sr-only text")

		-- Stage spine: failed task
		shellUi.update(fake.ui, makeRichModel({
			activeTab = "detail",
			selectedTaskId = "t-fail",
			selectedTask = { id = "t-fail", title = "Failed build", status = "failed" },
		}))
		eq(fake.nodes["dt-stage-write"].attrs["aria-current"], "step", "failed sets aria-current=step on failed stage")
		truthy(string.find(fake.nodes["dt-stage-write"].classes, "is-bad", 1, true) ~= nil, "failed stage has is-bad class")
		eq(fake.nodes["dt-stage-write-glyph"].text, "×", "failed stage glyph is ×")
		eq(fake.nodes["dt-stage-write-status"].text, "失败", "failed stage sr-only text")

		-- Stage spine: done task (t3) clears stale aria-current on all stages
		shellUi.update(fake.ui, makeRichModel({ activeTab = "detail", selectedTaskId = "t3" }))
		eq(fake.nodes["dt-stage-write"].attrs["aria-current"], nil, "done task clears stale aria-current on write stage")
		eq(fake.nodes["dt-stage-deliver"].attrs["aria-current"], nil, "done task omits aria-current on deliver stage")
		eq(fake.nodes["dt-stage-deliver-glyph"].text, "✓", "done task deliver glyph is ✓")
		eq(fake.nodes["dt-stage-deliver-status"].text, "已完成", "done task deliver sr-only text")
	elseif tab == "gates" then
		eq(fake.nodes["gt-offline"].attrs["role"], "status", "gt-offline has role=status")
		eq(fake.nodes["gt-offline"].attrs["aria-live"], "polite", "gt-offline has aria-live=polite")
		shellUi.update(fake.ui, makeRichModel({
			activeTab = "gates",
			offline = false,
			pendingGateIds = { g1 = "approve" },
		}))
		local pendingBanner = fake.nodes["gate-pending-g1"]
		truthy(pendingBanner ~= nil and not pendingBanner.removed, "gate-pending-g1 rendered")
		eq(pendingBanner.attrs["role"], "status", "gate-pending-g1 has role=status")
		eq(pendingBanner.attrs["aria-live"], "polite", "gate-pending-g1 has aria-live=polite")
	elseif tab == "attention" then
		eq(fake.nodes["att-offline"].attrs["role"], "status", "att-offline has role=status")
	elseif tab == "mr" then
		eq(fake.nodes["mr-list-title"].tag, "h2", "mr-list-title is h2")
		eq(fake.nodes["mr-files-title"].tag, "h2", "mr-files-title is h2")
		eq(fake.nodes["mr-findings-title"].tag, "h2", "mr-findings-title is h2")
		eq(fake.nodes["mr-discussions-title"].tag, "h2", "mr-discussions-title is h2")
		eq(fake.nodes["mr-row:7"].attrs["aria-pressed"], "true", "selected mr-row:7 aria-pressed=true")
		eq(fake.nodes["mr-row:8"].attrs["aria-pressed"], "false", "unselected mr-row:8 aria-pressed=false")
		eq(fake.nodes["mr-file:1:ui.luau"].attrs["aria-pressed"], "true", "selected mr-file aria-pressed=true")
		eq(fake.nodes["mr-file:2:omni.luau"].attrs["aria-pressed"], "false", "unselected mr-file aria-pressed=false")
		eq(fake.nodes["mr-ci-toggle"].attrs["aria-expanded"], "true", "expanded mr-ci-toggle aria-expanded=true")
		eq(fake.nodes["mr-ci-toggle"].attrs["data-expanded"], "true", "expanded mr-ci-toggle data-expanded=true")

		shellUi.update(fake.ui, makeRichModel({ activeTab = "mr", ciExpanded = false }))
		eq(fake.nodes["mr-ci-toggle"].attrs["aria-expanded"], "false", "collapsed mr-ci-toggle aria-expanded=false")
		eq(fake.nodes["mr-ci-toggle"].attrs["data-expanded"], "false", "collapsed mr-ci-toggle data-expanded=false")
	end
end

-- 2. Render sidebar mount and verify native button rows.
do
	local fakeSb = fakeUi.createFakeUi()
	shellUi.mount(fakeSb.ui, makeRichModel({ mountKind = "sidebar" }))
	assertNoClickableDivButtons(fakeSb, "sidebar")
	assertNoNestedInteractiveInButtons(fakeSb, "sidebar")
	local sbRow = fakeSb.nodes["sb-task-t1"]
	truthy(sbRow ~= nil, "sb-task-t1 rendered")
	eq(sbRow.tag, "button", "sb-task-t1 is native button")
	eq(sbRow.attrs["type"], "button", "sb-task-t1 type=button")
	eq(sbRow.attrs["role"], nil, "sb-task-t1 omits redundant role=button")
	eq(sbRow.attrs["tabindex"], nil, "sb-task-t1 omits redundant tabindex")
	eq(sbRow.binds.click, true, "sb-task-t1 binds click")
end

-- 3. Render Omni modal in idle, error, and busy states.
do
	local fakeOmni = fakeUi.createFakeUi()
	local omniModel = {
		goal = "Fix crash in parser",
		cwd = "/tmp/repo",
		mode = "autonomy",
		isolationMode = "worktree",
		autonomyProfile = "A2",
		busy = false,
		error = "Please provide acceptance criteria",
		chips = {
			{ label = "ui.luau:L10-L20", detail = "code" },
			"README.md",
		},
	}
	omniUi.mount(fakeOmni.ui, omniModel)

	assertNoClickableDivButtons(fakeOmni, "omni")
	assertNoNestedInteractiveInButtons(fakeOmni, "omni")
	assertAllFormControlsLabeled(fakeOmni, "omni")
	assertOrderedHeadings(fakeOmni, "omni", true)
	assertNoPersonalPaths(fakeOmni, "omni")

	-- Dialog semantics & plain-language header copy
	local root = fakeOmni.nodes["workstation-omni-root"]
	eq(root.attrs["role"], "dialog", "workstation-omni-root role=dialog")
	eq(root.attrs["aria-modal"], "true", "workstation-omni-root aria-modal=true")
	eq(root.attrs["aria-labelledby"], "omni-title", "workstation-omni-root aria-labelledby=omni-title")
	eq(fakeOmni.nodes["omni-title"].tag, "h1", "omni-title is h1")
	eq(fakeOmni.nodes["omni-title"].attrs["id"], "omni-title", "omni-title id=omni-title")
	eq(string.find(fakeOmni.nodes["omni-title"].text or "", "Super-agent", 1, true), nil, "omni-title omits Super-agent jargon")
	eq(string.find(fakeOmni.nodes["omni-conn"].text or "", "Core", 1, true), nil, "omni-conn omits Core jargon")

	-- Chip remove aria-labels
	local rm1 = fakeOmni.nodes["omni-chip-remove:1"]
	local rm2 = fakeOmni.nodes["omni-chip-remove:2"]
	truthy(string.find(rm1.attrs["aria-label"] or "", "ui.luau:L10-L20", 1, true) ~= nil, "omni-chip-remove:1 aria-label includes chip label")
	truthy(string.find(rm2.attrs["aria-label"] or "", "README.md", 1, true) ~= nil, "omni-chip-remove:2 aria-label includes chip label")

	-- Programmatic form labels
	truthy(fakeOmni.nodes["omni-goal"].attrs["aria-label"] ~= nil and fakeOmni.nodes["omni-goal"].attrs["aria-label"] ~= "", "omni-goal has aria-label")
	eq(fakeOmni.nodes["omni-cwd-label"].tag, "label", "omni-cwd-label is label")
	eq(fakeOmni.nodes["omni-cwd-label"].attrs["for"], "omni-goal-cwd", "omni-cwd-label for=omni-goal-cwd")
	eq(fakeOmni.nodes["omni-goal-cwd"].attrs["id"], "omni-goal-cwd", "omni-goal-cwd id=omni-goal-cwd")
	totalFormControlsSeen["omni-goal"] = true
	totalFormControlsSeen["omni-goal-cwd"] = true

	-- Toggle pills, labeled groups, hints, vs cancel button
	assertLabeledGroup(fakeOmni, "omni-mode-label", "omni-modes", "omni:mode")
	assertLabeledGroup(fakeOmni, "omni-iso-label", "omni-iso-row", "omni:iso")
	assertLabeledGroup(fakeOmni, "omni-auto-label", "omni-auto-row", "omni:auto")
	eq(fakeOmni.nodes["omni-iso:worktree"].parent, "omni-iso-row", "omni-iso pills live in omni-iso-row")
	eq(fakeOmni.nodes["omni-auto:A2"].parent, "omni-auto-row", "omni-auto pills live in separate omni-auto-row")
	eq(fakeOmni.nodes["omni-mode-hint"].text, shared.contract.modeHint("autonomy"), "omni-mode-hint matches shared contract")
	eq(fakeOmni.nodes["omni-iso-hint"].text, shared.contract.isoDesc("worktree"), "omni-iso-hint matches shared contract")
	eq(fakeOmni.nodes["omni-auto-hint"].text, shared.contract.autoDesc("A2"), "omni-auto-hint matches shared contract")
	eq(fakeOmni.nodes["omni-mode:autonomy"].attrs["aria-pressed"], "true", "omni-mode:autonomy aria-pressed=true")
	eq(fakeOmni.nodes["omni-mode:workflow"].attrs["aria-pressed"], "false", "omni-mode:workflow aria-pressed=false")
	eq(fakeOmni.nodes["omni-iso:worktree"].attrs["aria-pressed"], "true", "omni-iso:worktree aria-pressed=true")
	eq(fakeOmni.nodes["omni-iso:pool"].attrs["aria-pressed"], "false", "omni-iso:pool aria-pressed=false")
	eq(fakeOmni.nodes["omni-auto:A2"].attrs["aria-pressed"], "true", "omni-auto:A2 aria-pressed=true")
	eq(fakeOmni.nodes["omni-auto:A3"].attrs["aria-pressed"], "false", "omni-auto:A3 aria-pressed=false")
	eq(fakeOmni.nodes["omni-cancel"].attrs["aria-pressed"], nil, "omni-cancel is not a toggle button")

	-- Live error alert
	eq(fakeOmni.nodes["omni-error"].attrs["role"], "alert", "omni-error has role=alert")

	-- Busy submit buttons
	eq(fakeOmni.nodes["omni-submit"].attrs["disabled"], nil, "idle omni-submit omits disabled")
	eq(fakeOmni.nodes["omni-submit-warroom"].attrs["disabled"], nil, "idle omni-submit-warroom omits disabled")

	omniModel.busy = true
	omniUi.update(fakeOmni.ui, omniModel)
	eq(fakeOmni.nodes["omni-submit"].attrs["disabled"], "true", "busy omni-submit sets disabled=true")
	eq(fakeOmni.nodes["omni-submit"].attrs["aria-disabled"], "true", "busy omni-submit sets aria-disabled=true")
	eq(fakeOmni.nodes["omni-submit-warroom"].attrs["disabled"], "true", "busy omni-submit-warroom sets disabled=true")
	eq(fakeOmni.nodes["omni-submit-warroom"].attrs["aria-disabled"], "true", "busy omni-submit-warroom sets aria-disabled=true")

	omniModel.busy = false
	omniUi.update(fakeOmni.ui, omniModel)
	eq(fakeOmni.nodes["omni-submit"].attrs["disabled"], nil, "re-enabled omni-submit unsets disabled")
	eq(fakeOmni.nodes["omni-submit"].attrs["aria-disabled"], nil, "re-enabled omni-submit unsets aria-disabled")
end

-- 4. Verify all 9 audited form controls were rendered and validated.
local EXPECTED_FORM_CONTROLS = {
	"omni-goal",
	"omni-goal-cwd",
	"launch-goal",
	"launch-cwd",
	"launch-driver",
	"launch-verify",
	"steer-text",
	"overview-filter",
	"gate-note-g1",
}
for _, key in ipairs(EXPECTED_FORM_CONTROLS) do
	truthy(totalFormControlsSeen[key] == true, "audited form control rendered and labeled: " .. key)
end

-- 5. Verify backward-compatible event dispatch on shell and Omni.
do
	local fakeEv = fakeUi.createFakeUi()
	shellUi.event(fakeEv.ui, { key = "sb-task-t1", ev = "click", value = "" })
	eq(fakeEv.sent[1].key, "task-row-t1", "sb-task click forwards to task-row-t1")
	eq(fakeEv.sent[1].name, "click", "sb-task click event name preserved")

	shellUi.event(fakeEv.ui, { key = "mr-ci-toggle", ev = "click", value = "" })
	eq(fakeEv.sent[2].key, "mr-panel", "mr-ci-toggle forwards to mr-panel")
	eq(fakeEv.sent[2].name, "toggle_ci", "mr-ci-toggle sends toggle_ci")

	local fakeOmniEv = fakeUi.createFakeUi()
	omniUi.event(fakeOmniEv.ui, { key = "omni-submit", ev = "click", value = "" })
	eq(fakeOmniEv.sent[1].key, "omni-submit", "omni-submit click preserved")
	eq(fakeOmniEv.sent[1].name, "click", "omni-submit click event name preserved")
end

-- 6. Detail empty-state gating: when no task is selected, render dt-empty-box only (no pipeline or body cards).
do
	local fakeEmpty = fakeUi.createFakeUi()
	local emptyModel = makeRichModel({
		activeTab = "detail",
		selectedTab = "detail",
		selectedTask = nil,
		selectedTaskId = nil,
		tasks = {},
	})
	emptyModel.selectedTask = nil
	emptyModel.selectedTaskId = nil
	shellUi.mount(fakeEmpty.ui, emptyModel)

	truthy(fakeEmpty.nodes["dt-empty-box"] ~= nil and not fakeEmpty.nodes["dt-empty-box"].removed, "detail empty state renders dt-empty-box")
	truthy(fakeEmpty.nodes["dt-empty-go"] ~= nil and not fakeEmpty.nodes["dt-empty-go"].removed, "detail empty state renders dt-empty-go button")
	local forbidden = {
		"dt-pipeline-card",
		"dt-body-grid",
		"dt-goal-card",
		"dt-session-card",
		"dt-plan-card",
		"dt-facts-card",
		"dt-tip-card",
	}
	for _, key in ipairs(forbidden) do
		local node = fakeEmpty.nodes[key]
		truthy(node == nil or node.removed, "detail empty state omits " .. key)
	end
end

return { ok = true }
