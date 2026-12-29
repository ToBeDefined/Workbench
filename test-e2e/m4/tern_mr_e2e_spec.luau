--!nonstrict
-- Offline E2E Luau integration spec: MR range annotations -> note click -> Core action intents -> state roundtrip.
-- Executed by Tern host test VM via verify.mjs --unit <abs path to this file>.

local m4 = require("../window/m4_mr_review")
local actionsMr = require("../mr/actions-mr")
local mrModel = require("../mr/model-mr")

local function eq(a, b, label)
	if a ~= b then
		error("M4_E2E_TERN_EQ [" .. tostring(label) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local repo = "/tmp/wb-m4-e2e-luau-repo"
local baseSha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
local head1 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

local rs = {
	mrIid = 88,
	repo = repo,
	mergeBaseSha = baseSha,
	headSha = head1,
	discussions = {
		{
			id = "disc-e2e-1",
			resolved = false,
			notes = {
				{
					id = 501,
					body = "Handle nil case before access",
					position = { position_type = "text", head_sha = head1, new_path = "Sources/Stock.swift", new_line = 12 },
				},
			},
		},
	},
	findings = {
		{ findingId = "find-e2e-1", severity = "high", title = "Optional unwrap crash risk", body = "Force unwrap may crash", path = "Sources/Stock.swift", line = 12 },
	},
}

local appliedSpecs = {}
local mockCx = {
	git = {
		review = function(_, pane)
			eq(pane, "pane-e2e-1", "review called with target pane")
			return { repo = repo, source = m4.buildRangeSource(rs) }
		end,
		annotate = function(_, pane, spec)
			table.insert(appliedSpecs, { pane = pane, spec = spec })
			return true
		end,
	},
}

local r1 = m4.annotateMrOnPane(mockCx, { pane = "pane-e2e-1", repo = repo }, rs)
eq(r1.applied, true, "annotations applied on matching review pane")
eq(#appliedSpecs, 1, "cx.git:annotate called once")
eq(#appliedSpecs[1].spec.notes, 2, "1 discussion note + 1 finding note annotated")
eq(appliedSpecs[1].spec.files["Sources/Stock.swift"].badge, "1", "unresolved discussion badge on file")

local state = mrModel.init({ selectedMrIid = 88 })
eq(state.selectedMrIid, 88, "panel state initial mrIid")

-- Core intent sink simulated locally to prove click -> intent -> Core dispatch chain is complete.
local coreCalls = {}
local function simulateCoreIntentReceiver(intent)
	if intent.intent == "adopt_finding" then
		table.insert(coreCalls, { kind = "adopt_finding", findingId = intent.findingId })
		return { accepted = true }
	elseif intent.intent == "reply_mr_discussion" then
		if intent.requiresConfirmation or intent.confirm then
			-- Simulate user approving confirmation dialog in Workbench
			intent = actionsMr.confirmReplyIntent(intent)
		end
		table.insert(coreCalls, { kind = "reply_mr_discussion", discussionId = intent.discussionId, body = intent.body, confirmed = intent.confirmed })
		return { accepted = true }
	end
	return { accepted = false }
end

local findingNoteId = nil
local discNoteId = nil
for _, n in ipairs(appliedSpecs[1].spec.notes) do
	if m4.findingIdFromNoteId(n.id) ~= nil then
		findingNoteId = n.id
	else
		discNoteId = n.id
	end
end
eq(type(findingNoteId), "string", "found finding note id")
eq(type(discNoteId), "string", "found discussion note id")

-- 1. Click finding note -> resolves findingId -> adoptFinding Core intent
local clickF = m4.handleAnnotationEvent({ act = "click", id = findingNoteId, pane = "pane-e2e-1" }, r1)
eq(clickF.kind, "finding", "click finding kind")
eq(clickF.findingId, "find-e2e-1", "click resolves exact findingId")
local adoptIntent = actionsMr.adoptFinding(clickF.findingId, { mrIid = clickF.mrIid })
eq(adoptIntent.intent, "adopt_finding", "adopt Core intent name")
simulateCoreIntentReceiver(adoptIntent)
eq(coreCalls[1].kind, "adopt_finding", "Core received adopt_finding")
eq(coreCalls[1].findingId, "find-e2e-1", "Core received correct findingId")

-- 2. Click discussion note -> resolves discussionId -> replyMrDiscussion confirmation flow -> Core mr.reply
local clickD = m4.handleAnnotationEvent({ act = "click", id = discNoteId, pane = "pane-e2e-1" }, r1)
eq(clickD.kind, "discussion", "click discussion kind")
eq(clickD.discussionId, "disc-e2e-1", "click resolves exact discussionId")
local replyDraftIntent = actionsMr.replyMrDiscussion(clickD.discussionId, "Fixed in commit " .. head1:sub(1, 8), { mrIid = 88 })
eq(replyDraftIntent.requiresConfirmation, true, "reply draft requires confirmation before Core write")
local confirmed = actionsMr.confirmReplyIntent(replyDraftIntent)
eq(confirmed.requiresConfirmation, false, "confirmed reply clears requiresConfirmation")
simulateCoreIntentReceiver(confirmed)
eq(coreCalls[2].kind, "reply_mr_discussion", "Core received reply_mr_discussion")
eq(coreCalls[2].discussionId, "disc-e2e-1", "Core received discussionId")
eq(coreCalls[2].confirmed, true, "Core reply marked confirmed")

-- 3. Re-annotate after simulated Core refresh still unique & pane-guarded
local r2 = m4.annotateMrOnPane(mockCx, { pane = "pane-e2e-1", repo = repo }, rs)
eq(r2.applied, true, "re-annotate applied")
eq(#appliedSpecs, 2, "annotate called second time")
local ids2 = {}
for _, n in ipairs(appliedSpecs[2].spec.notes) do
	eq(ids2[n.id], nil, "note ids remain unique on re-annotate")
	ids2[n.id] = true
end

return { ok = true }
