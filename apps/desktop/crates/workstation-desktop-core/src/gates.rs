use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GatePendingAction {
    pub gate_id: String,
    pub choice: String,
    pub digest: String,
    pub revision: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateResolvePayload {
    pub gate_id: String,
    pub choice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl GateResolvePayload {
    pub fn to_rpc_value(&self) -> Value {
        let mut p = json!({
            "gateId": self.gate_id,
            "choice": self.choice,
        });
        if let Some(d) = &self.action_digest {
            p["actionDigest"] = json!(d);
        }
        if let Some(rev) = self.expected_revision {
            p["expectedRevision"] = json!(rev);
        }
        if let Some(note) = &self.note {
            p["note"] = json!(note);
        }
        p
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateNoticeTone {
    Ok,
    Warn,
    Bad,
}

impl GateNoticeTone {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Bad => "bad",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateResolveError {
    Rpc {
        code: String,
        message: String,
        display: String,
    },
    Task(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GateResolveInputMeta {
    pub kind: String,
    pub is_secret: Option<bool>,
    pub prefill: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GateState {
    pub busy_gate: String,
    pub pending_gate: Option<GatePendingAction>,
    pub step_up_open: bool,
    pub step_up_busy: bool,
    pub step_up_code: String,
    pub step_up_error: String,
    pub gate_input_error_id: String,
    pub gate_input_error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateIntent {
    Resolve {
        gate_id: String,
        choice: String,
        digest: String,
        revision: i64,
        note: String,
        has_transport: bool,
        input_meta: Option<GateResolveInputMeta>,
    },
    SubmitStepUp {
        has_transport: bool,
    },
    DismissStepUp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateEvent {
    Intent(GateIntent),
    ResolveFinished {
        gate_id: String,
        choice: String,
        digest: String,
        revision: i64,
        note: Option<String>,
        success_notice: String,
        result: Result<(), GateResolveError>,
    },
    StepUpFinished(Result<Vec<String>, GateStepUpError>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateStepUpError {
    Rpc(String),
    Task(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateEffect {
    CallResolveRpc {
        payload: GateResolvePayload,
    },
    CallStepUpRpc {
        code: String,
    },
    ClearGateNote {
        gate_id: String,
    },
    SetNotice {
        message: String,
        tone: GateNoticeTone,
    },
    RefreshAfterResolve,
    SetActiveScopes(String),
    RetryPendingGate(GatePendingAction),
}

pub fn is_valid_totp_code(code: &str) -> bool {
    let trimmed = code.trim();
    trimmed.len() == 6 && trimmed.chars().all(|c| c.is_ascii_digit())
}

pub fn is_step_up_required_error(code: &str, message: &str) -> bool {
    let msg = format!("{code} {message}").to_lowercase();
    msg.contains("step_up") || msg.contains("step-up") || msg.contains("elevated")
}

pub fn is_input_bearing_gate_kind(kind: &str) -> bool {
    matches!(kind, "input_request" | "verify_required")
}

pub fn is_input_submit_choice(kind: &str, choice: &str) -> bool {
    match kind {
        "input_request" => matches!(choice, "submit" | "allow_once" | "confirm"),
        "verify_required" => choice == "provide_and_retry",
        _ => false,
    }
}

pub fn has_non_empty_verify_command(note: &str) -> bool {
    note.lines()
        .flat_map(|line| line.split(';'))
        .any(|cmd| !cmd.trim().is_empty())
}

pub fn validate_gate_resolve_input(
    kind: &str,
    choice: &str,
    note: &str,
    is_secret: Option<bool>,
    prefill: Option<&str>,
) -> Result<(), &'static str> {
    if kind == "input_request" && is_input_submit_choice(kind, choice) {
        let has_non_secret_prefill =
            is_secret != Some(true) && prefill.is_some_and(|p| !p.trim().is_empty());
        if note.trim().is_empty() && !has_non_secret_prefill {
            return Err(if is_secret == Some(true) {
                "敏感输入不能为空，请填写后再提交"
            } else {
                "输入内容不能为空，请填写后再提交"
            });
        }
    }
    if kind == "verify_required"
        && choice == "provide_and_retry"
        && !has_non_empty_verify_command(note)
    {
        return Err("请至少填写一条非空验收命令后再重验");
    }
    Ok(())
}

pub fn build_resolve_payload(
    gate_id: &str,
    choice: &str,
    digest: &str,
    revision: i64,
    note: &str,
) -> GateResolvePayload {
    GateResolvePayload {
        gate_id: gate_id.to_string(),
        choice: choice.to_string(),
        action_digest: (!digest.is_empty()).then(|| digest.to_string()),
        expected_revision: (revision > 0).then_some(revision),
        note: (!note.trim().is_empty()).then(|| note.to_string()),
    }
}

pub fn reduce_gate(state: &mut GateState, event: GateEvent) -> Vec<GateEffect> {
    match event {
        GateEvent::Intent(GateIntent::Resolve {
            gate_id,
            choice,
            digest,
            revision,
            note,
            has_transport,
            input_meta,
        }) => {
            if let Some(meta) = &input_meta
                && let Err(msg) = validate_gate_resolve_input(
                    &meta.kind,
                    &choice,
                    &note,
                    meta.is_secret,
                    meta.prefill.as_deref(),
                )
            {
                state.busy_gate.clear();
                state.gate_input_error_id = gate_id;
                state.gate_input_error = msg.to_string();
                return vec![GateEffect::SetNotice {
                    message: msg.to_string(),
                    tone: GateNoticeTone::Warn,
                }];
            }
            if state.gate_input_error_id == gate_id {
                state.gate_input_error_id.clear();
                state.gate_input_error.clear();
            }
            if !has_transport {
                state.busy_gate.clear();
                return Vec::new();
            }
            state.busy_gate = gate_id.clone();
            let payload = build_resolve_payload(&gate_id, &choice, &digest, revision, &note);
            vec![GateEffect::CallResolveRpc { payload }]
        }
        GateEvent::ResolveFinished {
            gate_id,
            choice,
            digest,
            revision,
            note,
            success_notice,
            result,
        } => {
            state.busy_gate.clear();
            match result {
                Ok(()) => {
                    if state.gate_input_error_id == gate_id {
                        state.gate_input_error_id.clear();
                        state.gate_input_error.clear();
                    }
                    vec![
                        GateEffect::ClearGateNote { gate_id },
                        GateEffect::SetNotice {
                            message: success_notice,
                            tone: GateNoticeTone::Ok,
                        },
                        GateEffect::RefreshAfterResolve,
                    ]
                }
                Err(GateResolveError::Rpc {
                    code,
                    message,
                    display,
                }) => {
                    if is_step_up_required_error(&code, &message) {
                        state.pending_gate = Some(GatePendingAction {
                            gate_id,
                            choice,
                            digest,
                            revision,
                            note,
                        });
                        state.step_up_code.clear();
                        state.step_up_error.clear();
                        state.step_up_open = true;
                        vec![GateEffect::SetNotice {
                            message: "远程高危门禁需 TOTP 二次提权，请输入 6 位验证码".to_string(),
                            tone: GateNoticeTone::Warn,
                        }]
                    } else {
                        vec![GateEffect::SetNotice {
                            message: format!("门禁裁决失败: {display}"),
                            tone: GateNoticeTone::Bad,
                        }]
                    }
                }
                Err(GateResolveError::Task(err)) => vec![GateEffect::SetNotice {
                    message: format!("门禁任务异常: {err}"),
                    tone: GateNoticeTone::Bad,
                }],
            }
        }
        GateEvent::Intent(GateIntent::SubmitStepUp { has_transport }) => {
            let code = state.step_up_code.trim().to_string();
            if !is_valid_totp_code(&code) {
                state.step_up_error = "请输入 6 位数字 TOTP 验证码".to_string();
                return Vec::new();
            }
            if state.step_up_busy {
                return Vec::new();
            }
            if !has_transport {
                state.step_up_error = "当前无活动连接".to_string();
                return Vec::new();
            }
            state.step_up_busy = true;
            state.step_up_error.clear();
            vec![GateEffect::CallStepUpRpc { code }]
        }
        GateEvent::StepUpFinished(result) => {
            state.step_up_busy = false;
            match result {
                Ok(scopes) => {
                    state.step_up_open = false;
                    let mut effects = Vec::new();
                    if !scopes.is_empty() {
                        effects.push(GateEffect::SetActiveScopes(scopes.join(", ")));
                    }
                    effects.push(GateEffect::SetNotice {
                        message: "提权成功（5 分钟有效），正在重试刚才的门禁操作…".to_string(),
                        tone: GateNoticeTone::Ok,
                    });
                    if let Some(pending) = state.pending_gate.take() {
                        effects.push(GateEffect::RetryPendingGate(pending));
                    }
                    effects
                }
                Err(GateStepUpError::Rpc(err)) => {
                    state.step_up_error = format!("提权失败（TOTP 错误或服务器未配置密钥）: {err}");
                    Vec::new()
                }
                Err(GateStepUpError::Task(err)) => {
                    state.step_up_error = format!("提权异常: {err}");
                    Vec::new()
                }
            }
        }
        GateEvent::Intent(GateIntent::DismissStepUp) => {
            state.step_up_open = false;
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_resolve_payload_omits_empty_optional_fields() {
        let p = build_resolve_payload("g1", "approve", "", 0, "   ");
        assert_eq!(p.action_digest, None);
        assert_eq!(p.expected_revision, None);
        assert_eq!(p.note, None);
        assert_eq!(
            p.to_rpc_value(),
            json!({ "gateId": "g1", "choice": "approve" })
        );

        let full = build_resolve_payload("g2", "reject", "sha256:abc", 4, "looks risky");
        assert_eq!(
            full.to_rpc_value(),
            json!({
                "gateId": "g2",
                "choice": "reject",
                "actionDigest": "sha256:abc",
                "expectedRevision": 4,
                "note": "looks risky"
            })
        );
    }

    #[test]
    fn resolve_success_clears_busy_note_and_requests_refresh() {
        let mut st = GateState::default();
        let fx = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::Resolve {
                gate_id: "g1".into(),
                choice: "approve".into(),
                digest: "d1".into(),
                revision: 2,
                note: "ok".into(),
                has_transport: true,
                input_meta: None,
            }),
        );
        assert_eq!(st.busy_gate, "g1");
        assert_eq!(fx.len(), 1);
        assert!(matches!(fx[0], GateEffect::CallResolveRpc { .. }));

        let fx2 = reduce_gate(
            &mut st,
            GateEvent::ResolveFinished {
                gate_id: "g1".into(),
                choice: "approve".into(),
                digest: "d1".into(),
                revision: 2,
                note: Some("ok".into()),
                success_notice: "已批准".into(),
                result: Ok(()),
            },
        );
        assert!(st.busy_gate.is_empty());
        assert_eq!(
            fx2,
            vec![
                GateEffect::ClearGateNote {
                    gate_id: "g1".into()
                },
                GateEffect::SetNotice {
                    message: "已批准".into(),
                    tone: GateNoticeTone::Ok,
                },
                GateEffect::RefreshAfterResolve,
            ]
        );
    }

    #[test]
    fn step_up_required_error_queues_pending_gate_and_retries_after_totp() {
        let mut st = GateState {
            busy_gate: "g9".into(),
            step_up_code: "old".into(),
            step_up_error: "prev".into(),
            ..Default::default()
        };
        let fx = reduce_gate(
            &mut st,
            GateEvent::ResolveFinished {
                gate_id: "g9".into(),
                choice: "approve".into(),
                digest: "dig".into(),
                revision: 7,
                note: Some("entered-value".into()),
                success_notice: String::new(),
                result: Err(GateResolveError::Rpc {
                    code: "STEP_UP_REQUIRED".into(),
                    message: "elevated scope needed".into(),
                    display: "STEP_UP_REQUIRED".into(),
                }),
            },
        );
        assert!(st.busy_gate.is_empty());
        assert!(st.step_up_open);
        assert!(st.step_up_code.is_empty());
        assert!(st.step_up_error.is_empty());
        assert_eq!(
            st.pending_gate,
            Some(GatePendingAction {
                gate_id: "g9".into(),
                choice: "approve".into(),
                digest: "dig".into(),
                revision: 7,
                note: Some("entered-value".into()),
            })
        );
        assert!(matches!(
            fx.as_slice(),
            [GateEffect::SetNotice {
                tone: GateNoticeTone::Warn,
                ..
            }]
        ));

        // Invalid TOTP code is rejected before RPC
        st.step_up_code = "12ab56".into();
        let fx_bad = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::SubmitStepUp {
                has_transport: true,
            }),
        );
        assert!(fx_bad.is_empty());
        assert!(!st.step_up_busy);
        assert!(st.step_up_error.contains("6 位数字"));

        // Valid TOTP dispatches step-up RPC
        st.step_up_code = " 123456 ".into();
        let fx_sub = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::SubmitStepUp {
                has_transport: true,
            }),
        );
        assert!(st.step_up_busy);
        assert!(st.step_up_error.is_empty());
        assert_eq!(
            fx_sub,
            vec![GateEffect::CallStepUpRpc {
                code: "123456".into()
            }]
        );

        // Step-up success closes modal, updates scopes, and retries pending gate
        let fx_ok = reduce_gate(
            &mut st,
            GateEvent::StepUpFinished(Ok(vec!["read".into(), "elevated".into()])),
        );
        assert!(!st.step_up_busy);
        assert!(!st.step_up_open);
        assert!(st.pending_gate.is_none());
        assert_eq!(
            fx_ok,
            vec![
                GateEffect::SetActiveScopes("read, elevated".into()),
                GateEffect::SetNotice {
                    message: "提权成功（5 分钟有效），正在重试刚才的门禁操作…".into(),
                    tone: GateNoticeTone::Ok,
                },
                GateEffect::RetryPendingGate(GatePendingAction {
                    gate_id: "g9".into(),
                    choice: "approve".into(),
                    digest: "dig".into(),
                    revision: 7,
                    note: Some("entered-value".into()),
                }),
            ]
        );
    }

    #[test]
    fn step_up_without_transport_sets_error() {
        let mut st = GateState {
            step_up_code: "654321".into(),
            ..Default::default()
        };
        let fx = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::SubmitStepUp {
                has_transport: false,
            }),
        );
        assert!(fx.is_empty());
        assert!(!st.step_up_busy);
        assert_eq!(st.step_up_error, "当前无活动连接");
    }

    #[test]
    fn resolve_without_transport_clears_busy_gate_and_emits_no_effects() {
        let mut st = GateState {
            busy_gate: "g_old".into(),
            ..Default::default()
        };
        let fx = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::Resolve {
                gate_id: "g1".into(),
                choice: "approve".into(),
                digest: String::new(),
                revision: 1,
                note: String::new(),
                has_transport: false,
                input_meta: None,
            }),
        );
        assert!(fx.is_empty());
        assert!(st.busy_gate.is_empty());
    }

    #[test]
    fn resolve_non_step_up_rpc_and_task_errors_emit_bad_notices() {
        let mut st = GateState {
            busy_gate: "g2".into(),
            ..Default::default()
        };
        let fx_rpc = reduce_gate(
            &mut st,
            GateEvent::ResolveFinished {
                gate_id: "g2".into(),
                choice: "reject".into(),
                digest: String::new(),
                revision: 1,
                note: None,
                success_notice: String::new(),
                result: Err(GateResolveError::Rpc {
                    code: "CONFLICT".into(),
                    message: "stale revision".into(),
                    display: "stale revision".into(),
                }),
            },
        );
        assert!(st.busy_gate.is_empty());
        assert!(!st.step_up_open);
        assert_eq!(
            fx_rpc,
            vec![GateEffect::SetNotice {
                message: "门禁裁决失败: stale revision".into(),
                tone: GateNoticeTone::Bad,
            }]
        );

        st.busy_gate = "g3".into();
        let fx_task = reduce_gate(
            &mut st,
            GateEvent::ResolveFinished {
                gate_id: "g3".into(),
                choice: "approve".into(),
                digest: String::new(),
                revision: 2,
                note: None,
                success_notice: String::new(),
                result: Err(GateResolveError::Task("join cancelled".into())),
            },
        );
        assert!(st.busy_gate.is_empty());
        assert_eq!(
            fx_task,
            vec![GateEffect::SetNotice {
                message: "门禁任务异常: join cancelled".into(),
                tone: GateNoticeTone::Bad,
            }]
        );
    }

    #[test]
    fn step_up_busy_guard_errors_and_dismiss_behavior() {
        let mut st = GateState {
            step_up_open: true,
            step_up_busy: true,
            step_up_code: "123456".into(),
            ..Default::default()
        };

        // Busy guard ignores duplicate submit
        let fx_busy = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::SubmitStepUp {
                has_transport: true,
            }),
        );
        assert!(fx_busy.is_empty());
        assert!(st.step_up_busy);

        // Step-up RPC error clears busy, keeps modal open, sets error
        let fx_rpc_err = reduce_gate(
            &mut st,
            GateEvent::StepUpFinished(Err(GateStepUpError::Rpc("invalid totp".into()))),
        );
        assert!(fx_rpc_err.is_empty());
        assert!(!st.step_up_busy);
        assert!(st.step_up_open);
        assert_eq!(
            st.step_up_error,
            "提权失败（TOTP 错误或服务器未配置密钥）: invalid totp"
        );

        // Step-up Task error clears busy, sets task error
        st.step_up_busy = true;
        let fx_task_err = reduce_gate(
            &mut st,
            GateEvent::StepUpFinished(Err(GateStepUpError::Task("worker crashed".into()))),
        );
        assert!(fx_task_err.is_empty());
        assert!(!st.step_up_busy);
        assert_eq!(st.step_up_error, "提权异常: worker crashed");

        // DismissStepUp closes modal
        let fx_dismiss = reduce_gate(&mut st, GateEvent::Intent(GateIntent::DismissStepUp));
        assert!(fx_dismiss.is_empty());
        assert!(!st.step_up_open);
    }

    #[test]
    fn input_bearing_gate_resolve_blocks_empty_note_and_sets_inline_error() {
        let mut st = GateState::default();
        let fx = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::Resolve {
                gate_id: "g_sec".into(),
                choice: "submit".into(),
                digest: "d1".into(),
                revision: 1,
                note: "   ".into(),
                has_transport: true,
                input_meta: Some(GateResolveInputMeta {
                    kind: "input_request".into(),
                    is_secret: Some(true),
                    prefill: None,
                }),
            }),
        );
        assert!(st.busy_gate.is_empty());
        assert_eq!(st.gate_input_error_id, "g_sec");
        assert!(!st.gate_input_error.is_empty());
        assert_eq!(
            fx,
            vec![GateEffect::SetNotice {
                message: "敏感输入不能为空，请填写后再提交".into(),
                tone: GateNoticeTone::Warn,
            }]
        );

        // Non-empty note clears inline error and emits CallResolveRpc.
        let fx_ok = reduce_gate(
            &mut st,
            GateEvent::Intent(GateIntent::Resolve {
                gate_id: "g_sec".into(),
                choice: "submit".into(),
                digest: "d1".into(),
                revision: 1,
                note: "real-secret".into(),
                has_transport: true,
                input_meta: Some(GateResolveInputMeta {
                    kind: "input_request".into(),
                    is_secret: Some(true),
                    prefill: None,
                }),
            }),
        );
        assert_eq!(st.busy_gate, "g_sec");
        assert!(st.gate_input_error_id.is_empty());
        assert!(st.gate_input_error.is_empty());
        assert!(matches!(
            fx_ok.as_slice(),
            [GateEffect::CallResolveRpc { .. }]
        ));
    }

    #[test]
    fn input_bearing_gate_prefill_and_verify_required_validation_rules() {
        // Non-secret input_request with non-empty prefill allows blank note.
        assert!(validate_gate_resolve_input(
            "input_request",
            "submit",
            "",
            Some(false),
            Some("v1.0.0"),
        )
        .is_ok());

        // Non-secret input_request without prefill blocks blank note on submit choices, allows cancel.
        assert!(
            validate_gate_resolve_input("input_request", "submit", " ", Some(false), None).is_err()
        );
        assert!(
            validate_gate_resolve_input("input_request", "cancel", "", Some(true), None).is_ok()
        );

        // verify_required provide_and_retry requires at least one non-empty command line.
        assert!(
            validate_gate_resolve_input(
                "verify_required",
                "provide_and_retry",
                " ; \n  ",
                None,
                None,
            )
            .is_err()
        );
        assert!(
            validate_gate_resolve_input(
                "verify_required",
                "provide_and_retry",
                "cargo test",
                None,
                None,
            )
            .is_ok()
        );
        assert!(validate_gate_resolve_input("verify_required", "abort", "", None, None).is_ok());
    }
}
