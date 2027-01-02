use crate::rpc::RpcError;
use crate::types::GateChoice;
use crate::ui_kit::BtnKind;

pub const STATUS_LOCAL_CONNECTED: &str = "本地服务已连接";
pub const STATUS_REMOTE_CONNECTED: &str = "远程服务已连接";
pub const STATUS_LOCAL_CONNECTING: &str = "正在连接本地服务…";
pub const STATUS_REMOTE_CONNECTING: &str = "正在连接远程服务…";
pub const STATUS_LOCAL_DISCONNECTED: &str = "本地服务未连接";
pub const STATUS_REMOTE_DISCONNECTED: &str = "远程服务连接已断开";
pub const STATUS_CONNECTING: &str = STATUS_LOCAL_CONNECTING;
pub const STATUS_SHORTCUTS: &str = "⌘K 快速派发 · ⌘B 侧栏 · ⌘N 新建任务";

pub const STEER_INPUT_PLACEHOLDER: &str = "给 Agent 输入补充指令或纠偏…";
pub const TASK_GOAL_PLACEHOLDER: &str = "输入任务目标：背景、约束、验收标准…";

pub const POOL_IMPORT_HEADING: &str = "导入本地工程目录到并行池";
pub const POOL_PATH_PLACEHOLDER: &str = "输入本地工程目录路径，例如 ~/workspace/my-project";
pub const POOL_IMPORT_EMPTY_NOTICE: &str = "请输入要导入的本地工程目录路径";
pub const WORKFLOW_SCHEME_PLACEHOLDER: &str = "例如 MyApp";

// Workflow Studio plain-Chinese copy registry (zero raw schema keys or protocol acronyms)
pub const STUDIO_FIELD_TPL_SEARCH: &str = "搜索模板";
pub const STUDIO_FIELD_GRAPH_NAME: &str = "工作流名称";
pub const STUDIO_FIELD_MAX_PARALLEL: &str = "最大并发节点数";
pub const STUDIO_FIELD_NODE_TITLE: &str = "节点标题";
pub const STUDIO_FIELD_NODE_ID: &str = "内部节点标识";
pub const STUDIO_FIELD_NODE_ID_HINT: &str =
    "用于连线依赖与模板变量引用的唯一标识；改名时会自动同步更新全部上下游引用。";
pub const STUDIO_FIELD_NODE_KIND: &str = "节点类型";
pub const STUDIO_FIELD_NODE_CWD: &str = "工作目录（留空则继承父任务目录，支持相对路径）";
pub const STUDIO_FIELD_NODE_TIMEOUT: &str = "超时时间（秒，10–14400，留空使用默认值）";
pub const STUDIO_FIELD_PROTECTED_PATHS: &str = "受保护文件路径（每行一个相对路径）";
pub const STUDIO_FIELD_NODE_GOAL: &str = "节点目标（支持 {{goal}} 引用总目标）";
pub const STUDIO_FIELD_NODE_NOTES: &str = "编排备注（附加到子任务说明中）";
pub const STUDIO_FIELD_VERIFY_COMMANDS: &str = "独立验收命令（每行一条，留空继承父任务）";
pub const STUDIO_FIELD_DRIVER: &str = "执行引擎";
pub const STUDIO_FIELD_DRIVER_CUSTOM: &str = "自定义执行引擎";
pub const STUDIO_FIELD_DRIVER_PLACEHOLDER: &str = "自定义执行引擎标识（留空继承父任务）";
pub const STUDIO_FIELD_AUTONOMY: &str = "自治档位";
pub const STUDIO_FIELD_COMMAND: &str = "执行命令（留空按下方顺序继承）";
pub const STUDIO_FIELD_FALLBACK_VERIFY: &str = "备选验收命令（每行一条）";
pub const STUDIO_FIELD_FALLBACK_VERIFY_PLACEHOLDER: &str = "执行命令为空时依次运行这些命令";
pub const STUDIO_FIELD_COMMAND_ORDER_HINT: &str = "命令查找顺序：节点执行命令 → 节点备选验收命令 → 父任务验收命令 → 目录自动探测（四者皆空时实例预检将阻断运行）。";
pub const STUDIO_FIELD_MOBILE_PLATFORM: &str = "目标平台";
pub const STUDIO_FIELD_MOBILE_ID_ANDROID: &str = "Package Name（应用包名）";
pub const STUDIO_FIELD_MOBILE_ID_IOS: &str = "Bundle ID（应用标识）";
pub const STUDIO_FIELD_MOBILE_ID_PLACEHOLDER: &str = "例如 com.example.app";
pub const STUDIO_FIELD_MOBILE_BUILD: &str = "构建命令（留空自动探测工程）";
pub const STUDIO_FIELD_MOBILE_STEPS: &str = "界面断言与操作步骤（每行一条）";
pub const STUDIO_FIELD_GATE_GOAL: &str = "审批说明（门禁详情与放行标准）";
pub const STUDIO_FIELD_GATE_HINT: &str = "执行到本节点时向父任务发起人工审批门禁：• 批准通过 → 本节点完成并放行下游；• 知情跳过 → 记录审计日志并放行下游；• 驳回 → 整个工作流标记为失败并终止。审批等待期间不阻塞无依赖的并行分支。";
pub const STUDIO_FIELD_AUTO_RETRY: &str = "失败后自动重试次数（免人工干预自愈）";
pub const STUDIO_FIELD_ON_FAILURE: &str = "重试耗尽后的失败策略";
pub const STUDIO_FIELD_ON_FAILURE_HINT: &str =
    "门禁=等待人工裁决（可重试/跳过/标失败/取消）；跳过=不阻塞下游；终止=直接标记工作流失败。";
pub const STUDIO_TOGGLE_OPTIONAL: &str = "可选节点";

pub const STUDIO_MODAL_SAVE_CATEGORY: &str = "分类";
pub const STUDIO_MODAL_SAVE_DESC: &str = "描述";
pub const STUDIO_MODAL_SAVE_TAGS: &str = "标签（逗号分隔，便于检索）";
pub const STUDIO_MODAL_PUBLISH_NOTE: &str = "版本备注（记录本次改动内容与原因）";
pub const STUDIO_MODAL_LAUNCH_SUBTITLE: &str = "把当前画布的编排图作为初始工作流创建新任务；智能体节点目标中的 {{goal}} 会自动替换为下方总目标";
pub const STUDIO_MODAL_LAUNCH_GOAL: &str =
    "任务总目标 *（自动填充 {{goal}}，也是子节点共享的整体上下文）";
pub const STUDIO_MODAL_LAUNCH_CWD: &str = "工程目录";
pub const STUDIO_MODAL_LAUNCH_VERIFY: &str =
    "父任务独立验收命令（每行一条；未单独配置命令的节点将继承）";
pub const STUDIO_MODAL_APPLY_SUBTITLE: &str =
    "服务端按当前线上图执行原子合并（删除节点自动桥接上下游、版本冲突保护、单事务生效）";
pub const STUDIO_MODAL_MERGE_SUBTITLE: &str =
    "双方修改已完成字段级三方合并；剩余分歧绝不静默丢弃，请逐项选择保留哪一侧";

pub const STUDIO_DIAG_FOOTER_HINT: &str = "保存草稿允许暂时存在警告；发布版本或「保存并运行」前会阻断所有错误。实例模式下的命令节点若未配置执行命令且无父级验收命令将报阻断错误。";

pub fn studio_validation_code_label(code: &str) -> &'static str {
    match code.trim() {
        "empty_graph" => "空工作流",
        "too_many_nodes" => "节点数量超限",
        "invalid_max_parallel" => "并发上限无效",
        "high_parallelism" => "并发度偏高",
        "invalid_node_id" => "节点标识无效",
        "duplicate_node_id" => "节点标识重复",
        "invalid_kind" => "节点类型无效",
        "invalid_timeout" => "超时配置无效",
        "invalid_auto_retry" => "自动重试次数无效",
        "invalid_on_failure" => "失败策略无效",
        "self_dependency" => "节点自依赖",
        "dangling_dependency" => "缺失前置节点",
        "cycle_dependency" => "循环依赖",
        "command_inherits_verify" => "继承验收命令",
        "command_missing_command" => "缺少执行命令",
        "agent_goal_default" => "使用默认目标",
        "mobile_no_steps" => "使用默认移动验收",
        "approval_no_notes" => "建议补充审批说明",
        "no_independent_verify" => "缺少独立验收节点",
        "disconnected_graph" => "存在独立子图",
        "parallel_cwd_contention" => "同目录并发互斥",
        "isolated_child_workspace" => "独立隔离目录",
        "dag_invalid" => "拓扑结构无效",
        _ => "校验提示",
    }
}

pub const DPOP_DESCRIPTION: &str = "设备私钥仅保存在本机受保护目录中，远程 Token 与设备公钥指纹绑定（沿用既有设备密钥，已签发 Token 继续有效）。";
pub const GITLAB_DESCRIPTION: &str =
    "凭证仅以受保护方式保存在本机服务端，仅允许在本机连接下修改凭证。";
pub const GITLAB_SAVED_NOTICE: &str = "GitLab 配置已保存。";
pub const APPEARANCE_DESCRIPTION: &str =
    "浅色 3 款 + 深色 4 款（点击立即切换主题并自动记忆，浅/深色系统外观同步切换）";
pub const DEV_DIAGNOSTICS_DESCRIPTION: &str =
    "默认关闭。开启后可查看渲染帧率面板、本地 UDS 路径与引擎构建信息，用于排障。";
pub const ENGINE_BUILD_DETAILS: &str = "桌面端版本：workstation-desktop 1.0.0 · 原生渲染引擎";

pub const MR_STATE_FILTERS: &[(&str, &str)] = &[
    ("opened", "进行中"),
    ("merged", "已合并"),
    ("closed", "已关闭"),
    ("all", "全部"),
];

pub fn is_high_or_critical_risk(risk_class: &str) -> bool {
    matches!(
        risk_class.trim().to_ascii_lowercase().as_str(),
        "high" | "critical"
    )
}

pub fn risk_class_label(risk_class: &str) -> &'static str {
    match risk_class.trim().to_ascii_lowercase().as_str() {
        "critical" => "严重风险操作",
        "high" => "高风险操作",
        "medium" => "中风险操作",
        "low" => "低风险操作",
        _ => "需要人工审批",
    }
}

pub fn risk_class_tone(risk_class: &str) -> &'static str {
    match risk_class.trim().to_ascii_lowercase().as_str() {
        "high" | "critical" => "bad",
        "medium" => "warn",
        _ => "accent",
    }
}

pub fn mr_state_label(state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "opened" | "open" => "进行中".to_string(),
        "merged" => "已合并".to_string(),
        "closed" => "已关闭".to_string(),
        "locked" => "已锁定".to_string(),
        "" => "未知状态".to_string(),
        other => other.to_string(),
    }
}

pub fn mr_state_tone(state: &str) -> &'static str {
    match state.trim().to_ascii_lowercase().as_str() {
        "opened" | "open" => "ok",
        "merged" => "accent",
        "closed" => "bad",
        "locked" => "warn",
        _ => "muted",
    }
}

pub fn policy_add_rule_error_message(reason_code: &str, raw_message: &str) -> String {
    match reason_code.trim() {
        "policy_prefix_bare_program" => {
            "命令前缀需包含子命令，例如 cargo test 或 pnpm lint".to_string()
        }
        "policy_prefix_flag_only" => {
            "命令前缀不能仅包含参数标志，需包含子命令，例如 git status 或 cargo test".to_string()
        }
        "policy_prefix_empty" => "请输入命令前缀，例如 cargo test 或 pnpm lint".to_string(),
        "policy_prefix_compound" => {
            "单条规则仅支持单条命令前缀，不支持 &&、|、; 等组合语法".to_string()
        }
        "policy_prefix_unsafe_signal" => {
            "该命令包含高风险或危险参数，无法加入自动放行白名单".to_string()
        }
        _ => {
            let trimmed = raw_message.trim();
            if trimmed.is_empty() {
                "添加规则失败，请检查命令前缀格式".to_string()
            } else {
                format!("添加规则失败: {trimmed}")
            }
        }
    }
}

pub fn gitlab_token_source_label(source: &str) -> String {
    match source.trim().to_ascii_lowercase().as_str() {
        "db" | "database" | "sqlite" | "store" | "config" => "本机已保存配置".to_string(),
        "env" | "environment" => "环境变量".to_string(),
        "keychain" => "系统钥匙串".to_string(),
        "none" | "" => "未配置".to_string(),
        other => other.to_string(),
    }
}

pub fn format_verify_run_notice(status: &str, summary: &str) -> (String, &'static str) {
    let short = crate::timeline::truncate_chars(summary.trim(), 90);
    match status.trim().to_ascii_lowercase().as_str() {
        "passed" => (
            if short.is_empty() {
                "验证已通过".to_string()
            } else {
                format!("验证已通过：{short}")
            },
            "ok",
        ),
        "none_configured" => ("未配置独立验证命令".to_string(), "warn"),
        "cancelled" | "canceled" => (
            if short.is_empty() {
                "验证已取消".to_string()
            } else {
                format!("验证已取消：{short}")
            },
            "warn",
        ),
        "failed" => (
            if short.is_empty() {
                "验证未通过".to_string()
            } else {
                format!("验证未通过：{short}")
            },
            "bad",
        ),
        _ => (
            if short.is_empty() {
                "验证未通过（未知结果）".to_string()
            } else {
                format!("验证未通过：{short}")
            },
            "bad",
        ),
    }
}

fn known_gate_choice_label(choice_id: &str) -> Option<&'static str> {
    match choice_id.trim().to_ascii_lowercase().as_str() {
        "allow_once" | "allow" | "approve" | "approve_once" | "yes" => Some("批准一次"),
        "allow_for_task" | "allow_task" | "approve_for_task" | "allow_similar_for_task" => {
            Some("本任务内同类自动允许")
        }
        "allow_session" | "allow_for_session" => Some("当前会话内自动允许"),
        "allow_workspace" | "allow_project" => Some("当前工程内自动允许"),
        "allow_always" | "always_allow" | "always" => Some("始终自动允许同类操作"),
        "deny" | "reject" | "reject_once" | "deny_once" | "no" => Some("拒绝"),
        "deny_always" | "reject_always" => Some("始终拒绝"),
        "cancel" | "abort" => Some("取消"),
        "submit_input" | "submit" => Some("提交输入"),
        "provide_and_retry" => Some("补充命令后重验"),
        "approve_implement" => Some("批准并开始实现"),
        "revise_plan" => Some("修改计划"),
        "skip_verify" => Some("跳过验证"),
        "continue_more" | "continue" => Some("继续执行"),
        "stop" => Some("停止"),
        _ => None,
    }
}

fn looks_like_raw_enum(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.is_ascii()
        && t.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && (t.contains('_') || known_gate_choice_label(t).is_some())
}

pub fn gate_choice_label(choice_id: &str, server_label: Option<&str>) -> String {
    if let Some(lbl) = server_label.map(str::trim).filter(|s| !s.is_empty()) {
        if !looks_like_raw_enum(lbl) {
            return lbl.to_string();
        }
        if let Some(mapped) = known_gate_choice_label(lbl) {
            return mapped.to_string();
        }
    }
    if let Some(mapped) = known_gate_choice_label(choice_id) {
        return mapped.to_string();
    }
    let trimmed = choice_id.trim();
    if trimmed.is_empty() {
        "已处理".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn gate_choice_scope_hint(choice_id: &str) -> &'static str {
    match choice_id.trim().to_ascii_lowercase().as_str() {
        "allow_for_task" | "allow_task" | "approve_for_task" | "allow_similar_for_task" => {
            "在当前任务结束前，同类操作将不再逐次弹窗确认"
        }
        "allow_session" | "allow_for_session" => "在当前会话期间自动放行同类操作",
        "allow_workspace" | "allow_project" => "在当前工程目录下自动放行同类操作",
        "allow_always" | "always_allow" | "always" => {
            "后续所有任务中的同类操作均自动放行，请谨慎授权"
        }
        _ => "扩大当前门禁的自动授权范围，请确认后选择",
    }
}

pub fn format_gate_resolved_toast(choice_id: &str, choice_label: Option<&str>) -> String {
    let label = gate_choice_label(choice_id, choice_label);
    format!("门禁已裁决（{label}）")
}

pub fn format_gate_resolved_timeline(choice_id: &str, choice_label: Option<&str>) -> String {
    let label = gate_choice_label(choice_id, choice_label);
    format!("选择：{label}")
}

pub fn format_gate_summary(summary: &str, risk_class: &str) -> String {
    let raw = summary.trim();
    if raw.is_empty() {
        return String::new();
    }

    let kept: Vec<&str> = raw
        .split('·')
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
        .filter(|seg| !seg.starts_with("风险等级"))
        .filter(|seg| !seg.starts_with("动作指纹"))
        .collect();

    if !kept.is_empty() {
        return kept.join(" · ");
    }

    match risk_class.trim().to_ascii_lowercase().as_str() {
        "critical" => "该操作属于严重风险动作，需要人工确认。".to_string(),
        "high" => "该操作属于高风险动作，需要人工确认。".to_string(),
        "medium" => "该操作存在一定风险，请确认后继续。".to_string(),
        _ => "该操作需要人工确认后继续。".to_string(),
    }
}

pub fn is_deny_choice(choice_id: &str, label: &str) -> bool {
    let id_low = choice_id.trim().to_ascii_lowercase();
    let lbl_low = label.trim().to_ascii_lowercase();
    id_low.contains("deny")
        || id_low.contains("reject")
        || id_low == "cancel"
        || id_low == "abort"
        || id_low == "no"
        || label.contains('拒')
        || lbl_low.contains("deny")
        || lbl_low.contains("reject")
}

pub fn is_single_use_allow(choice_id: &str, label: &str) -> bool {
    let id_low = choice_id.trim().to_ascii_lowercase();
    matches!(
        id_low.as_str(),
        "allow_once" | "allow" | "approve" | "approve_once" | "yes"
    ) || label.contains("一次")
}

pub fn is_broad_auto_allow(choice_id: &str, label: &str) -> bool {
    if is_deny_choice(choice_id, label) || is_single_use_allow(choice_id, label) {
        return false;
    }
    let id_low = choice_id.trim().to_ascii_lowercase();
    id_low.contains("always")
        || id_low.contains("for_task")
        || id_low.contains("_task")
        || id_low.contains("session")
        || id_low.contains("workspace")
        || id_low.contains("project")
        || id_low.contains("similar")
        || id_low.contains("auto")
        || label.contains("本任务")
        || label.contains("同类")
        || label.contains("始终")
        || label.contains("总是")
        || label.contains("自动")
        || label.contains("会话")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateChoiceAction {
    pub id: String,
    pub label: String,
    pub kind: BtnKind,
    pub scope_hint: Option<&'static str>,
    pub rule_prefixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateChoiceGroups {
    pub immediate: Vec<GateChoiceAction>,
    pub disclosure: Vec<GateChoiceAction>,
}

pub fn partition_gate_choices(
    risk_class: &str,
    raw_choices: &[GateChoice],
    recommended: Option<&str>,
) -> GateChoiceGroups {
    let mut choices = raw_choices.to_vec();
    if choices.is_empty() {
        choices = vec![
            GateChoice {
                id: "allow_once".into(),
                label: "批准一次".into(),
                rule_prefixes: Vec::new(),
            },
            GateChoice {
                id: "deny".into(),
                label: "拒绝".into(),
                rule_prefixes: Vec::new(),
            },
        ];
    }

    let high_risk = is_high_or_critical_risk(risk_class);

    // Promote recommended choice to front only if it is NOT a broad auto-allow on a high/critical gate.
    if let Some(rec) = recommended
        && let Some(pos) = choices.iter().position(|c| c.id == rec || c.label == rec)
    {
        let candidate = &choices[pos];
        let candidate_label = gate_choice_label(&candidate.id, Some(&candidate.label));
        if !(high_risk && is_broad_auto_allow(&candidate.id, &candidate_label))
            && !is_deny_choice(&candidate.id, &candidate_label)
        {
            let rc = choices.remove(pos);
            choices.insert(0, rc);
        }
    }

    let mut immediate = Vec::new();
    let mut disclosure = Vec::new();

    if high_risk {
        let mut single_allow: Option<GateChoiceAction> = None;
        let mut denies: Vec<GateChoiceAction> = Vec::new();
        let mut others: Vec<GateChoiceAction> = Vec::new();

        for ch in choices {
            let label = gate_choice_label(&ch.id, Some(&ch.label));
            if is_deny_choice(&ch.id, &label) {
                denies.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Danger,
                    scope_hint: None,
                    rule_prefixes: ch.rule_prefixes,
                });
            } else if is_broad_auto_allow(&ch.id, &label) {
                let hint = gate_choice_scope_hint(&ch.id);
                disclosure.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Secondary,
                    scope_hint: Some(hint),
                    rule_prefixes: ch.rule_prefixes,
                });
            } else if is_single_use_allow(&ch.id, &label) && single_allow.is_none() {
                single_allow = Some(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Primary,
                    scope_hint: None,
                    rule_prefixes: ch.rule_prefixes,
                });
            } else {
                others.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Secondary,
                    scope_hint: None,
                    rule_prefixes: ch.rule_prefixes,
                });
            }
        }

        if let Some(sa) = single_allow {
            immediate.push(sa);
            // Any extra non-deny choices beyond single-use allow move to disclosure on high/critical gates.
            for mut extra in others {
                extra.kind = BtnKind::Secondary;
                extra.scope_hint = Some(gate_choice_scope_hint(&extra.id));
                disclosure.push(extra);
            }
        } else if !others.is_empty() {
            // Custom gate (e.g. input_request / verify_required) without an explicit allow_once:
            // promote only the first non-broad choice to Primary.
            let mut first = others.remove(0);
            first.kind = BtnKind::Primary;
            immediate.push(first);
            for mut extra in others {
                extra.kind = BtnKind::Secondary;
                extra.scope_hint = Some(gate_choice_scope_hint(&extra.id));
                disclosure.push(extra);
            }
        }

        immediate.extend(denies);
    } else {
        let mut has_primary = false;
        // Prefer single-use allow as Primary if present.
        if let Some(pos) = choices.iter().position(|c| {
            let lbl = gate_choice_label(&c.id, Some(&c.label));
            is_single_use_allow(&c.id, &lbl)
        }) && pos > 0
        {
            let first_lbl = gate_choice_label(&choices[0].id, Some(&choices[0].label));
            if is_broad_auto_allow(&choices[0].id, &first_lbl) {
                let sa = choices.remove(pos);
                choices.insert(0, sa);
            }
        }

        for ch in choices {
            let label = gate_choice_label(&ch.id, Some(&ch.label));
            let id_low = ch.id.trim().to_ascii_lowercase();
            let is_workspace_rule_choice =
                matches!(id_low.as_str(), "allow_workspace" | "allow_project")
                    || !ch.rule_prefixes.is_empty();
            if is_workspace_rule_choice && !is_deny_choice(&ch.id, &label) {
                let hint = gate_choice_scope_hint(&ch.id);
                disclosure.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Secondary,
                    scope_hint: Some(hint),
                    rule_prefixes: ch.rule_prefixes,
                });
                continue;
            }
            let kind = if is_deny_choice(&ch.id, &label) {
                BtnKind::Danger
            } else if is_broad_auto_allow(&ch.id, &label) {
                BtnKind::Secondary
            } else if !has_primary {
                has_primary = true;
                BtnKind::Primary
            } else {
                BtnKind::Secondary
            };
            immediate.push(GateChoiceAction {
                id: ch.id,
                label,
                kind,
                scope_hint: None,
                rule_prefixes: ch.rule_prefixes,
            });
        }
    }

    GateChoiceGroups {
        immediate,
        disclosure,
    }
}

pub fn transport_kind_label(kind: &str) -> &'static str {
    match kind {
        "uds" => "本地 UDS",
        "wss" => "远程 WSS",
        _ => "未知连接",
    }
}

pub fn format_connection_error(raw: &str) -> String {
    if raw == "TLS_KEY_CONFIG_ERROR" {
        return "TLS/DPoP 密钥配置错误（敏感内容已隐藏）".to_string();
    }
    if raw == "UDS_DISCONNECTED" {
        return "UDS 连接已断开".to_string();
    }
    if raw == "CLIENT_CLOSED" {
        return "客户端已关闭".to_string();
    }
    if let Some(rest) = raw.strip_prefix("UDS_CONNECT_FAILED ") {
        return format!("UDS 连接失败 {rest}");
    }
    if let Some(rest) = raw.strip_prefix("CA_PEM_PARSE_ERROR: ") {
        return format!("解析 CA PEM 失败: {rest}");
    }
    if let Some(rest) = raw.strip_prefix("INVALID_CA_CERT: ") {
        return format!("无效 CA 证书: {rest}");
    }
    raw.to_string()
}

pub fn format_rpc_error(err: &RpcError) -> String {
    let method = err
        .details
        .get("method")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let detail_err = err
        .details
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let socket = err
        .details
        .get("socket")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");

    match (err.code.as_str(), err.reason_code.as_str()) {
        ("DECODE_ERROR", "RESPONSE_DECODE_FAILED") if !method.is_empty() => {
            format!("{method} 响应解析失败: {detail_err}")
        }
        ("BRIDGE_EXIT", "CONNECTION_CLOSED") => "连接已断开".to_string(),
        ("CLOSED", "CLIENT_CLOSED") if !method.is_empty() => format!("{method}: 客户端已关闭"),
        ("CLOSED", "CLIENT_CLOSED") => "客户端已关闭".to_string(),
        ("CLOSED", "WSS_WORKER_EXITED") => "WSS 工作线程已退出".to_string(),
        ("BRIDGE_UNAVAILABLE", "UDS_NOT_CONNECTED") if !socket.is_empty() => {
            format!("无法连接 Core Server ({socket})")
        }
        ("BRIDGE_UNAVAILABLE", "SERVER_NOT_CONNECTED") => "未连接到 Server".to_string(),
        ("BRIDGE_UNAVAILABLE", "WSS_RECONNECTING") if !method.is_empty() => {
            format!("{method}: WSS 尚未连接或正在重连")
        }
        ("BRIDGE_UNAVAILABLE", "WSS_NOT_AUTHENTICATED") if !method.is_empty() => {
            format!("{method}: WSS 尚未连接或未完成鉴权")
        }
        ("BRIDGE_UNAVAILABLE", "WSS_AUTHENTICATING") if !method.is_empty() => {
            format!("{method}: WSS 鉴权中")
        }
        ("TIMEOUT", "REQUEST_TIMEOUT") if !method.is_empty() => {
            format!("请求 {method} 超时")
        }
        ("TIMEOUT", "WSS_TIMEOUT_OR_DISCONNECTED") if !method.is_empty() => {
            format!("{method} 请求超时或未连接")
        }
        ("INVALID_URL", "INVALID_WS_SCHEME") => "地址必须以 wss:// 或 ws:// 开头".to_string(),
        ("INVALID_URL", "INVALID_DPOP_HTU") => "无法从连接地址推导合法的 DPoP htu".to_string(),
        ("STEP_UP_FAILED", "EMPTY_STEP_UP_TOKEN") => "auth.stepUp 返回空 token".to_string(),
        ("BRIDGE_WRITE_FAILED", "WSS_SEND_FAILED") => "WSS 发送失败".to_string(),
        ("DISCONNECTED", "WSS_DISCONNECTED") => "WSS 连接已断开".to_string(),
        ("UNKNOWN_ERROR", _) if err.message.is_empty() => "未知错误".to_string(),
        _ => {
            if !err.message.is_empty() {
                err.message.clone()
            } else if !err.code.is_empty() {
                err.code.clone()
            } else {
                "未知错误".to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str, label: &str) -> GateChoice {
        GateChoice {
            id: id.into(),
            label: label.into(),
            rule_prefixes: Vec::new(),
        }
    }

    #[test]
    fn high_risk_gate_splits_single_use_and_deny_from_broad_auto_allow() {
        let choices = vec![
            choice("allow_once", "批准一次"),
            choice("allow_for_task", "本任务内同类自动允许"),
            choice("allow_always", "始终允许"),
            choice("deny", "拒绝"),
        ];
        let groups = partition_gate_choices("high", &choices, Some("allow_for_task"));

        assert_eq!(groups.immediate.len(), 2);
        assert_eq!(groups.immediate[0].id, "allow_once");
        assert_eq!(groups.immediate[0].kind, BtnKind::Primary);
        assert_eq!(groups.immediate[1].id, "deny");
        assert_eq!(groups.immediate[1].kind, BtnKind::Danger);

        assert_eq!(groups.disclosure.len(), 2);
        assert_eq!(groups.disclosure[0].id, "allow_for_task");
        assert_eq!(groups.disclosure[0].kind, BtnKind::Secondary);
        assert!(groups.disclosure[0].scope_hint.is_some());
        assert_eq!(groups.disclosure[1].id, "allow_always");
        assert_eq!(groups.disclosure[1].kind, BtnKind::Secondary);
    }

    #[test]
    fn critical_risk_gate_never_highlights_broad_auto_allow_as_primary() {
        let choices = vec![
            choice("allow_for_task", ""),
            choice("allow_once", ""),
            choice("reject_once", ""),
        ];
        let groups = partition_gate_choices("critical", &choices, Some("allow_for_task"));

        assert_eq!(groups.immediate.len(), 2);
        assert_eq!(groups.immediate[0].id, "allow_once");
        assert_eq!(groups.immediate[0].label, "批准一次");
        assert_eq!(groups.immediate[0].kind, BtnKind::Primary);
        assert_eq!(groups.immediate[1].id, "reject_once");
        assert_eq!(groups.immediate[1].label, "拒绝");
        assert_eq!(groups.immediate[1].kind, BtnKind::Danger);

        assert_eq!(groups.disclosure.len(), 1);
        assert_eq!(groups.disclosure[0].id, "allow_for_task");
        assert_eq!(groups.disclosure[0].label, "本任务内同类自动允许");
        assert_eq!(groups.disclosure[0].kind, BtnKind::Secondary);
    }

    #[test]
    fn medium_risk_gate_keeps_broad_choice_secondary_not_primary() {
        let choices = vec![
            choice("allow_for_task", "本任务内同类自动允许"),
            choice("allow_once", "批准一次"),
            choice("deny", "拒绝"),
        ];
        let groups = partition_gate_choices("medium", &choices, None);

        assert!(groups.disclosure.is_empty());
        assert_eq!(groups.immediate[0].id, "allow_once");
        assert_eq!(groups.immediate[0].kind, BtnKind::Primary);
        let broad = groups
            .immediate
            .iter()
            .find(|c| c.id == "allow_for_task")
            .unwrap();
        assert_eq!(broad.kind, BtnKind::Secondary);
    }

    #[test]
    fn gate_choice_label_prefers_localized_server_label_and_falls_back_on_raw_enum() {
        assert_eq!(gate_choice_label("allow_once", None), "批准一次");
        assert_eq!(
            gate_choice_label("allow_once", Some("allow_once")),
            "批准一次"
        );
        assert_eq!(
            gate_choice_label("allow_once", Some("仅本次放行")),
            "仅本次放行"
        );
        assert_eq!(
            gate_choice_label("allow_for_task", None),
            "本任务内同类自动允许"
        );
        assert_eq!(gate_choice_label("deny", None), "拒绝");
        assert_eq!(
            format_gate_resolved_toast("allow_once", None),
            "门禁已裁决（批准一次）"
        );
        assert_eq!(
            format_gate_resolved_timeline("allow_once", Some("仅本次批准")),
            "选择：仅本次批准"
        );
    }

    #[test]
    fn mr_state_and_risk_class_lookups_return_chinese_labels() {
        assert_eq!(mr_state_label("opened"), "进行中");
        assert_eq!(mr_state_label("merged"), "已合并");
        assert_eq!(mr_state_label("closed"), "已关闭");
        assert_eq!(mr_state_label("locked"), "已锁定");

        assert_eq!(risk_class_label("high"), "高风险操作");
        assert_eq!(risk_class_label("critical"), "严重风险操作");
        assert_eq!(risk_class_label("medium"), "中风险操作");
        assert_eq!(risk_class_label("low"), "低风险操作");
    }

    #[test]
    fn format_rpc_error_maps_all_transport_codes_to_chinese() {
        use serde_json::json;

        let e_decode = RpcError::transport(
            "DECODE_ERROR",
            "RESPONSE_DECODE_FAILED",
            json!({"method": "system.health", "error": "eof"}),
        );
        assert_eq!(
            format_rpc_error(&e_decode),
            "system.health 响应解析失败: eof"
        );

        let e_closed = RpcError::transport("CLOSED", "CLIENT_CLOSED", serde_json::Value::Null);
        assert_eq!(format_rpc_error(&e_closed), "客户端已关闭");

        let e_worker = RpcError::transport("CLOSED", "WSS_WORKER_EXITED", serde_json::Value::Null);
        assert_eq!(format_rpc_error(&e_worker), "WSS 工作线程已退出");

        let e_uds = RpcError::transport(
            "BRIDGE_UNAVAILABLE",
            "UDS_NOT_CONNECTED",
            json!({"socket": "/tmp/ws.sock"}),
        );
        assert_eq!(
            format_rpc_error(&e_uds),
            "无法连接 Core Server (/tmp/ws.sock)"
        );

        let e_timeout =
            RpcError::transport("TIMEOUT", "REQUEST_TIMEOUT", json!({"method": "task.list"}));
        assert_eq!(format_rpc_error(&e_timeout), "请求 task.list 超时");

        let e_scheme =
            RpcError::transport("INVALID_URL", "INVALID_WS_SCHEME", serde_json::Value::Null);
        assert_eq!(
            format_rpc_error(&e_scheme),
            "地址必须以 wss:// 或 ws:// 开头"
        );

        let e_htu = RpcError::transport("INVALID_URL", "INVALID_DPOP_HTU", serde_json::Value::Null);
        assert_eq!(
            format_rpc_error(&e_htu),
            "无法从连接地址推导合法的 DPoP htu"
        );

        let e_step_up = RpcError::transport(
            "STEP_UP_FAILED",
            "EMPTY_STEP_UP_TOKEN",
            serde_json::Value::Null,
        );
        assert_eq!(format_rpc_error(&e_step_up), "auth.stepUp 返回空 token");

        let e_disc =
            RpcError::transport("DISCONNECTED", "WSS_DISCONNECTED", serde_json::Value::Null);
        assert_eq!(format_rpc_error(&e_disc), "WSS 连接已断开");

        assert_eq!(transport_kind_label("uds"), "本地 UDS");
        assert_eq!(transport_kind_label("wss"), "远程 WSS");
        assert_eq!(
            format_connection_error("TLS_KEY_CONFIG_ERROR"),
            "TLS/DPoP 密钥配置错误（敏感内容已隐藏）"
        );
        assert_eq!(
            format_connection_error("CA_PEM_PARSE_ERROR: bad pem"),
            "解析 CA PEM 失败: bad pem"
        );
        assert_eq!(
            format_connection_error("INVALID_CA_CERT: bad der"),
            "无效 CA 证书: bad der"
        );
        assert_eq!(
            format_connection_error("UDS_CONNECT_FAILED (/tmp/a.sock): refused"),
            "UDS 连接失败 (/tmp/a.sock): refused"
        );
    }

    #[test]
    fn policy_error_and_gitlab_token_source_map_to_localized_chinese() {
        assert_eq!(
            policy_add_rule_error_message("policy_prefix_bare_program", "raw"),
            "命令前缀需包含子命令，例如 cargo test 或 pnpm lint"
        );
        assert!(
            policy_add_rule_error_message("policy_prefix_flag_only", "raw").contains("参数标志")
        );
        assert!(policy_add_rule_error_message("policy_prefix_compound", "raw").contains("组合"));
        assert_eq!(gitlab_token_source_label("db"), "本机已保存配置");
        assert_eq!(gitlab_token_source_label("env"), "环境变量");
        assert_eq!(gitlab_token_source_label("none"), "未配置");
    }

    #[test]
    fn allow_workspace_choice_routes_to_disclosure_with_rule_prefixes() {
        let choices = vec![
            choice("allow_once", "批准一次"),
            GateChoice {
                id: "allow_workspace".into(),
                label: "当前工程内自动允许".into(),
                rule_prefixes: vec!["cargo test".into()],
            },
            choice("deny", "拒绝"),
        ];
        let groups = partition_gate_choices("medium", &choices, None);
        assert_eq!(groups.immediate.len(), 2);
        assert_eq!(groups.disclosure.len(), 1);
        assert_eq!(groups.disclosure[0].id, "allow_workspace");
        assert_eq!(groups.disclosure[0].rule_prefixes, vec!["cargo test"]);
    }

    #[test]
    fn format_verify_run_notice_returns_plain_chinese_without_raw_enums() {
        let cases = [
            ("passed", "", "验证已通过", "ok"),
            (
                "passed",
                "  all 12 tests ok ",
                "验证已通过：all 12 tests ok",
                "ok",
            ),
            ("none_configured", "", "未配置独立验证命令", "warn"),
            ("cancelled", "", "验证已取消", "warn"),
            ("cancelled", "用户中断", "验证已取消：用户中断", "warn"),
            ("failed", "", "验证未通过", "bad"),
            (
                "failed",
                "2 tests failed",
                "验证未通过：2 tests failed",
                "bad",
            ),
            ("unexpected_status", "", "验证未通过（未知结果）", "bad"),
            (
                "unexpected_status",
                "超时退出",
                "验证未通过：超时退出",
                "bad",
            ),
        ];

        for (status, summary, expected_msg, expected_tone) in cases {
            let (msg, tone) = format_verify_run_notice(status, summary);
            assert_eq!(msg, expected_msg);
            assert_eq!(tone, expected_tone);
            assert!(!msg.contains("passed"));
            assert!(!msg.contains("none_configured"));
            assert!(!msg.contains("cancelled"));
            assert!(!msg.contains("unexpected_status"));
        }
    }

    #[test]
    fn studio_validation_code_labels_are_localized_chinese() {
        for (code, expected) in [
            ("empty_graph", "空工作流"),
            ("invalid_max_parallel", "并发上限无效"),
            ("duplicate_node_id", "节点标识重复"),
            ("cycle_dependency", "循环依赖"),
            ("command_missing_command", "缺少执行命令"),
            ("unknown_future_code", "校验提示"),
        ] {
            assert_eq!(studio_validation_code_label(code), expected);
        }
    }

    #[test]
    fn studio_copy_constants_contain_no_raw_schema_keys_or_protocol_jargon() {
        let all_copy = [
            STUDIO_FIELD_TPL_SEARCH,
            STUDIO_FIELD_GRAPH_NAME,
            STUDIO_FIELD_MAX_PARALLEL,
            STUDIO_FIELD_NODE_TITLE,
            STUDIO_FIELD_NODE_ID,
            STUDIO_FIELD_NODE_ID_HINT,
            STUDIO_FIELD_NODE_KIND,
            STUDIO_FIELD_NODE_CWD,
            STUDIO_FIELD_NODE_TIMEOUT,
            STUDIO_FIELD_PROTECTED_PATHS,
            STUDIO_FIELD_NODE_GOAL,
            STUDIO_FIELD_NODE_NOTES,
            STUDIO_FIELD_VERIFY_COMMANDS,
            STUDIO_FIELD_DRIVER,
            STUDIO_FIELD_DRIVER_CUSTOM,
            STUDIO_FIELD_DRIVER_PLACEHOLDER,
            STUDIO_FIELD_AUTONOMY,
            STUDIO_FIELD_COMMAND,
            STUDIO_FIELD_FALLBACK_VERIFY,
            STUDIO_FIELD_FALLBACK_VERIFY_PLACEHOLDER,
            STUDIO_FIELD_COMMAND_ORDER_HINT,
            STUDIO_FIELD_MOBILE_PLATFORM,
            STUDIO_FIELD_MOBILE_ID_ANDROID,
            STUDIO_FIELD_MOBILE_ID_IOS,
            STUDIO_FIELD_MOBILE_ID_PLACEHOLDER,
            STUDIO_FIELD_MOBILE_BUILD,
            STUDIO_FIELD_MOBILE_STEPS,
            STUDIO_FIELD_GATE_GOAL,
            STUDIO_FIELD_GATE_HINT,
            STUDIO_FIELD_AUTO_RETRY,
            STUDIO_FIELD_ON_FAILURE,
            STUDIO_FIELD_ON_FAILURE_HINT,
            STUDIO_TOGGLE_OPTIONAL,
            STUDIO_MODAL_SAVE_CATEGORY,
            STUDIO_MODAL_SAVE_DESC,
            STUDIO_MODAL_SAVE_TAGS,
            STUDIO_MODAL_PUBLISH_NOTE,
            STUDIO_MODAL_LAUNCH_SUBTITLE,
            STUDIO_MODAL_LAUNCH_GOAL,
            STUDIO_MODAL_LAUNCH_CWD,
            STUDIO_MODAL_LAUNCH_VERIFY,
            STUDIO_MODAL_APPLY_SUBTITLE,
            STUDIO_MODAL_MERGE_SUBTITLE,
            STUDIO_DIAG_FOOTER_HINT,
        ];
        let banned = [
            "maxParallel",
            "nodeId",
            "timeoutSec",
            "protectedPaths",
            "verifyCommands",
            "verify_commands",
            "mobile_app_id",
            "mobile_build_command",
            "mobile_steps",
            "autoRetry",
            "onFailure",
            "approval_gate",
            "command.trim",
            "workflow.applySpec",
            "baseGraphVersion",
            "merge3",
            "expectedGraphVersion",
        ];
        for copy in all_copy {
            for token in banned {
                assert!(
                    !copy.contains(token),
                    "studio copy {copy:?} must not contain raw schema/protocol token {token:?}"
                );
            }
        }
    }

    #[test]
    fn format_gate_summary_strips_raw_risk_and_digest_clutter() {
        let raw = "风险等级 high · 推送到远程仓库属于外部可见动作，需要人工裁决 · 动作指纹 sha256:2e69f39";
        assert_eq!(
            format_gate_summary(raw, "high"),
            "推送到远程仓库属于外部可见动作，需要人工裁决"
        );
        assert_eq!(
            format_gate_summary("xcodebuild test -scheme Pay", "high"),
            "xcodebuild test -scheme Pay"
        );
        assert_eq!(
            format_gate_summary("风险等级 high · 动作指纹 sha256:abcdef", "high"),
            "该操作属于高风险动作，需要人工确认。"
        );
    }
}
