--!nonstrict
-- Unit spec for window/context-collect.luau:
-- focused pane cwd, title/program chip, selection chip, length guards, and pcall fault tolerance.

local contextCollect = require("../window/context-collect")

local function eq(actual, expected, label)
	if actual ~= expected then
		error("CONTEXT_COLLECT_EQ [" .. tostring(label) .. "] expected=" .. tostring(expected) .. " actual=" .. tostring(actual), 2)
	end
end

local function truthy(v, label)
	if not v then
		error("CONTEXT_COLLECT_TRUTHY [" .. tostring(label) .. "] got falsy", 2)
	end
end

-- 1. Nil / non-object / missing session returns empty context safely.
do
	local r1 = contextCollect.collect(nil)
	eq(r1.cwd, "", "nil cx returns empty cwd")
	eq(#r1.chips, 0, "nil cx returns 0 chips")

	local r2 = contextCollect.collect("not-a-cx")
	eq(r2.cwd, "", "string cx returns empty cwd")
	eq(#r2.chips, 0, "string cx returns 0 chips")

	local r3 = contextCollect.collect({})
	eq(r3.cwd, "", "empty cx returns empty cwd")
	eq(#r3.chips, 0, "empty cx returns 0 chips")
end

-- 2. Focused pane with cwd, title, program, and selection text produces all 3 chips.
do
	local seenSelectionOpts = nil
	local cx = {
		session = {
			focused = function(_self)
				return 42
			end,
			pane = function(_self, id)
				eq(id, 42, "pane() called with focused pane id")
				return {
					cwd = "/workspace/repo",
					title = "workstation-server",
					program = "zsh",
				}
			end,
			selection = function(_self, id, opts)
				eq(id, 42, "selection() called with focused pane id")
				seenSelectionOpts = opts
				return {
					text = "local x = 1\nreturn x",
				}
			end,
		},
	}

	local res = contextCollect.collect(cx)
	eq(res.cwd, "/workspace/repo", "cwd extracted from focused pane")
	eq(#res.chips, 3, "cwd, pane title, and selection chips collected")
	eq(res.chips[1].label, "目录 /workspace/repo", "chip 1 is cwd label")
	eq(res.chips[2].label, "窗格 workstation-server", "chip 2 is pane title")
	eq(res.chips[2].detail, "zsh", "chip 2 detail is program name")
	truthy(string.find(res.chips[3].label, "选中 ", 1, true) ~= nil, "chip 3 is selection length label")
	eq(res.chips[3].detail, "local x = 1\nreturn x", "chip 3 detail preserves selection text")
	truthy(type(seenSelectionOpts) == "table" and seenSelectionOpts.max_chars == 3000, "selection requests max_chars=3000")
end

-- 3. Overlong pane title (>120 chars) and empty selection are omitted.
do
	local longTitle = string.rep("x", 121)
	local cx = {
		session = {
			focused = function(_self) return 7 end,
			pane = function(_self, _id)
				return { cwd = "/tmp/demo", title = longTitle, program = "bash" }
			end,
			selection = function(_self, _id, _opts)
				return { text = "" }
			end,
		},
	}
	local res = contextCollect.collect(cx)
	eq(res.cwd, "/tmp/demo", "cwd still collected")
	eq(#res.chips, 1, "overlong title and empty selection skipped")
	eq(res.chips[1].label, "目录 /tmp/demo", "only cwd chip present")
end

-- 4. Throwing session methods are absorbed without bubbling errors.
do
	local cx = {
		session = {
			focused = function(_self) return 9 end,
			pane = function(_self, _id) error("pane lookup boom") end,
			selection = function(_self, _id, _opts) error("selection boom") end,
		},
	}
	local res = contextCollect.collect(cx)
	eq(res.cwd, "", "pane error yields empty cwd")
	eq(#res.chips, 0, "selection error yields 0 chips")

	local cxFocusedBoom = {
		session = {
			focused = function(_self) error("focused boom") end,
		},
	}
	local res2 = contextCollect.collect(cxFocusedBoom)
	eq(res2.cwd, "", "focused error yields empty cwd")
	eq(#res2.chips, 0, "focused error yields 0 chips")
end

return { ok = true }
