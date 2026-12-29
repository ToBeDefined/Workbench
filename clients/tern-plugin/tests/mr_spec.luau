--!nonstrict
-- Unit spec for MR model reducer, views-mr native token binding and actions-mr intents.
-- Run via: node clients/tern-plugin/scripts/verify.mjs --unit tests/mr_spec.luau

local mrModel = require("../mr/model-mr")
local viewsMr = require("../mr/views-mr")
local actionsMr = require("../mr/actions-mr")

local function eq(a, b, label)
	if a ~= b then
		error("MR_SPEC_EQ [" .. tostring(label) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("MR_SPEC_TRUTHY [" .. tostring(label) .. "] falsy", 2)
	end
end

local function makeRecorder()
	local nodes = {}
	local order = {}
	local embeds = {}
	local binds = {}
	local function ensure(key)
		key = tostring(key)
		if nodes[key] == nil then
			nodes[key] = { key = key, parent = "", tag = "div", children = {}, attrs = {}, text = nil }
			table.insert(order, key)
		end
		return nodes[key]
	end
	local ui = {}
	function ui.el(key, parent, tag)
		key = tostring(key)
		local n = ensure(key)
		n.parent = tostring(parent or "")
		n.tag = tostring(tag or "div")
		local p = nodes[n.parent]
		if p ~= nil then
			local found = false
			for _, c in ipairs(p.children) do
				if c == key then
					found = true
				end
			end
			if not found then
				table.insert(p.children, key)
			end
		end
	end
	function ui.text(key, text)
		ensure(key).text = tostring(text)
	end
	function ui.classes(key, cls)
		ensure(key).classes = tostring(cls)
	end
	function ui.attr(key, name, value)
		ensure(key).attrs[tostring(name)] = tostring(value)
	end
	function ui.bind(key, ev)
		binds[tostring(key)] = tostring(ev)
		table.insert(binds, { key = tostring(key), ev = tostring(ev) })
	end
	function ui.embed(key, kind, token)
		local n = ensure(key)
		n.embed = { kind = tostring(kind), token = tostring(token) }
		table.insert(embeds, { key = tostring(key), kind = tostring(kind), token = tostring(token) })
	end
	function ui.send() end
	function ui.remove(key)
		nodes[tostring(key)] = nil
	end
	return {
		ui = ui,
		nodes = nodes,
		embeds = embeds,
		binds = binds,
		assertTextLeaf = function()
			for _, k in ipairs(order) do
				local n = nodes[k]
				if n and n.text ~= nil then
					eq(#n.children, 0, "text node has no children: " .. k)
				end
			end
		end,
	}
end

-- 1. Reducer state management is pure and tracks selectedMrIid / selectedDiffFile / ciExpanded / findingActionMenuFor.
local s0 = mrModel.init({})
eq(s0.ciExpanded, false, "initial ciExpanded false")
local s1 = mrModel.reduce(s0, { type = "select_mr", mrIid = 12 })
eq(s1.selectedMrIid, 12, "selectedMrIid set")
eq(s0.selectedMrIid, nil, "input state not mutated")

local s2 = mrModel.reduce(s1, { type = "diff_file_selected", path = "Sources/A.swift" })
eq(s2.selectedDiffFile, "Sources/A.swift", "selectedDiffFile set")
local s3 = mrModel.reduce(s2, { type = "toggle_ci" })
eq(s3.ciExpanded, true, "ciExpanded toggled true")
local s3b = mrModel.reduce(s3, { type = "toggle_ci" })
eq(s3b.ciExpanded, false, "ciExpanded toggled false")
local s4 = mrModel.reduce(s2, { type = "open_finding_actions", findingId = "F-1" })
eq(s4.findingActionMenuFor, "F-1", "findingActionMenuFor set")
local s5 = mrModel.reduce(s4, { type = "close_finding_actions" })
eq(s5.findingActionMenuFor, nil, "findingActionMenuFor cleared")
local s6 = mrModel.reduce(s2, { type = "select_mr", mrIid = 99 })
eq(s6.selectedMrIid, 99, "second MR selected")
eq(s6.selectedDiffFile, nil, "switching MR clears selectedDiffFile")

-- 2. Switching between two files yields distinct embed tokens mapping to correct patch in model.nativeLeaves.
local patchA = "diff --git a/A.swift b/A.swift\n+let a = 1\n"
local patchB = "diff --git a/B.swift b/B.swift\n+let b = 2\n"
local tokA = mrModel.resolveNativeToken({ newPath = "A.swift" }, 1, {})
local tokB = mrModel.resolveNativeToken({ newPath = "B.swift" }, 2, {})
truthy(tokA ~= tokB, "different files get different tokens")

local baseModel = {
	activeTab = "mr",
	mrs = { { iid = 7, title = "Feature A" }, { iid = 8, title = "Feature B" } },
	files = {
		{ newPath = "A.swift", status = "modified", patch = patchA, nativeToken = tokA },
		{ newPath = "B.swift", status = "modified", patch = patchB, nativeToken = tokB },
	},
	nativeLeaves = {
		[tokA] = { kind = "diff", text = patchA },
		[tokB] = { kind = "diff", text = patchB },
	},
	selectedMrIid = 7,
	selectedDiffFile = "A.swift",
	ciExpanded = true,
	ciJobs = { { id = 1, name = "ios-build", status = "success" }, { id = 2, name = "lint", status = "manual" } },
	findings = {
		{ findingId = "F-1", severity = "high", title = "Retain cycle", path = "A.swift", line = 3 },
		{ findingId = "F-2", severity = "low", title = "Old style issue", outdatedPosition = true, line = 9 },
	},
	discussions = {
		{ id = "D-cur", body = "Current line comment", line = 4, path = "A.swift", outdatedPosition = false },
		{ id = "D-old", body = "Old discussion", outdatedPosition = true },
	},
}

local recA = makeRecorder()
local resA = viewsMr.renderMrTab(recA.ui, baseModel, {})
eq(resA.embedToken, tokA, "selected file A embed token")
truthy(#recA.embeds >= 1, "ui.embed called for selected file A")
eq(recA.embeds[#recA.embeds].kind, "native", "embed kind native")
eq(recA.embeds[#recA.embeds].token, tokA, "embed token A")
eq(recA.nodes["mr-native-embed"].text, nil, "native embed element has no text content")
eq(recA.embeds[#recA.embeds].token and baseModel.nativeLeaves[recA.embeds[#recA.embeds].token].text, patchA, "token A resolves to patch A")

local modelB = mrModel.reduce(baseModel, { type = "diff_file_selected", path = "B.swift" })
modelB.nativeLeaves = baseModel.nativeLeaves
modelB.mrs = baseModel.mrs
modelB.files = baseModel.files
modelB.findings = baseModel.findings
modelB.discussions = baseModel.discussions
modelB.ciJobs = baseModel.ciJobs

local recB = makeRecorder()
local resB = viewsMr.renderMrTab(recB.ui, modelB, {})
eq(resB.embedToken, tokB, "selected file B embed token")
truthy(resB.embedToken ~= resA.embedToken, "embed token differs after switching files")
eq(baseModel.nativeLeaves[recB.embeds[#recB.embeds].token].text, patchB, "token B resolves to patch B")
recA.assertTextLeaf()
recB.assertTextLeaf()

-- Outdated discussion has list entry but NO data-line jump action and NO reply button.
local oldDiscNode = recB.nodes["mr-discussion:D-old"]
truthy(oldDiscNode ~= nil, "outdated discussion rendered in list")
eq(oldDiscNode.attrs["data-line"], nil, "outdated discussion has no line attribute")
eq(recB.nodes["mr-reply:D-old"], nil, "outdated discussion has no reply-to-line action button")
eq(recB.nodes["mr-discussion:D-cur"].attrs["data-line"], "4", "current discussion has line attribute")

-- Outdated finding marked outdated and does not emit line jump action.
local oldFinding = recB.nodes["mr-finding:F-2"]
eq(oldFinding.attrs["data-outdated"], "true", "outdated finding marked data-outdated")

-- 3. actions-mr maps clicks to the 4 structured Core intents (reply requires confirmation).
local openIntent = actionsMr.mapButtonClick({ key = "mr-open-native-review", ev = "click", path = "A.swift" }, { selectedMrIid = 7, repoRoot = "/tmp/repo", mergeBaseSha = "base1", headSha = "head1" })
eq(openIntent.intent, "open_native_review", "open_native_review intent name")
eq(openIntent.mrIid, 7, "open_native_review carries mrIid")
eq(openIntent.path, "A.swift", "open_native_review carries path")
eq(openIntent.source.kind, "range", "open_native_review source kind range")
eq(openIntent.source.oldest, "base1", "range oldest = mergeBaseSha")
eq(openIntent.source.newest, "head1", "range newest = headSha")

local adopt = actionsMr.mapButtonClick({ key = "mr-adopt:F-1", ev = "click" }, { selectedMrIid = 7 })
eq(adopt.intent, "adopt_finding", "adopt_finding intent")
eq(adopt.findingId, "F-1", "adopt finding id")

local reply = actionsMr.mapButtonClick({ key = "mr-reply:D-cur", ev = "click" }, { selectedMrIid = 7 })
eq(reply.intent, "reply_mr_discussion", "reply_mr_discussion intent")
eq(reply.discussionId, "D-cur", "reply discussion id")
eq(reply.requiresConfirmation, true, "reply requires confirmation")
eq(reply.confirm, true, "reply confirm flag")
local confirmedReply = actionsMr.confirmReplyIntent(reply)
eq(confirmedReply.requiresConfirmation, false, "confirmed reply no longer pending confirmation")
eq(confirmedReply.confirmed, true, "confirmed flag set")

local dismiss = actionsMr.mapButtonClick({ key = "mr-dismiss:F-1", ev = "click" }, { selectedMrIid = 7 })
eq(dismiss.intent, "dismiss_finding", "dismiss_finding intent")
eq(dismiss.findingId, "F-1", "dismiss finding id")

-- Direct action helpers also match card signatures.
eq(actionsMr.openNativeReview("src/x.swift", { mrIid = 3 }).path, "src/x.swift", "openNativeReview positional path")
eq(actionsMr.adoptFinding("F-9", { mrIid = 3 }).findingId, "F-9", "adoptFinding positional id")
eq(actionsMr.replyMrDiscussion("D-9", "hello", { mrIid = 3 }).body, "hello", "replyMrDiscussion body")
eq(actionsMr.dismissFinding("F-9").intent, "dismiss_finding", "dismissFinding helper")

return { ok = true }
