--!nonstrict
-- Shared execution-contract metadata (labels, descriptions, concise hints, and generic placeholders)
-- consumed by both Mission Control Launch ([ui.main]) and Omni modal ([ui.omni]).
-- Zero requires; pure Luau and restricted-bundle safe.

local M = {}

M.CWD_PLACEHOLDER = "/path/to/repo 或子仓路径"
M.OMNI_CWD_PLACEHOLDER = "默认当前目录（例如 /path/to/repo）"

M.SECTION_LABELS = {
	mode = "执行方式",
	isolation = "工作区隔离策略",
	autonomy = "自治级别",
}

M.MODE_DESC = {
	autonomy = "自主闭环（默认推荐）：工作台独立运行验收命令、校验代码快照、检测测试篡改、失败分诊并自动修复，已证伪假设记入账本避免重走死路。",
	workflow = "端到端自动工作流：理解需求 → 方案规格 → 计划评审 → 准备隔离工作区 → 编码实现 → 构建/设备验证 → 评审与修复。",
	session = "单会话直接执行：立即创建托管的 agent 会话并投递目标，适合小步修改与交互式调试。",
}

M.MODE_HINTS = {
	autonomy = "默认推荐：自动执行、独立验收并在失败时分诊修复。",
	workflow = "按需求理解、规格、实现、验证分阶段推进。",
	session = "单会话直接执行，适合小步修改与交互调试。",
}

M.ISO_DESC = {
	["auto"] = "由系统按工程特征决定隔离策略（默认）。",
	["worktree"] = "为任务分配独立 Git worktree，不污染当前检出分支。",
	["pool"] = "从本地多目录槽位池申请目录并加互斥锁（适合多工作区并行开发）。",
	["in-place"] = "在当前目录原地执行，并持有写者互斥锁防止多任务踩踏。",
}

M.AUTO_DESC = {
	["A2"] = "A2：常规读写自动放行，涉及风险命令或越权操作时向你请求批准。",
	["A3"] = "A3：较高自主度，更多本地构建与验证步骤自动执行，关键门禁仍需确认。",
	["A4"] = "A4：高自主度闭环，推送/合并/高风险外部动作仍需人工裁决。",
}

M.MODE_OPTIONS = {
	{ id = "autonomy", label = "自主闭环 (默认)", omniLabel = "自主闭环 (验收+自修复)" },
	{ id = "workflow", label = "阶段流水线", omniLabel = "阶段流水线" },
	{ id = "session", label = "交互直跑(无验收)", omniLabel = "交互直跑" },
}

M.ISO_OPTIONS = {
	{ id = "auto", label = "auto", omniLabel = "auto" },
	{ id = "worktree", label = "worktree", omniLabel = "worktree" },
	{ id = "pool", label = "pool 多目录池", omniLabel = "目录池" },
	{ id = "in-place", label = "in-place 原地锁", omniLabel = "原地互斥" },
}

M.AUTO_OPTIONS = {
	{ id = "A2", label = "A2", omniLabel = "A2" },
	{ id = "A3", label = "A3", omniLabel = "A3" },
	{ id = "A4", label = "A4", omniLabel = "A4" },
}

function M.modeDesc(mode: string?): string
	return M.MODE_DESC[tostring(mode or "autonomy")] or M.MODE_DESC.autonomy
end

function M.modeHint(mode: string?): string
	return M.MODE_HINTS[tostring(mode or "autonomy")] or M.MODE_HINTS.autonomy
end

function M.isoDesc(iso: string?): string
	return M.ISO_DESC[tostring(iso or "auto")] or M.ISO_DESC["auto"]
end

function M.autoDesc(profile: string?): string
	return M.AUTO_DESC[tostring(profile or "A2")] or M.AUTO_DESC["A2"]
end

return M
