--!nonstrict
-- Stress test for shared.applyTree against a strict simulator of Tern's Scene/Document patch rules.
-- Verifies every op is valid in order AND final DOM structure + sibling order match ctx exactly.

local shared = require("../views/shared")

local VALID_TAGS = {
	section = true, div = true, span = true, button = true, input = true, textarea = true,
	h1 = true, h2 = true, h3 = true, h4 = true, p = true, nav = true, header = true, main = true,
	ul = true, ol = true, li = true, label = true, pre = true, code = true, strong = true,
}

local function makeStrictDom()
	local m = {
		nodes = {},
		childList = { [""] = {} },
	}
	local function removeFromList(list, key)
		for i = #list, 1, -1 do
			if list[i] == key then table.remove(list, i) end
		end
	end
	local function retire(k)
		if m.nodes[k] == nil then return end
		local oldP = m.nodes[k].parent or ""
		removeFromList(m.childList[oldP] or {}, k)
		local kids = m.childList[k] or {}
		local copy = {}
		for i, ck in ipairs(kids) do copy[i] = ck end
		for _, ck in ipairs(copy) do retire(ck) end
		m.childList[k] = nil
		m.nodes[k] = nil
	end

	local ui = {}
	function ui.el(k, p, t)
		assert(type(k) == "string" and #k > 0 and #k <= 128, "invalid key")
		assert(VALID_TAGS[t], "unsupported tag: " .. tostring(t))
		if p ~= "" and m.nodes[p] == nil then
			error("unknown parent: " .. tostring(p) .. " for " .. k)
		end
		if m.nodes[k] ~= nil then
			if m.nodes[k].parent ~= p or m.nodes[k].tag ~= t then
				error("conflicting UI key: " .. k)
			end
			return
		end
		m.nodes[k] = { parent = p, tag = t, attrs = {}, text = nil, classes = "" }
		m.childList[p] = m.childList[p] or {}
		table.insert(m.childList[p], k)
	end
	function ui.remove(k)
		retire(k)
	end
	function ui.insert(k, p, before)
		if before == k then return end
		if p ~= "" and m.nodes[p] == nil then
			error("unknown insertion point parent: " .. tostring(p))
		end
		if before ~= nil and (m.nodes[before] == nil or m.nodes[before].parent ~= p) then
			error("unknown insertion point: before=" .. tostring(before) .. " parent=" .. tostring(p) .. " for " .. k)
		end
		if m.nodes[k] == nil then
			error("unknown inserted node: " .. tostring(k))
		end
		local cur = p
		while cur ~= nil and cur ~= "" do
			if cur == k then error("cyclic UI insertion: " .. k) end
			cur = m.nodes[cur] and m.nodes[cur].parent or nil
		end
		local oldP = m.nodes[k].parent or ""
		removeFromList(m.childList[oldP] or {}, k)
		m.nodes[k].parent = p
		m.childList[p] = m.childList[p] or {}
		local at = #m.childList[p] + 1
		if before ~= nil then
			for i, v in ipairs(m.childList[p]) do
				if v == before then at = i break end
			end
		end
		table.insert(m.childList[p], at, k)
	end
	function ui.text(k, v)
		if m.nodes[k] == nil then error("unknown UI key text: " .. tostring(k)) end
		if #(m.childList[k] or {}) > 0 then
			error("text would replace child elements: " .. k)
		end
		m.nodes[k].text = tostring(v or "")
	end
	function ui.attr(k, n, v)
		if m.nodes[k] == nil then error("unknown UI key attr: " .. tostring(k)) end
		assert(n ~= "src" and n ~= "style", "unsupported attr: " .. n)
		m.nodes[k].attrs[n] = v
	end
	function ui.unset(k, n)
		if m.nodes[k] == nil then error("unknown UI key unset: " .. tostring(k)) end
		m.nodes[k].attrs[n] = nil
	end
	function ui.classes(k, c)
		if m.nodes[k] == nil then error("unknown UI key classes: " .. tostring(k)) end
		m.nodes[k].classes = tostring(c)
	end
	function ui.bind(k, _ev)
		if m.nodes[k] == nil then error("unknown UI key bind: " .. tostring(k)) end
	end
	function ui.field(k, _v)
		if m.nodes[k] == nil then error("unknown UI key field: " .. tostring(k)) end
	end
	return m, ui
end

local function assertMatches(dom, ctx, label)
	local expectedCount = 0
	for k, _ in pairs(ctx.nodes) do
		expectedCount += 1
		local mn = dom.nodes[k]
		if mn == nil then error("missing node in DOM after " .. label .. ": " .. k) end
		if mn.parent ~= (ctx.nodes[k].parent or "") then
			error(string.format("parent mismatch in %s for %s: dom=%s ctx=%s", label, k, tostring(mn.parent), tostring(ctx.nodes[k].parent)))
		end
		if mn.tag ~= ctx.nodes[k].tag then
			error("tag mismatch for " .. k)
		end
	end
	local domCount = 0
	for _ in pairs(dom.nodes) do domCount += 1 end
	if domCount ~= expectedCount then
		error(string.format("node count mismatch in %s: dom=%d ctx=%d", label, domCount, expectedCount))
	end
	-- Verify sibling order per parent matches ctx.order
	local expectedByParent = {}
	for _, k in ipairs(ctx.order) do
		local p = ctx.nodes[k].parent or ""
		expectedByParent[p] = expectedByParent[p] or {}
		table.insert(expectedByParent[p], k)
	end
	for p, expList in pairs(expectedByParent) do
		local actual = dom.childList[p] or {}
		if #actual ~= #expList then
			error(string.format("sibling count mismatch under %s in %s: actual=%d expected=%d", p, label, #actual, #expList))
		end
		for i = 1, #expList do
			if actual[i] ~= expList[i] then
				error(string.format("sibling order mismatch under %s in %s at %d: actual=%s expected=%s", p, label, i, tostring(actual[i]), tostring(expList[i])))
			end
		end
	end
end

local function buildTree(rootKey, cards, opts)
	local rec, ctx = shared.beginTree()
	rec.el(rootKey, "", "section")
	rec.classes(rootKey, "root")
	for _, item in ipairs(cards) do
		local box = rootKey .. "-box-" .. item.id
		rec.el(box, rootKey, "div")
		rec.el(box .. "-h", box, "span")
		rec.text(box .. "-h", "Item " .. tostring(item.id) .. " " .. tostring(item.v))
		if item.children > 0 then
			local sub = box .. "-sub"
			rec.el(sub, box, "div")
			for j = 1, item.children do
				local leaf = sub .. "-" .. j
				rec.el(leaf, sub, "button")
				rec.text(leaf, "btn " .. j)
			end
		end
	end
	if opts and opts.footer ~= false then
		rec.el(rootKey .. "-foot", rootKey, "div")
		rec.text(rootKey .. "-foot", "footer")
	end
	return ctx
end

local m, ui = makeStrictDom()
local prev = nil

local function step(cards, opts, label)
	local ctx = buildTree("workstation-root", cards, opts)
	if ctx.invalidText then
		error("unexpected invalidText on simple tree")
	end
	prev = shared.applyTree(ui, prev, ctx)
	assertMatches(m, ctx, label)
end

step({ { id = 1, v = "a", children = 2 }, { id = 2, v = "b", children = 0 } }, {}, "initial")
step({ { id = 3, v = "c", children = 1 }, { id = 1, v = "a2", children = 3 }, { id = 2, v = "b", children = 1 } }, {}, "insert front + update middle")
step({ { id = 2, v = "b", children = 0 } }, {}, "shrink to one")
step({}, { footer = true }, "empty")
step({ { id = 9, v = "x", children = 4 } }, { footer = false }, "no footer")
step({ { id = 5, v = "e", children = 1 }, { id = 4, v = "d", children = 2 }, { id = 3, v = "c", children = 0 } }, {}, "many roots")
step({ { id = 5, v = "e", children = 0 }, { id = 3, v = "c", children = 3 }, { id = 7, v = "g", children = 2 }, { id = 4, v = "d", children = 1 } }, { footer = true }, "reorder with new items")

-- Simulate full shell mount -> tab switches with views that produce similar shapes
local views = {
	require("../views/attention"),
	require("../views/overview"),
	require("../views/launch"),
	require("../views/detail"),
	require("../views/pool"),
	require("../views/gates"),
	require("../views/evidence"),
}
local modelBase = {
	mountKind = "block",
	selectedTaskId = "t1", selectedGateId = "g1",
	tasks = {
		{ id = "t1", title = "T1", status = "running", objective = "Obj1" },
		{ id = "t2", title = "T2", status = "failed", objective = "Obj2" },
		{ id = "t3", title = "T3", status = "done", objective = "Obj3" },
	},
	gates = { { id = "g1", status = "open", title = "Approve push", summary = "push", revision = 1 } },
	evidence = { { id = "e1", kind = "test_report", label = "Tests", status = "passed", summary = "ok" } },
	failures = {},
	plan = { { id = "p1", title = "Step 1", status = "done" } },
	timeline = {},
	cost = { usd = 1.2, tokens = 100 },
	mobile = { ios = { status = "passed", checks = {} }, android = { status = "running", checks = {} } },
	launchForm = { goal = "goal", cwd = "/tmp", mode = "autonomy", isolationMode = "pool", autonomyProfile = "A2" },
	taskActivity = { events = { { id = "a", text = "ev" } } },
	attentionItems = {
		{ id = "a1", kind = "gate", severity = "critical", title = "G1", gateId = "g1", taskId = "t1", actionDigest = "1234567890abcdef" },
		{ id = "a2", kind = "stagnation", severity = "medium", title = "S1", taskId = "t2" },
	},
	missionLedger = {
		hypotheses = { { id = "h1", statement = "Hyp 1", status = "rejected" }, { id = "h2", statement = "Hyp 2", status = "proposed" } },
		decisions = { { title = "Dec 1", rationale = "why" } },
		workUnits = { { id = "w1", title = "WU1", status = "running" } },
		verifications = { { verification = { status = "failed", treeHash = "abcdef123456" } } },
		bindings = { { threadId = "th1" } },
		steerQueue = { queuedCount = 1, turnInFlight = true },
	},
	resourcesData = { poolSlots = { { id = "s1", state = "leased", path = "/p" } }, devices = { { name = "iPhone", platform = "ios" } } },
}

local tabs = { "attention", "overview", "launch", "detail", "pool", "gates", "evidence", "overview", "detail", "attention", "launch", "detail" }
local recUiState = nil
local domState, shellUi = makeStrictDom()
local function runShell(tab, variant)
	local rec, ctx = shared.beginTree()
	rec.el("workstation-root", "", "section")
	rec.el("workstation-body", "workstation-root", "div")
	rec.el("workstation-main", "workstation-body", "main")
	local proxy = {}
	function proxy.el(key, parent, tag) rec.el(key, (parent == nil or parent == "") and "workstation-main" or parent, tag) end
	function proxy.text(key, text) rec.text(key, text) end
	function proxy.classes(key, cls) rec.classes(key, cls) end
	function proxy.attr(key, name, value) rec.attr(key, name, value) end
	function proxy.bind(key, ev) rec.bind(key, ev) end
	function proxy.embed(key, kind, token) rec.embed(key, kind, token) end
	function proxy.send() end

	local mCopy = {}
	for k, v in pairs(modelBase) do mCopy[k] = v end
	mCopy.activeTab = tab
	mCopy.selectedTab = tab
	if variant == "empty" then
		mCopy.attentionItems = {}
		mCopy.gates = {}
		mCopy.missionLedger = { hypotheses = {}, decisions = {}, workUnits = {}, verifications = {} }
	elseif variant == "more" then
		mCopy.attentionItems = {
			{ id = "a9", kind = "budget", severity = "high", title = "B1", taskId = "t3" },
			{ id = "a1", kind = "gate", severity = "critical", title = "G1", gateId = "g1", taskId = "t1" },
			{ id = "a8", kind = "mr_ready", severity = "low", title = "M1", taskId = "t2" },
		}
	end
	for _, v in ipairs(views) do
		if v == require("../views/" .. tab) then
			v.render(proxy, mCopy, { shared = shared })
			break
		end
	end
	if ctx.invalidText then
		error("view " .. tab .. " set text on container nodes: " .. table.concat(ctx.invalidText, ", "))
	end
	recUiState = shared.applyTree(shellUi, recUiState, ctx)
	assertMatches(domState, ctx, "shell:" .. tab .. ":" .. tostring(variant))
end

for i, tab in ipairs(tabs) do
	runShell(tab, (i % 3 == 0 and "more") or (i % 4 == 0 and "empty") or "default")
end

return { ok = true }
