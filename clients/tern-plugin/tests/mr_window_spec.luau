--!nonstrict
-- Unit spec for M4 window MR review & annotation overlay.
-- Run via: node clients/tern-plugin/scripts/verify.mjs --unit tests/mr_window_spec.luau

local m4 = require("../window/m4_mr_review")

local function eq(a, b, label)
	if a ~= b then
		error("MR_WINDOW_EQ [" .. tostring(label) .. "] expected=" .. tostring(b) .. " actual=" .. tostring(a), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("MR_WINDOW_TRUTHY [" .. tostring(label) .. "] falsy", 2)
	end
end

local repoRoot = "/tmp/workstation-m4-mr-repo"
local mergeBase = "1111111111111111111111111111111111111111"
local head = "2222222222222222222222222222222222222222"

-- 1. buildRangeSource strictly aligns to api-window.md {kind='range', oldest, newest}.
local rangeSrc = m4.buildRangeSource({ mergeBaseSha = mergeBase, headSha = head })
eq(rangeSrc.kind, "range", "range source kind")
eq(rangeSrc.oldest, mergeBase, "range oldest = mergeBaseSha")
eq(rangeSrc.newest, head, "range newest = headSha")

local reviewState = {
	mrIid = 17,
	repo = repoRoot,
	mergeBaseSha = mergeBase,
	headSha = head,
	discussions = {
		{
			id = "disc-alpha",
			resolved = false,
			notes = {
				{
					id = 101,
					body = "Please guard optional unwrap",
					position = {
						position_type = "text",
						head_sha = head,
						new_path = "Sources/FeatureA.swift",
						old_path = "Sources/FeatureA.swift",
						new_line = 12,
						old_line = nil,
					},
				},
			},
		},
		{
			id = "disc-resolved",
			resolved = true,
			notes = {
				{
					id = 102,
					body = "Already resolved",
					position = { position_type = "text", head_sha = head, new_path = "Sources/FeatureA.swift", new_line = 20 },
				},
			},
		},
		{
			id = "disc-stale",
			resolved = false,
			notes = {
				{
					id = 103,
					body = "Outdated comment",
					position = { position_type = "text", head_sha = "3333333333333333333333333333333333333333", new_path = "Sources/FeatureB.swift", new_line = 4 },
				},
			},
		},
	},
	findings = {
		{ findingId = "find-007", severity = "error", title = "Force unwrap crash", body = "Avoid force unwrap on network response", path = "Sources/FeatureB.swift", line = 42 },
		{ findingId = "disc-alpha", severity = "warning", title = "Same raw string as discussion id", body = "Different namespace must not collide", path = "Sources/FeatureB.swift", line = 50 },
	},
}

-- 2. Mismatched pane (worktree diff instead of target range) must NOT write annotations.
local worktreeCalls = { review = 0, annotate = 0 }
local mockCxWorktree = {
	git = {
		review = function(_self, paneArg)
			worktreeCalls.review += 1
			worktreeCalls.paneArg = paneArg
			return { repo = repoRoot, source = { kind = "worktree", side = "unstaged" }, path = "Sources/FeatureA.swift" }
		end,
		annotate = function()
			worktreeCalls.annotate += 1
			return true
		end,
	},
}

local resWorktree = m4.annotateMrOnPane(mockCxWorktree, { pane = "@focused", repo = repoRoot }, reviewState)
eq(resWorktree.applied, false, "worktree pane mismatch not applied")
eq(resWorktree.reason, "pane_mismatch", "mismatch reason string")
eq(worktreeCalls.review, 1, "review queried first")
eq(worktreeCalls.annotate, 0, "annotate NOT called on mismatch pane")

-- Also repo mismatch and non-review pane (nil review) must not write annotations.
local repoMismatchCx = {
	git = {
		review = function() return { repo = "/tmp/other-repo", source = rangeSrc } end,
		annotate = function() error("should not annotate other repo") end,
	},
}
local resOtherRepo = m4.annotateMrOnPane(repoMismatchCx, "@focused", reviewState)
eq(resOtherRepo.applied, false, "other repo rejected")
eq(resOtherRepo.reason, "pane_mismatch", "other repo mismatch reason")

local nilReviewCx = {
	git = {
		review = function() return nil end,
		annotate = function() error("should not annotate non-review pane") end,
	},
}
eq(m4.annotateMrOnPane(nilReviewCx, "@focused", reviewState).applied, false, "nil review rejected")

-- 3. Matching pane applies annotations with repo/source guards, files badges = unresolved discussion counts.
local annotateCalls = {}
local mockCxMatch = {
	git = {
		review = function(_self, paneArg)
			annotateCalls.paneArg = paneArg
			return { repo = repoRoot, source = { kind = "range", oldest = mergeBase, newest = head }, path = "Sources/FeatureA.swift" }
		end,
		annotate = function(_self, paneArg, spec)
			table.insert(annotateCalls, { pane = paneArg, spec = spec })
			return true
		end,
	},
}

local applied = m4.annotateMrOnPane(mockCxMatch, { pane = "pane-77", repo = repoRoot }, reviewState)
eq(applied.applied, true, "matching pane applied")
eq(annotateCalls.paneArg, "pane-77", "review called with target pane")
eq(#annotateCalls, 1, "annotate called exactly once")
local sentSpec = annotateCalls[1].spec
eq(sentSpec.repo, repoRoot, "annotate repo guard")
eq(sentSpec.source.kind, "range", "annotate source kind range")
eq(sentSpec.source.oldest, mergeBase, "annotate source oldest")
eq(sentSpec.source.newest, head, "annotate source newest")
eq(sentSpec.files["Sources/FeatureA.swift"].badge, "1", "file badge counts 1 unresolved discussion (resolved excluded)")
eq(sentSpec.files["Sources/FeatureB.swift"].badge, "1", "FeatureB badge = 1 unresolved thread (outdated position still counted as unresolved discussion)")

-- Notes contain 1 current discussion + 2 findings = 3 notes (stale discussion excluded from inline notes).
eq(#sentSpec.notes, 3, "merged inline notes count")
local seenIds = {}
local findingNoteIds = {}
local discNoteId = nil
for _, n in ipairs(sentSpec.notes) do
	truthy(seenIds[n.id] == nil, "note id unique")
	seenIds[n.id] = true
	truthy(n.from >= 1 and n.to >= n.from, "valid 1-based line range")
	truthy(#n.title <= 200, "title within 200 bytes")
	truthy(#n.text <= 2048 and #n.text > 0, "text non-blank <=2048 bytes")
	truthy(#n.id <= 128, "note id <=128 bytes")
	if m4.findingIdFromNoteId(n.id) ~= nil then
		table.insert(findingNoteIds, n.id)
	else
		discNoteId = n.id
	end
end
eq(#findingNoteIds, 2, "two finding notes")
truthy(discNoteId ~= nil, "one discussion note")

-- 4. noteId <-> findingId/comment bidirectional mapping has no collisions (even same raw id string across types).
local f1FromNote = m4.findingIdFromNoteId(findingNoteIds[1])
local f2FromNote = m4.findingIdFromNoteId(findingNoteIds[2])
truthy(f1FromNote ~= f2FromNote, "two finding note ids decode to different findingIds")
local sameRawFindingNote = m4.noteIdForFinding("disc-alpha")
truthy(sameRawFindingNote ~= discNoteId, "finding and discussion with same raw id get different noteIds")
eq(m4.findingIdFromNoteId(sameRawFindingNote), "disc-alpha", "hex roundtrip for findingId")
eq(m4.discussionIdFromNoteId(discNoteId), "disc-alpha", "discussion note id decodes to discussionId")

-- 5. Clicking annotation event resolves note id back to finding/comment action intent.
local clickFindingEv = { act = "click", id = sameRawFindingNote, pane = 42, path = "Sources/FeatureB.swift" }
local intentF = m4.handleAnnotationEvent(clickFindingEv, applied)
eq(intentF.findingId, "disc-alpha", "click resolves correct findingId from mapping table")
eq(intentF.kind, "finding", "click kind finding")

local targetByMap = applied.noteToTarget[findingNoteIds[1]].findingId
local clickedFinding1 = m4.handleAnnotationEvent({ act = "click", id = findingNoteIds[1] }, applied)
eq(clickedFinding1.findingId, targetByMap, "finding click uses exact noteToTarget mapping")

local intentD = m4.handleAnnotationEvent({ act = "click", id = discNoteId, pane = "@focused" }, applied)
eq(intentD.discussionId, "disc-alpha", "discussion click resolves discussionId")
eq(intentD.commentId, 101, "discussion click resolves comment note id")
eq(intentD.line, 12, "discussion click resolves line")

-- Stateless decode also works without passing index table (when raw findingId small & not truncated).
local stateless = m4.handleAnnotationEvent({ act = "click", id = m4.noteIdForFinding("solo-finding") }, {})
eq(stateless.findingId, "solo-finding", "stateless finding note decode")

eq(m4.handleAnnotationEvent({ act = "hover", id = discNoteId }, applied), nil, "non-click event ignored")
eq(m4.handleAnnotationEvent({ act = "click", id = "unknown-note" }, applied), nil, "unknown note id returns nil")

-- String paneSpec (@focused) and repo string forms
local resStr = m4.annotateMrOnPane({
	git = {
		review = function(_, pane)
			eq(pane, "@focused", "string @focused passed directly to review")
			return { repo = repoRoot, source = rangeSrc }
		end,
		annotate = function() return true end,
	},
}, "@focused", reviewState)
eq(resStr.applied, true, "string paneSpec applied")

-- 6. Malformed findings & discussions with embedded NUL bytes in paths or math.huge lines are rejected.
do
	local malformedBuilt = m4.buildMrAnnotations({
		mrIid = 99,
		repo = repoRoot,
		mergeBaseSha = mergeBase,
		headSha = head,
		discussions = {
			{
				id = "disc-nul-path",
				resolved = false,
				notes = {
					{
						id = 201,
						body = "NUL path discussion",
						position = { position_type = "text", head_sha = head, new_path = "Sources/Bad\0File.swift", new_line = 5 },
					},
				},
			},
			{
				id = "disc-inf-line",
				resolved = false,
				notes = {
					{
						id = 202,
						body = "Infinite line discussion",
						position = { position_type = "text", head_sha = head, new_path = "Sources/Good.swift", new_line = math.huge },
					},
				},
			},
		},
		findings = {
			{ findingId = "find-nul-path", severity = "error", title = "Bad path", body = "Has NUL byte", path = "Sources/Bad\0Finding.swift", line = 10 },
			{ findingId = "find-inf-line", severity = "warning", title = "Bad line", body = "Has huge line", path = "Sources/Good.swift", line = math.huge },
		},
	})
	eq(#malformedBuilt.notes, 0, "malformed NUL-path and math.huge-line discussions/findings produce zero notes")
	eq(malformedBuilt.files["Sources/Bad\0File.swift"], nil, "NUL-path discussion is excluded from file badges")
end

return { ok = true }
