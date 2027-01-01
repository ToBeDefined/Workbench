use crate::rpc::RpcError;
use crate::types::GateChoice;
use crate::ui_kit::BtnKind;

pub const STATUS_LOCAL_CONNECTED: &str = "本地服务已连接";
pub const STATUS_REMOTE_CONNECTED: &str = "远程服务已连接";
pub const STATUS_CONNECTING: &str = "正在连接本地服务…";
pub const STATUS_SHORTCUTS: &str = "⌘K 快速派发 · ⌘B 侧栏 · ⌘N 新建任务";

pub const STEER_INPUT_PLACEHOLDER: &str = "给 Agent 输入补充指令或纠偏…";
pub const TASK_GOAL_PLACEHOLDER: &str = "输入任务目标：背景、约束、验收标准…";

pub const POOL_IMPORT_HEADING: &str = "导入本地工程目录到并行池";
pub const POOL_PATH_PLACEHOLDER: &str = "输入本地工程目录路径，例如 ~/workspace/my-project";
pub const POOL_IMPORT_EMPTY_NOTICE: &str = "请输入要导入的本地工程目录路径";
pub const WORKFLOW_SCHEME_PLACEHOLDER: &str = "例如 MyApp";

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
            },
            GateChoice {
                id: "deny".into(),
                label: "拒绝".into(),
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
                });
            } else if is_broad_auto_allow(&ch.id, &label) {
                let hint = gate_choice_scope_hint(&ch.id);
                disclosure.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Secondary,
                    scope_hint: Some(hint),
                });
            } else if is_single_use_allow(&ch.id, &label) && single_allow.is_none() {
                single_allow = Some(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Primary,
                    scope_hint: None,
                });
            } else {
                others.push(GateChoiceAction {
                    id: ch.id,
                    label,
                    kind: BtnKind::Secondary,
                    scope_hint: None,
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
