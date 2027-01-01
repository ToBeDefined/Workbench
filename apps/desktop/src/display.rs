use crate::types::GateChoice;
use crate::ui_kit::BtnKind;

pub fn is_high_risk_gate(risk_class: &str) -> bool {
    matches!(
        risk_class.trim().to_ascii_lowercase().as_str(),
        "high" | "critical"
    )
}

pub fn gate_risk_tone(risk_class: &str) -> &'static str {
    match risk_class.trim().to_ascii_lowercase().as_str() {
        "high" | "critical" => "bad",
        "medium" => "warn",
        _ => "accent",
    }
}

pub fn gate_risk_label(risk_class: &str) -> &'static str {
    match risk_class.trim().to_ascii_lowercase().as_str() {
        "critical" => "严重风险操作",
        "high" => "高风险操作",
        "medium" => "中风险操作",
        "low" => "低风险操作",
        _ => "需要人工审批",
    }
}

pub fn gate_choice_label(choice_id: &str) -> String {
    let trimmed = choice_id.trim();
    if trimmed.is_empty() {
        return "未知选择".to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "allow_once" | "allow" => "批准一次".to_string(),
        "allow_session" => "本任务内允许同类操作".to_string(),
        "allow_task" => "本任务内允许".to_string(),
        "allow_always" => "始终允许".to_string(),
        "approve" => "批准通过".to_string(),
        "confirm" => "确认".to_string(),
        "submit" => "提交输入".to_string(),
        "continue_more" => "追加预算继续".to_string(),
        "retry_node" => "重试节点".to_string(),
        "skip_node" => "跳过节点".to_string(),
        "provide_and_retry" => "补充命令后重验".to_string(),
        "accept_unverified" => "接受未验证交付".to_string(),
        "reject_once" | "reject" | "deny" | "deny_once" => "拒绝".to_string(),
        "cancel" => "取消".to_string(),
        "abort" => "终止任务".to_string(),
        "fail_workflow" => "标记失败并终止".to_string(),
        _ => trimmed.to_string(),
    }
}

pub fn gate_choice_display_label(choice: &GateChoice) -> String {
    let label = choice.label.trim();
    if !label.is_empty() {
        label.to_string()
    } else {
        gate_choice_label(&choice.id)
    }
}

pub fn is_deny_choice(choice: &GateChoice) -> bool {
    let id = choice.id.trim().to_ascii_lowercase();
    let label = choice.label.trim().to_ascii_lowercase();
    matches!(
        id.as_str(),
        "deny" | "deny_once" | "reject" | "reject_once" | "abort" | "fail_workflow" | "cancel"
    ) || id.contains("deny")
        || id.contains("reject")
        || id.contains("abort")
        || label.contains('拒')
        || label.contains("驳回")
        || label.contains("终止")
        || label.contains("deny")
        || label.contains("reject")
}

pub fn is_broader_allow_choice(choice: &GateChoice) -> bool {
    let id = choice.id.trim().to_ascii_lowercase();
    let label = choice.label.trim();
    if matches!(
        id.as_str(),
        "allow_session" | "allow_task" | "allow_always" | "allow_all" | "auto_allow"
    ) {
        return true;
    }
    if let Some(rest) = id.strip_prefix("allow_")
        && (rest.contains("session")
            || rest.contains("always")
            || rest.contains("task")
            || rest.contains("all")
            || rest.contains("auto"))
    {
        return true;
    }
    label.contains("同类")
        || label.contains("始终允许")
        || label.contains("永久允许")
        || label.contains("本任务内允许")
        || label.contains("自动允许")
}

pub fn is_single_use_allow_choice(choice: &GateChoice) -> bool {
    if is_deny_choice(choice) || is_broader_allow_choice(choice) {
        return false;
    }
    let id = choice.id.trim().to_ascii_lowercase();
    let label = choice.label.trim();
    matches!(
        id.as_str(),
        "allow_once"
            | "allow"
            | "approve"
            | "confirm"
            | "submit"
            | "provide_and_retry"
            | "continue_more"
            | "retry_node"
    ) || label.contains("批准一次")
        || label.contains("仅批准本次")
        || label.contains("允许一次")
}

pub fn gate_choice_btn_kind(choice: &GateChoice, index: usize, risk_class: &str) -> BtnKind {
    if is_deny_choice(choice) {
        return BtnKind::Danger;
    }
    if is_broader_allow_choice(choice) {
        return BtnKind::Secondary;
    }
    if is_single_use_allow_choice(choice) {
        return BtnKind::Primary;
    }
    if is_high_risk_gate(risk_class) {
        BtnKind::Secondary
    } else if index == 0 {
        BtnKind::Primary
    } else {
        BtnKind::Secondary
    }
}

pub fn normalize_gate_choices(
    choices: &[GateChoice],
    recommended: Option<&str>,
    risk_class: &str,
) -> Vec<GateChoice> {
    let mut out = choices.to_vec();
    if out.is_empty() {
        out = vec![
            GateChoice {
                id: "allow_once".into(),
                label: "批准一次".into(),
                rule_prefixes: Vec::new(),
            },
            GateChoice {
                id: "reject_once".into(),
                label: "拒绝".into(),
                rule_prefixes: Vec::new(),
            },
        ];
    }

    if is_high_risk_gate(risk_class)
        && let Some(pos) = out.iter().position(is_single_use_allow_choice)
    {
        if pos != 0 {
            let single = out.remove(pos);
            out.insert(0, single);
        }
        return out;
    }

    if let Some(rec) = recommended.filter(|r| !r.trim().is_empty())
        && let Some(pos) = out.iter().position(|c| c.id == rec || c.label == rec)
        && (!is_broader_allow_choice(&out[pos]) || !is_high_risk_gate(risk_class))
    {
        let rc = out.remove(pos);
        out.insert(0, rc);
    }
    out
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

pub fn format_gate_meta(revision: i64, action_digest: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if revision > 0 {
        parts.push(format!("版本 {revision}"));
    }
    let digest = action_digest.trim();
    if !digest.is_empty() {
        let short_hash: String = digest
            .strip_prefix("sha256:")
            .unwrap_or(digest)
            .chars()
            .take(8)
            .collect();
        if !short_hash.is_empty() {
            parts.push(format!("校验摘要 {short_hash}"));
        }
    }
    parts.join(" · ")
}

pub fn mr_state_label(state: &str) -> String {
    let trimmed = state.trim();
    if trimmed.is_empty() {
        return "未知状态".to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "opened" => "进行中".to_string(),
        "merged" => "已合并".to_string(),
        "closed" => "已关闭".to_string(),
        "locked" => "已锁定".to_string(),
        _ => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str, label: &str) -> GateChoice {
        GateChoice {
            id: id.to_string(),
            label: label.to_string(),
            rule_prefixes: Vec::new(),
        }
    }

    #[test]
    fn high_risk_gate_cta_semantics_assign_primary_only_to_single_use() {
        let allow_once = choice("allow_once", "批准一次");
        let allow_session = choice("allow_session", "本任务内允许同类低风险操作");
        let reject = choice("reject_once", "拒绝");

        for risk in ["high", "critical"] {
            assert_eq!(gate_choice_btn_kind(&allow_once, 0, risk), BtnKind::Primary);
            assert_eq!(
                gate_choice_btn_kind(&allow_session, 1, risk),
                BtnKind::Secondary
            );
            assert_eq!(gate_choice_btn_kind(&reject, 2, risk), BtnKind::Danger);

            // Even if broader auto-allow appears at index 0, it must stay Secondary
            assert_eq!(
                gate_choice_btn_kind(&allow_session, 0, risk),
                BtnKind::Secondary
            );
            // Single-use approval remains Primary even if not at index 0
            assert_eq!(gate_choice_btn_kind(&allow_once, 1, risk), BtnKind::Primary);
        }
    }

    #[test]
    fn normalize_gate_choices_promotes_single_use_on_high_risk() {
        let choices = vec![
            choice("allow_session", "本任务内允许同类操作"),
            choice("allow_once", "批准一次"),
            choice("reject_once", "拒绝"),
        ];
        let normalized = normalize_gate_choices(&choices, Some("allow_session"), "high");
        assert_eq!(normalized[0].id, "allow_once");
        assert_eq!(normalized[1].id, "allow_session");
        assert_eq!(normalized[2].id, "reject_once");
    }

    #[test]
    fn gate_choice_label_maps_known_and_unknown_fallbacks() {
        assert_eq!(gate_choice_label("allow_once"), "批准一次");
        assert_eq!(gate_choice_label("allow_session"), "本任务内允许同类操作");
        assert_eq!(gate_choice_label("allow_task"), "本任务内允许");
        assert_eq!(gate_choice_label("allow_always"), "始终允许");
        assert_eq!(gate_choice_label("reject_once"), "拒绝");
        assert_eq!(gate_choice_label("deny"), "拒绝");
        assert_eq!(gate_choice_label("abort"), "终止任务");
        assert_eq!(gate_choice_label(""), "未知选择");
        assert_eq!(
            gate_choice_label("custom_future_choice"),
            "custom_future_choice"
        );
    }

    #[test]
    fn mr_state_label_maps_known_and_unknown_fallbacks() {
        assert_eq!(mr_state_label("opened"), "进行中");
        assert_eq!(mr_state_label("merged"), "已合并");
        assert_eq!(mr_state_label("closed"), "已关闭");
        assert_eq!(mr_state_label("OPENED"), "进行中");
        assert_eq!(mr_state_label(""), "未知状态");
        assert_eq!(mr_state_label("archived"), "archived");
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

    #[test]
    fn format_gate_meta_builds_compact_secondary_metadata() {
        assert_eq!(
            format_gate_meta(3, "sha256:abcdef1234567890"),
            "版本 3 · 校验摘要 abcdef12"
        );
        assert_eq!(format_gate_meta(1, ""), "版本 1");
        assert_eq!(format_gate_meta(0, ""), "");
    }
}
