use super::helpers::{
    build_choices_from_acp, command_sig, is_allow_choice, pick_acp_option, pick_omp_option, short6,
    worst_policy_decision_with_rules,
};
use super::{Clock, Supervisor, TaskRuntime};
use crate::AppState;
use crate::drivers::UiResponder;
use crate::types::*;
use crate::verify;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;
use workstation_application::policy;
use workstation_application::supervisor_policy;

impl Supervisor {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_ui_request(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        responder: &UiResponder,
        rt: &Arc<TaskRuntime>,
        id: String,
        method: &str,
        params: Value,
    ) {
        let mut gate_rx = self.gate_tx.subscribe();
        let mut uctx = UiRequestContext {
            state,
            task_id,
            responder,
            rt,
            gate_rx: &mut gate_rx,
        };
        if method == "acp_fs_write" {
            self.handle_acp_fs_write(&mut uctx, &params).await;
            return;
        }
        if method == "acp_permission" {
            self.handle_acp_permission(&mut uctx, &params).await;
            return;
        }
        if self
            .handle_omp_notification(state, task_id, method, &params)
            .await
        {
            return;
        }
        if method == "form" || method == "ask" {
            self.handle_auto_cancelled_dialog(state, task_id, responder, &id, method, &params)
                .await;
            return;
        }

        let approval_flag = params.get("approval").and_then(Value::as_bool);
        let options: Vec<String> = params
            .get("options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| params.get("message").and_then(Value::as_str))
            .unwrap_or("确认请求")
            .to_string();
        let summary = params
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| params.get("description").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let command = params.get("command").and_then(Value::as_str).unwrap_or("");
        let timeout_ms = params
            .get("timeout")
            .and_then(Value::as_i64)
            .filter(|t| *t > 0)
            .map(|t| {
                (t as u64)
                    .saturating_sub(250)
                    .max(1_000)
                    .min(self.gate_timeout_ms)
            })
            .unwrap_or(self.gate_timeout_ms);

        let meta = OmpDialogMeta {
            id: &id,
            method,
            params: &params,
            title: &title,
            summary: &summary,
            command,
            options: &options,
            timeout_ms,
        };

        if supervisor_policy::classify_ui_dialog_is_permission(
            method,
            approval_flag,
            command,
            &options,
        ) {
            self.handle_omp_permission(&mut uctx, &meta).await;
            return;
        }
        if method == "input" || method == "editor" {
            self.handle_input_or_editor_dialog(&mut uctx, &meta).await;
            return;
        }
        if method == "select"
            && !options.is_empty()
            && self.handle_select_dialog(&mut uctx, &meta).await
        {
            return;
        }

        // Fallback: never leave an unknown interactive dialog hanging forever without a protocol-valid reply.
        responder.reply_ui(&id, json!({ "cancelled": true }));
    }

    async fn emit_task_event(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        kind: &str,
        payload: Value,
    ) {
        state
            .store
            .append_event(Some(task_id.to_string()), None, kind, payload)
            .await
            .ok();
    }

    async fn handle_acp_fs_write(&self, uctx: &mut UiRequestContext<'_>, params: &Value) {
        let state = uctx.state;
        let task_id = uctx.task_id;
        let responder = uctx.responder;
        let rt = uctx.rt;

        let raw_id = params.get("rawId").cloned().unwrap_or(Value::Null);
        let p = params.get("path").and_then(Value::as_str).unwrap_or("");
        let content = params.get("content").and_then(Value::as_str).unwrap_or("");
        let task_opt = state.store.get_task(task_id).await.ok().flatten();
        if let Some(t) = &task_opt
            && supervisor_policy::is_plan_write_blocked(t.plan_mode, t.plan_phase.as_deref())
        {
            self.emit_task_event(
                state,
                task_id,
                "plan_mode_write_blocked",
                json!({ "path": p, "planPhase": t.plan_phase }),
            )
            .await;
            responder.reply_acp_error(
                raw_id.clone(),
                -32001,
                "read-only plan mode: file writes are blocked until the plan is approved",
            );
            return;
        }
        let abs_p = if PathBuf::from(p).is_absolute() {
            PathBuf::from(p)
        } else {
            task_opt
                .as_ref()
                .map(|t| PathBuf::from(&t.effective_cwd).join(p))
                .unwrap_or_else(|| PathBuf::from(p))
        };
        let p_abs_str = abs_p.to_string_lossy().into_owned();
        enum AutoWriteOutcome {
            Written,
            WriteError(String),
            NeedsGate { is_prot_or_out: bool },
        }
        let auto_outcome = if let Some(task) = &task_opt {
            let eff_cwd = task.effective_cwd.clone();
            let protected_paths = task.protected_paths.clone();
            let p_abs_clone = p_abs_str.clone();
            let content_owned = content.to_string();
            tokio::task::spawn_blocking(move || {
                if let Ok(resolved) =
                    crate::drivers::resolve_write_path_in_workspace(&eff_cwd, &p_abs_clone)
                {
                    let base =
                        std::fs::canonicalize(&eff_cwd).unwrap_or_else(|_| PathBuf::from(&eff_cwd));
                    let rel_s = resolved
                        .strip_prefix(&base)
                        .unwrap_or(&resolved)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let is_prot = protected_paths.iter().any(|rel| {
                        let r = rel.trim_start_matches("./").replace('\\', "/");
                        rel_s == r || rel_s.ends_with(&format!("/{}", r))
                    });
                    if !is_prot {
                        if let Some(parent) = resolved.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        return match std::fs::write(&resolved, &content_owned) {
                            Ok(()) => AutoWriteOutcome::Written,
                            Err(e) => AutoWriteOutcome::WriteError(e.to_string()),
                        };
                    }
                    AutoWriteOutcome::NeedsGate {
                        is_prot_or_out: false,
                    }
                } else {
                    AutoWriteOutcome::NeedsGate {
                        is_prot_or_out: true,
                    }
                }
            })
            .await
            .unwrap_or(AutoWriteOutcome::NeedsGate {
                is_prot_or_out: true,
            })
        } else {
            AutoWriteOutcome::NeedsGate {
                is_prot_or_out: true,
            }
        };
        let is_prot_or_out = match auto_outcome {
            AutoWriteOutcome::Written => {
                responder.reply_acp(raw_id.clone(), json!({}));
                return;
            }
            AutoWriteOutcome::WriteError(e) => {
                responder.reply_acp_error(raw_id.clone(), -32003, &format!("write failed: {}", e));
                return;
            }
            AutoWriteOutcome::NeedsGate { is_prot_or_out } => is_prot_or_out,
        };
        let summary_txt = if is_prot_or_out {
            format!(
                "目标位于工作区外或敏感目录：{}\n字节数：{}",
                p_abs_str,
                content.len()
            )
        } else {
            format!(
                "目标属于受保护文件（测试/验收脚本等）：{}\n字节数：{}",
                p_abs_str,
                content.len()
            )
        };
        let title_txt = if is_prot_or_out {
            "允许写入工作区外/敏感位置文件？"
        } else {
            "允许修改受保护文件？"
        };
        let (g, _) = match state
            .store
            .create_gate(
                Some(task_id.to_string()),
                "permission",
                title_txt,
                &summary_txt,
                "high",
                &json!({
                    "kind": "file_write",
                    "path": p_abs_str,
                    "bytes": content.len(),
                    "contentDigest": crate::types::action_digest(&json!(content))
                }),
                vec![
                    GateChoice {
                        id: "allow_once".into(),
                        label: "批准一次".into(),
                    },
                    GateChoice {
                        id: "reject_once".into(),
                        label: "拒绝".into(),
                    },
                ],
                Some("reject_once".into()),
                json!({ "path": p_abs_str, "content": content }),
                None,
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                responder.reply_acp_error(
                    raw_id.clone(),
                    -32603,
                    &format!("cannot create approval gate: {}", e.message),
                );
                return;
            }
        };
        state.hub.publish_push(
            "overview",
            json!({ "reason": "gate_opened", "gateId": g.id }),
        );
        match wait_gate_choice(
            state,
            &g.id,
            uctx.gate_rx,
            rt,
            self.gate_timeout_ms,
            self.clock.as_ref(),
        )
        .await
        {
            Some(res)
                if matches!(
                    res.choice.as_deref(),
                    Some("allow_once") | Some("allow_session")
                ) =>
            {
                match tokio::fs::write(&abs_p, content).await {
                    Ok(()) => responder.reply_acp(raw_id.clone(), json!({})),
                    Err(e) => responder.reply_acp_error(
                        raw_id.clone(),
                        -32003,
                        &format!("write failed: {}", e),
                    ),
                }
            }
            Some(_) => responder.reply_acp_error(raw_id.clone(), -32001, "write denied by user"),
            None => responder.reply_acp_error(raw_id.clone(), -32004, "write approval timed out"),
        }
    }

    async fn handle_acp_permission(&self, uctx: &mut UiRequestContext<'_>, params: &Value) {
        let state = uctx.state;
        let task_id = uctx.task_id;
        let responder = uctx.responder;
        let rt = uctx.rt;

        let acp = params.get("acp").cloned().unwrap_or(Value::Null);
        let raw_id = params.get("rawId").cloned().unwrap_or(Value::Null);
        let tool = acp.get("toolCall").cloned().unwrap_or(Value::Null);
        let title = tool
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("工具执行请求");
        let command = tool
            .get("rawInput")
            .and_then(|r| r.get("command"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let task_rec = state.store.get_task(task_id).await.ok().flatten();
        let cwd = task_rec
            .as_ref()
            .map(|t| t.effective_cwd.clone())
            .unwrap_or_default();
        let ws_root = task_rec
            .as_ref()
            .map(|t| {
                if !t.cwd.trim().is_empty() {
                    t.cwd.clone()
                } else {
                    t.effective_cwd.clone()
                }
            })
            .unwrap_or_else(|| cwd.clone());
        let task_prof = task_rec
            .as_ref()
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into());

        let options: Vec<Value> = acp
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let active_rules = state
            .store
            .list_active_policy_rules_for_workspace(&ws_root)
            .await;
        let eval_target = if command.is_empty() { title } else { command };
        if let Some(t) = &task_rec
            && supervisor_policy::is_plan_write_blocked(t.plan_mode, t.plan_phase.as_deref())
        {
            if policy::is_readonly_plan_shell_command(eval_target) {
                if let Some(opt_id) = pick_acp_option(&options, true) {
                    responder.reply_acp(
                        raw_id.clone(),
                        json!({ "outcome": { "outcome": "selected", "optionId": opt_id } }),
                    );
                    self.emit_task_event(
                        state,
                        task_id,
                        "policy_auto_allowed",
                        json!({ "title": title, "policy": "plan_mode_readonly" }),
                    )
                    .await;
                    return;
                }
            } else {
                self.emit_task_event(
                    state,
                    task_id,
                    "plan_mode_command_blocked",
                    json!({ "title": title, "command": eval_target, "planPhase": t.plan_phase }),
                )
                .await;
                if let Some(reject_id) = pick_acp_option(&options, false) {
                    responder.reply_acp(
                        raw_id.clone(),
                        json!({ "outcome": { "outcome": "selected", "optionId": reject_id } }),
                    );
                } else {
                    responder.reply_acp_error(
                        raw_id.clone(),
                        -32001,
                        "read-only plan mode: mutating shell commands are blocked until the plan is approved",
                    );
                }
                return;
            }
        }
        let (decide, _, matched_rule) =
            policy::evaluate_shell_with_rules(eval_target, &cwd, &task_prof, &active_rules);
        let sig = command_sig(command, title);

        let session_ok = decide.risk_class != "critical"
            && decide.risk_class != "high"
            && sig
                .as_ref()
                .is_some_and(|s| rt.allowed_signatures.lock().contains(s));
        if (decide.allowed_without_gate || session_ok)
            && let Some(opt_id) = pick_acp_option(&options, true)
        {
            responder.reply_acp(
                raw_id.clone(),
                json!({ "outcome": { "outcome": "selected", "optionId": opt_id } }),
            );
            let policy_reason = if matched_rule {
                "persistent_allowlist_rule"
            } else if session_ok {
                "session_allowed_signature"
            } else {
                decide.reason.as_str()
            };
            self.emit_task_event(
                state,
                task_id,
                "policy_auto_allowed",
                json!({ "title": title, "policy": policy_reason }),
            )
            .await;
            return;
        }

        let (mut g_choices, mut choice_map) = build_choices_from_acp(&options);
        if decide.risk_class != "high"
            && decide.risk_class != "critical"
            && !command.is_empty()
            && !policy::extract_rule_specs_from_command(command).is_empty()
            && let Some(allow_opt_id) = pick_acp_option(&options, true)
            && !g_choices.iter().any(|c| c.id == "allow_workspace")
        {
            let insert_pos = g_choices
                .iter()
                .position(|c| c.id.starts_with("reject"))
                .unwrap_or(g_choices.len());
            g_choices.insert(
                insert_pos,
                GateChoice {
                    id: "allow_workspace".into(),
                    label: "当前工作区始终允许".into(),
                },
            );
            if let Some(map) = choice_map.as_object_mut() {
                map.insert(
                    "allow_workspace".into(),
                    json!({ "optionId": allow_opt_id, "kind": "allow_workspace", "isAllow": true }),
                );
            }
        }
        let rec = g_choices
            .iter()
            .find(|c| {
                choice_map
                    .get(c.id.as_str())
                    .and_then(|v| v.get("isAllow"))
                    .and_then(Value::as_bool)
                    == Some(true)
            })
            .map(|c| c.id.clone());
        let action = json!({
            "kind": "acp_permission",
            "toolCallId": tool.get("toolCallId"),
            "command": command,
            "title": title,
            "riskClass": decide.risk_class
        });
        if let Ok((g, _)) = state
            .store
            .create_gate(
                Some(task_id.to_string()),
                "permission",
                title,
                &format!(
                    "风险等级 {} · {} · digest {}",
                    decide.risk_class,
                    decide.reason,
                    decide
                        .action_digest
                        .get(..14)
                        .unwrap_or(&decide.action_digest)
                ),
                &decide.risk_class,
                &action,
                g_choices,
                rec,
                json!({ "acpOptions": options, "choiceMap": choice_map }),
                None,
            )
            .await
        {
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            if let Some(res) = wait_gate_choice(
                state,
                &g.id,
                uctx.gate_rx,
                rt,
                self.gate_timeout_ms,
                self.clock.as_ref(),
            )
            .await
            {
                let ctx = state.store.get_gate_context(&g.id).await;
                let choice_id = res.choice.as_deref().unwrap_or("");
                if let Some(ent) = ctx.get("choiceMap").and_then(|m| m.get(choice_id)) {
                    let is_allow = ent.get("isAllow").and_then(Value::as_bool).unwrap_or(false);
                    let kind_l = ent
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    if is_allow && decide.risk_class != "high" && decide.risk_class != "critical" {
                        if choice_id == "allow_workspace" {
                            for (prog, prefix_tokens) in
                                policy::extract_rule_specs_from_command(command)
                            {
                                let _ = state
                                    .store
                                    .add_policy_rule(
                                        "workspace",
                                        Some(&ws_root),
                                        &prog,
                                        prefix_tokens,
                                        "medium",
                                        "gate_allow_workspace",
                                    )
                                    .await;
                            }
                            if let Some(ref s) = sig {
                                rt.allowed_signatures.lock().insert(s.clone());
                            }
                        } else if (choice_id == "allow_session"
                            || kind_l.contains("always")
                            || kind_l.contains("session"))
                            && let Some(ref s) = sig
                        {
                            rt.allowed_signatures.lock().insert(s.clone());
                        }
                    }
                    if let Some(opt) = ent.get("optionId").and_then(Value::as_str) {
                        responder.reply_acp(
                            raw_id.clone(),
                            json!({ "outcome": { "outcome": "selected", "optionId": opt } }),
                        );
                    } else {
                        responder.reply_acp(
                            raw_id.clone(),
                            json!({ "outcome": { "outcome": "cancelled" } }),
                        );
                    }
                } else {
                    responder.reply_acp(
                        raw_id.clone(),
                        json!({ "outcome": { "outcome": "cancelled" } }),
                    );
                }
                state
                    .store
                    .patch_task(task_id, json!({ "status": "running" }))
                    .await
                    .ok();
                return;
            }
        }
        responder.reply_acp(
            raw_id.clone(),
            json!({ "outcome": { "outcome": "cancelled" } }),
        );
    }

    async fn handle_omp_notification(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        method: &str,
        params: &Value,
    ) -> bool {
        match method {
            "notify" => {
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({
                        "kind": "notice",
                        "message": params.get("message").and_then(Value::as_str).unwrap_or(""),
                        "notifyType": params.get("notifyType").cloned().unwrap_or(Value::Null)
                    }),
                );
                true
            }
            "setStatus" => {
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({
                        "kind": "status",
                        "statusKey": params.get("statusKey").cloned().unwrap_or(Value::Null),
                        "statusText": params.get("statusText").cloned().unwrap_or(Value::Null)
                    }),
                );
                true
            }
            "setWidget" => {
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({
                        "kind": "widget",
                        "widgetKey": params.get("widgetKey").cloned().unwrap_or(Value::Null),
                        "widgetLines": params.get("widgetLines").cloned().unwrap_or(Value::Null),
                        "widgetPlacement": params.get("widgetPlacement").cloned().unwrap_or(Value::Null)
                    }),
                );
                true
            }
            "setTitle" => {
                if let Some(t) = params
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    let short_t = truncate_chars(t, 120);
                    state
                        .store
                        .patch_task(task_id, json!({ "title": short_t }))
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "title_changed", "taskId": task_id }),
                    );
                }
                true
            }
            "set_editor_text" => {
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({
                        "kind": "editor_text",
                        "text": params.get("text").and_then(Value::as_str).unwrap_or("")
                    }),
                );
                true
            }
            "open_url" => {
                let url = params.get("url").and_then(Value::as_str).unwrap_or("");
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "agent_open_url",
                        json!({
                            "url": truncate_chars(url, 500),
                            "instructions": truncate_chars(params.get("instructions").and_then(Value::as_str).unwrap_or(""), 300)
                        }),
                    )
                    .await
                    .ok();
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({ "kind": "open_url", "url": url }),
                );
                true
            }
            "cancel" => {
                if let Some(target_id) = params.get("targetId").and_then(Value::as_str) {
                    let open = state
                        .store
                        .list_gates(Some("open".into()), Some(task_id.to_string()), 100)
                        .await
                        .unwrap_or_default();
                    for g in open {
                        let ctx = state.store.get_gate_context(&g.id).await;
                        if ctx.get("uiRequestId").and_then(Value::as_str) == Some(target_id)
                            && let Ok(Some(cancelled)) =
                                state.store.cancel_gate_from_driver(&g.id).await
                        {
                            self.notify_gate_resolved(cancelled);
                            state.hub.publish_push(
                                "overview",
                                json!({ "reason": "gate_cancelled", "gateId": g.id, "taskId": task_id }),
                            );
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    async fn handle_auto_cancelled_dialog(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        responder: &UiResponder,
        id: &str,
        method: &str,
        params: &Value,
    ) {
        state
            .store
            .append_event(
                Some(task_id.to_string()),
                None,
                "ui_dialog_auto_cancelled",
                json!({
                    "method": method,
                    "title": params.get("title").and_then(Value::as_str).unwrap_or(""),
                    "reason": "dialog kind not renderable without WebView or requires opt-in"
                }),
            )
            .await
            .ok();
        responder.reply_ui(id, json!({ "cancelled": true }));
    }

    async fn handle_omp_permission(
        &self,
        uctx: &mut UiRequestContext<'_>,
        meta: &OmpDialogMeta<'_>,
    ) {
        let state = uctx.state;
        let task_id = uctx.task_id;
        let responder = uctx.responder;
        let rt = uctx.rt;

        let task = state.store.get_task(task_id).await.ok().flatten();
        let cwd = task
            .as_ref()
            .map(|t| t.effective_cwd.clone())
            .unwrap_or_default();
        let prof = task
            .as_ref()
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into());
        let ws_root = task
            .as_ref()
            .map(|t| {
                if !t.cwd.trim().is_empty() {
                    t.cwd.clone()
                } else {
                    t.effective_cwd.clone()
                }
            })
            .unwrap_or_else(|| cwd.clone());
        let active_rules = state
            .store
            .list_active_policy_rules_for_workspace(&ws_root)
            .await;
        let (dec, best_cmd, matched_rule) = worst_policy_decision_with_rules(
            meta.command,
            meta.title,
            meta.summary,
            &cwd,
            &prof,
            &active_rules,
        );
        if let Some(t) = &task
            && supervisor_policy::is_plan_write_blocked(t.plan_mode, t.plan_phase.as_deref())
        {
            if policy::is_readonly_plan_shell_command(&best_cmd) {
                self.reply_omp_allow(responder, meta.id, meta.method, meta.options);
                self.emit_task_event(
                    state,
                    task_id,
                    "policy_auto_allowed",
                    json!({ "title": meta.title, "policy": "plan_mode_readonly" }),
                )
                .await;
                return;
            }
            self.emit_task_event(
                state,
                task_id,
                "plan_mode_command_blocked",
                json!({ "title": meta.title, "command": best_cmd, "planPhase": t.plan_phase }),
            )
            .await;
            self.reply_omp_reject(responder, meta.id, meta.method, meta.options);
            return;
        }
        let sig = command_sig(&best_cmd, meta.title);
        let session_ok = dec.risk_class != "critical"
            && dec.risk_class != "high"
            && sig
                .as_ref()
                .is_some_and(|s| rt.allowed_signatures.lock().contains(s));
        if dec.allowed_without_gate || session_ok {
            self.reply_omp_allow(responder, meta.id, meta.method, meta.options);
            let policy_reason = if matched_rule {
                "persistent_allowlist_rule"
            } else if session_ok {
                "session_allowed_signature"
            } else {
                dec.reason.as_str()
            };
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "policy_auto_allowed",
                    json!({ "title": meta.title, "policy": policy_reason }),
                )
                .await
                .ok();
            return;
        }

        let is_high_or_critical = matches!(dec.risk_class.as_str(), "high" | "critical");
        let can_allow_workspace = !is_high_or_critical
            && !best_cmd.trim().is_empty()
            && !policy::extract_rule_specs_from_command(&best_cmd).is_empty();
        let g_choices = supervisor_policy::build_omp_permission_choices(
            meta.method,
            &dec.risk_class,
            can_allow_workspace,
        );
        let mut gctx = meta.params.clone();
        if let Some(m) = gctx.as_object_mut() {
            m.insert("uiRequestId".into(), json!(meta.id));
            m.insert("command".into(), json!(best_cmd));
        }
        let action = json!({
            "kind": "shell_permission",
            "command": best_cmd,
            "title": meta.title,
            "method": meta.method,
            "riskClass": dec.risk_class
        });
        if let Ok((g, _)) = state
            .store
            .create_gate(
                Some(task_id.to_string()),
                "permission",
                meta.title,
                &format!(
                    "风险等级 {} · {} · 动作指纹 {}",
                    dec.risk_class,
                    dec.reason,
                    &dec.action_digest[..14.min(dec.action_digest.len())]
                ),
                &dec.risk_class,
                &action,
                g_choices,
                Some("allow_once".into()),
                gctx,
                None,
            )
            .await
        {
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            match wait_gate_choice(
                state,
                &g.id,
                uctx.gate_rx,
                rt,
                meta.timeout_ms,
                self.clock.as_ref(),
            )
            .await
            {
                Some(res) => {
                    if res.status == "resolved" {
                        let chosen = res.choice.as_deref().unwrap_or("");
                        if is_allow_choice(chosen) {
                            if !is_high_or_critical {
                                if chosen == "allow_workspace" {
                                    for (prog, prefix_tokens) in
                                        policy::extract_rule_specs_from_command(&best_cmd)
                                    {
                                        let _ = state
                                            .store
                                            .add_policy_rule(
                                                "workspace",
                                                Some(&ws_root),
                                                &prog,
                                                prefix_tokens,
                                                "medium",
                                                "gate_allow_workspace",
                                            )
                                            .await;
                                    }
                                    if let Some(ref s) = sig {
                                        rt.allowed_signatures.lock().insert(s.clone());
                                    }
                                } else if chosen == "allow_session"
                                    && let Some(ref s) = sig
                                {
                                    rt.allowed_signatures.lock().insert(s.clone());
                                }
                            }
                            self.reply_omp_allow(responder, meta.id, meta.method, meta.options);
                        } else {
                            self.reply_omp_reject(responder, meta.id, meta.method, meta.options);
                        }
                        state
                            .store
                            .patch_task(task_id, json!({ "status": "running" }))
                            .await
                            .ok();
                    }
                }
                None => {
                    let _ = state.store.cancel_gate_from_driver(&g.id).await;
                    responder.reply_ui(meta.id, json!({ "cancelled": true, "timedOut": true }));
                }
            }
            return;
        }
        responder.reply_ui(meta.id, json!({ "cancelled": true }));
    }

    async fn handle_input_or_editor_dialog(
        &self,
        uctx: &mut UiRequestContext<'_>,
        meta: &OmpDialogMeta<'_>,
    ) {
        let state = uctx.state;
        let task_id = uctx.task_id;
        let responder = uctx.responder;
        let rt = uctx.rt;

        let prefill = meta
            .params
            .get("prefill")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_secret = meta
            .params
            .get("secret")
            .or_else(|| meta.params.get("isSecret"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_multiline = !is_secret
            && meta
                .params
                .get("multiline")
                .and_then(Value::as_bool)
                .unwrap_or(meta.method == "editor");
        let sum = if is_secret {
            format!("敏感输入请求（内容不回显在摘要）: {}", meta.title)
        } else if !prefill.is_empty() {
            format!(
                "{}\n预填内容：{}\n（备注/输入框填写自定义内容后选「提交输入」，直接选提交则采用预填内容）",
                meta.title,
                truncate_chars(prefill, 600)
            )
        } else {
            format!(
                "{}\n（在备注/输入框填写文本并选择「提交输入」）",
                meta.title
            )
        };
        let mut gctx = meta.params.clone();
        if let Some(m) = gctx.as_object_mut() {
            m.insert("uiRequestId".into(), json!(meta.id));
            m.insert("method".into(), json!(meta.method));
            m.insert("isSecret".into(), json!(is_secret));
            m.insert("multiline".into(), json!(is_multiline));
            if is_secret {
                m.remove("prefill");
            }
            m.insert(
                "inputHint".into(),
                json!("在 gate.resolve 的 note 或 inputText 字段传入文本内容"),
            );
        }
        let choices = vec![
            GateChoice {
                id: "submit".into(),
                label: "提交输入".into(),
            },
            GateChoice {
                id: "cancel".into(),
                label: "取消".into(),
            },
        ];
        if let Ok((g, _)) = state
            .store
            .create_gate(
                Some(task_id.to_string()),
                "input_request",
                meta.title,
                &sum,
                "medium",
                &json!({ "kind": "input_request", "method": meta.method, "title": meta.title }),
                choices,
                Some("submit".into()),
                gctx,
                None,
            )
            .await
        {
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            match wait_gate_choice(
                state,
                &g.id,
                uctx.gate_rx,
                rt,
                meta.timeout_ms,
                self.clock.as_ref(),
            )
            .await
            {
                Some(res) if res.status == "resolved" => {
                    let c = res.choice.as_deref().unwrap_or("cancel");
                    if c == "submit" || c == "allow_once" || c == "confirm" {
                        let note = if is_secret {
                            self.take_ephemeral_secret_input(&g.id).unwrap_or_default()
                        } else {
                            state.store.get_gate_note(&g.id).await.unwrap_or_default()
                        };
                        let val = if note.is_empty() && !is_secret {
                            prefill.to_string()
                        } else {
                            note
                        };
                        responder.reply_ui(meta.id, json!({ "value": val }));
                    } else {
                        if is_secret {
                            let _ = self.take_ephemeral_secret_input(&g.id);
                        }
                        responder.reply_ui(meta.id, json!({ "cancelled": true }));
                    }
                    if !rt.flags.cancel_requested.load(Ordering::SeqCst) {
                        state
                            .store
                            .patch_task(task_id, json!({ "status": "running" }))
                            .await
                            .ok();
                    }
                }
                Some(_) => {
                    if is_secret {
                        let _ = self.take_ephemeral_secret_input(&g.id);
                    }
                }
                None => {
                    if is_secret {
                        let _ = self.take_ephemeral_secret_input(&g.id);
                    }
                    let _ = state.store.cancel_gate_from_driver(&g.id).await;
                    responder.reply_ui(meta.id, json!({ "cancelled": true, "timedOut": true }));
                }
            }
            return;
        }
        responder.reply_ui(meta.id, json!({ "cancelled": true }));
    }

    async fn handle_select_dialog(
        &self,
        uctx: &mut UiRequestContext<'_>,
        meta: &OmpDialogMeta<'_>,
    ) -> bool {
        let state = uctx.state;
        let task_id = uctx.task_id;
        let responder = uctx.responder;
        let rt = uctx.rt;

        let usable: Vec<String> = meta
            .options
            .iter()
            .filter(|o| o.chars().count() <= 200)
            .take(50)
            .cloned()
            .collect();
        if usable.is_empty() {
            responder.reply_ui(meta.id, json!({ "cancelled": true }));
            return true;
        }
        let init_idx = meta
            .params
            .get("initialIndex")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let rec = usable.get(init_idx).or_else(|| usable.first()).cloned();
        let mut gctx = meta.params.clone();
        if let Some(m) = gctx.as_object_mut() {
            m.insert("uiRequestId".into(), json!(meta.id));
        }
        let choices: Vec<GateChoice> = usable
            .iter()
            .map(|o| GateChoice {
                id: o.clone(),
                label: o.clone(),
            })
            .collect();
        if let Ok((g, _)) = state
            .store
            .create_gate(
                Some(task_id.to_string()),
                "select_request",
                meta.title,
                &truncate_chars(meta.summary, 600),
                "medium",
                &json!({ "kind": "select_request", "method": meta.method, "title": meta.title }),
                choices,
                rec,
                gctx,
                None,
            )
            .await
        {
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            match wait_gate_choice(
                state,
                &g.id,
                uctx.gate_rx,
                rt,
                meta.timeout_ms,
                self.clock.as_ref(),
            )
            .await
            {
                Some(res) if res.status == "resolved" => {
                    if let Some(c) = res.choice.filter(|c| usable.iter().any(|u| u == c)) {
                        responder.reply_ui(meta.id, json!({ "value": c }));
                    } else {
                        responder.reply_ui(meta.id, json!({ "cancelled": true }));
                    }
                    if !rt.flags.cancel_requested.load(Ordering::SeqCst) {
                        state
                            .store
                            .patch_task(task_id, json!({ "status": "running" }))
                            .await
                            .ok();
                    }
                }
                Some(_) => {}
                None => {
                    let _ = state.store.cancel_gate_from_driver(&g.id).await;
                    responder.reply_ui(meta.id, json!({ "cancelled": true, "timedOut": true }));
                }
            }
            return true;
        }
        false
    }

    fn reply_omp_allow(&self, responder: &UiResponder, id: &str, method: &str, options: &[String]) {
        if method == "confirm" {
            responder.reply_ui(id, json!({ "confirmed": true }));
        } else {
            responder.reply_ui(id, json!({ "value": pick_omp_option(options, true) }));
        }
    }

    fn reply_omp_reject(
        &self,
        responder: &UiResponder,
        id: &str,
        method: &str,
        options: &[String],
    ) {
        if method == "confirm" {
            responder.reply_ui(id, json!({ "confirmed": false }));
        } else {
            responder.reply_ui(id, json!({ "value": pick_omp_option(options, false) }));
        }
    }

    pub(crate) async fn handle_gate_resolved_followup(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
    ) {
        self.notify_gate_resolved(gate.clone());
        let Some(tid) = &gate.task_id else { return };
        let choice = gate.choice.as_deref().unwrap_or("");
        let cur_status = state
            .store
            .get_task(tid)
            .await
            .ok()
            .flatten()
            .map(|t| t.status)
            .unwrap_or_default();
        if cur_status == "cancelled" && gate.kind != "permission" {
            return;
        }
        match gate.kind.as_str() {
            "stagnation" => self.followup_stagnation(state, tid, choice).await,
            "budget" => self.followup_budget(state, gate, tid, choice).await,
            "verify_required" => {
                self.followup_verify_required(state, gate, tid, choice)
                    .await
            }
            "plan_approval" => self.followup_plan_approval(state, gate, tid, choice).await,
            "interrupted" => self.followup_interrupted(state, tid, choice).await,
            "workflow_node_failed" => {
                self.followup_workflow_node_failed(state, gate, tid, choice, &cur_status)
                    .await
            }
            "workflow_approval" => {
                self.followup_workflow_approval(state, tid, choice, &cur_status)
                    .await
            }
            "infra_paused" | "pool_exhausted" | "device_busy" => {
                self.followup_infra_retry_gate(state, tid, choice).await
            }
            _ => {}
        }
    }

    async fn followup_plan_approval(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
        tid: &str,
        choice: &str,
    ) {
        let t_opt = state.store.get_task(tid).await.ok().flatten();
        let objective = t_opt
            .as_ref()
            .map(|t| t.objective.clone())
            .unwrap_or_default();
        if choice == "approve_implement" {
            let next_max = t_opt
                .as_ref()
                .map(|t| t.max_attempts.max(t.attempt + 4).clamp(1, 50))
                .unwrap_or(4);
            state
                .store
                .patch_task(
                    tid,
                    json!({
                        "planPhase": "implementing",
                        "status": "ready",
                        "activeRunId": Value::Null,
                        "maxAttempts": next_max,
                    }),
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(tid, &format!("wu_{}_0", short6(tid)), "理解与设计", "done")
                .await
                .ok();
            state
                .store
                .upsert_work_unit(tid, &format!("wu_{}_1", short6(tid)), "代码实现", "running")
                .await
                .ok();
            self.emit_task_event(state, tid, "plan_approved", json!({ "gateId": gate.id }))
                .await;
            state.hub.publish_push(
                "overview",
                json!({ "reason": "plan_approved", "taskId": tid }),
            );
            let impl_prompt = supervisor_policy::build_plan_approved_prompt(&objective);
            self.ensure_loop_running(state.clone(), tid, Some(impl_prompt))
                .await
                .ok();
        } else if choice == "revise_plan" {
            let note = state
                .store
                .get_gate_note(&gate.id)
                .await
                .unwrap_or_default();
            let fb = if note.trim().is_empty() {
                "请重新审视代码库并完善分步执行计划。"
            } else {
                note.trim()
            };
            state
                .store
                .patch_task(
                    tid,
                    json!({
                        "planPhase": "planning",
                        "status": "ready",
                        "activeRunId": Value::Null,
                    }),
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    tid,
                    &format!("wu_{}_0", short6(tid)),
                    "理解与设计",
                    "running",
                )
                .await
                .ok();
            self.emit_task_event(
                state,
                tid,
                "plan_revision_requested",
                json!({ "gateId": gate.id, "feedback": fb }),
            )
            .await;
            state.hub.publish_push(
                "overview",
                json!({ "reason": "plan_revision_requested", "taskId": tid }),
            );
            let rev_prompt = supervisor_policy::build_plan_mode_prompt(&objective, Some(fb));
            self.ensure_loop_running(state.clone(), tid, Some(rev_prompt))
                .await
                .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_stagnation(self: &Arc<Self>, state: &Arc<AppState>, tid: &str, choice: &str) {
        if choice == "retry_new_direction" {
            let ma = state
                .store
                .get_task(tid)
                .await
                .ok()
                .flatten()
                .map(|t| {
                    supervisor_policy::compute_stagnation_retry_max_attempts(
                        t.attempt,
                        t.max_attempts,
                    )
                })
                .unwrap_or(20);
            state
                .store
                .patch_task(
                    tid,
                    json!({ "status": "ready", "repeatFailCount": 0, "maxAttempts": ma }),
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已审阅停滞现场并批准换方向继续。请彻底放弃此前已证伪的实现思路，分析根因后采用不同方案修复，直到通过 Core 独立验收。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_budget(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
        tid: &str,
        choice: &str,
    ) {
        let ctx = state.store.get_gate_context(&gate.id).await;
        if ctx
            .get("workflowBudget")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let rt = self.get_or_create_rt(tid).await;
            rt.wf_notify.notify_waiters();
            if choice == "abort" {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    self.cancel_task(state, tid).await.ok();
                }
            } else {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready" }))
                        .await
                        .ok();
                }
                self.ensure_loop_running(state.clone(), tid, None)
                    .await
                    .ok();
            }
            return;
        }
        if choice == "continue_more" {
            let cur = state
                .store
                .get_task(tid)
                .await
                .ok()
                .flatten()
                .map(|t| t.attempt)
                .unwrap_or(4);
            let next_max = supervisor_policy::compute_budget_continue_max_attempts(cur);
            state
                .store
                .patch_task(
                    tid,
                    json!({ "status": "ready", "maxAttempts": next_max, "repeatFailCount": 0 }),
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已批准追加预算轮次，请继续修复剩余失败项并通过独立验收。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_verify_required(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
        tid: &str,
        choice: &str,
    ) {
        if choice == "accept_unverified" {
            state
                .store
                .patch_task(
                    tid,
                    json!({ "status": "done", "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 }),
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    tid,
                    &format!("wu_{}_2", short6(tid)),
                    "独立验证与交付（人工知情接受）",
                    "done",
                )
                .await
                .ok();
            state
                .store
                .append_task_done(
                    tid,
                    None,
                    workstation_protocol::TaskDonePayload::new(
                        "人工在 verify_required 门禁明确确认接受未验证交付（未执行命令级验收）",
                    )
                    .with_verification_kind("human_accepted_unverified"),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": tid }),
            );
        } else if choice == "provide_and_retry" {
            let note = state
                .store
                .get_gate_note(&gate.id)
                .await
                .unwrap_or_default();
            let cmds = supervisor_policy::parse_verify_commands_from_note(&note);
            if cmds.is_empty() {
                state
                    .store
                    .patch_task(tid, json!({ "status": "verifying" }))
                    .await
                    .ok();
                let _ = state
                    .store
                    .create_gate(
                        Some(tid.to_string()),
                        "verify_required",
                        "补充验收命令不能为空",
                        "上一次选择了「补充命令后重验」，但备注中没有可执行的命令。请在备注/输入框中按行写入验收命令（例如：cargo test 或 ./verify.sh）后再次提交。",
                        "high",
                        &json!({ "kind": "verify_required", "retryOf": gate.id }),
                        vec![
                            GateChoice {
                                id: "provide_and_retry".into(),
                                label: "补充命令后重验（备注填写命令）".into(),
                            },
                            GateChoice {
                                id: "accept_unverified".into(),
                                label: "接受未验证交付（明确知情确认）".into(),
                            },
                            GateChoice {
                                id: "abort".into(),
                                label: "终止任务".into(),
                            },
                        ],
                        Some("provide_and_retry".into()),
                        json!({}),
                        None,
                    )
                    .await
                    .ok();
                return;
            }
            let t = state.store.get_task(tid).await.ok().flatten();
            let cwd = t
                .as_ref()
                .map(|x| x.effective_cwd.clone())
                .unwrap_or_else(|| ".".into());
            let mut prot = t
                .as_ref()
                .map(|x| x.protected_paths.clone())
                .unwrap_or_default();
            for sp in verify::extract_script_protected_paths(&cmds, std::path::Path::new(&cwd)) {
                if !prot.contains(&sp) {
                    prot.push(sp);
                }
            }
            state
                .store
                .patch_task(
                    tid,
                    json!({
                        "status": "ready",
                        "verifyCommands": cmds,
                        "protectedPaths": prot,
                        "activeRunId": Value::Null,
                        "repeatFailCount": 0,
                        "failureSig": ""
                    }),
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已补充独立验收命令。请核对当前实现是否满足原始目标，确认后由 Core 运行新验收命令独立复验。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_interrupted(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
    ) {
        if choice == "resume_interrupted" {
            let t = state.store.get_task(tid).await.ok().flatten();
            if let Some(t) = &t {
                if t.mode == "workflow" {
                    let kids = state.store.list_child_paused_tasks(tid).await;
                    for cid in kids {
                        let open_g = state
                            .store
                            .list_gates(Some("open".into()), Some(cid.clone()), 50)
                            .await
                            .unwrap_or_default();
                        for og in open_g.iter().filter(|g| g.kind == "interrupted") {
                            state.store.cancel_gate_from_driver(&og.id).await.ok();
                        }
                        state
                            .store
                            .patch_task(&cid, json!({ "status": "ready" }))
                            .await
                            .ok();
                        self.ensure_loop_running(state.clone(), &cid, None)
                            .await
                            .ok();
                    }
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready" }))
                        .await
                        .ok();
                    self.ensure_loop_running(state.clone(), tid, None)
                        .await
                        .ok();
                } else {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready", "repeatFailCount": 0 }))
                        .await
                        .ok();
                    self.ensure_loop_running(state.clone(), tid, None)
                        .await
                        .ok();
                }
            }
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_workflow_node_failed(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
        tid: &str,
        choice: &str,
        cur_status: &str,
    ) {
        let rt = self.get_or_create_rt(tid).await;
        rt.wf_notify.notify_waiters();
        if choice == "abort" {
            state
                .store
                .mark_gates_consumed(std::slice::from_ref(&gate.id))
                .await
                .ok();
            rt.flags.cancel_requested.store(true, Ordering::SeqCst);
            rt.set_cancel(true);
            rt.wf_notify.notify_waiters();
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                self.cancel_task(state, tid).await.ok();
            }
        } else if choice == "fail_workflow" {
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                state
                    .store
                    .patch_task(tid, json!({ "status": "ready" }))
                    .await
                    .ok();
                self.spawn_loop(state.clone(), tid, None).await.ok();
            }
        } else {
            if cur_status != "failed" {
                state
                    .store
                    .patch_task(tid, json!({ "status": "running" }))
                    .await
                    .ok();
            }
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                state
                    .store
                    .patch_task(tid, json!({ "status": "ready" }))
                    .await
                    .ok();
            }
            self.ensure_loop_running(state.clone(), tid, None)
                .await
                .ok();
        }
    }

    async fn followup_workflow_approval(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
        cur_status: &str,
    ) {
        let rt = self.get_or_create_rt(tid).await;
        rt.wf_notify.notify_waiters();
        if !matches!(cur_status, "done" | "cancelled" | "failed") {
            if choice == "reject" {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready" }))
                        .await
                        .ok();
                    self.spawn_loop(state.clone(), tid, None).await.ok();
                }
            } else {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready" }))
                        .await
                        .ok();
                }
                self.ensure_loop_running(state.clone(), tid, None)
                    .await
                    .ok();
            }
        }
    }

    async fn followup_infra_retry_gate(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
    ) {
        if matches!(choice, "retry_launch" | "retry_pool") {
            state
                .store
                .patch_task(tid, json!({ "status": "ready", "repeatFailCount": 0 }))
                .await
                .ok();
            self.ensure_loop_running(state.clone(), tid, None)
                .await
                .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }
}

struct UiRequestContext<'a> {
    state: &'a Arc<AppState>,
    task_id: &'a str,
    responder: &'a UiResponder,
    rt: &'a Arc<TaskRuntime>,
    gate_rx: &'a mut broadcast::Receiver<GateRecord>,
}

struct OmpDialogMeta<'a> {
    id: &'a str,
    method: &'a str,
    params: &'a Value,
    title: &'a str,
    summary: &'a str,
    command: &'a str,
    options: &'a [String],
    timeout_ms: u64,
}

pub(super) async fn wait_gate_choice(
    state: &Arc<AppState>,
    gate_id: &str,
    rx: &mut broadcast::Receiver<GateRecord>,
    rt: &Arc<TaskRuntime>,
    timeout_ms: u64,
    clock: &dyn Clock,
) -> Option<GateRecord> {
    if let Ok(Some(g)) = state.store.get_gate(gate_id).await
        && g.status != "open"
    {
        return Some(g);
    }
    let deadline_ms = clock.monotonic_ms().saturating_add(timeout_ms);
    loop {
        if clock.monotonic_ms() >= deadline_ms {
            return None;
        }
        tokio::select! {
            _ = clock.sleep(std::time::Duration::from_millis(500)) => {
                if rt.flags.cancel_requested.load(Ordering::SeqCst) { return None; }
                if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                    && g.status != "open" { return Some(g); }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(g) if g.id == gate_id => return Some(g),
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                            && g.status != "open" { return Some(g); }
                    }
                    Err(_) => return None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::DriverCmd;
    use crate::supervisor::clock::test_support::FakeClock;
    use crate::supervisor::test_support::{
        FakeAgentDriver, create_open_gate, create_test_task, create_test_task_with,
        make_supervisor_with_driver_and_clock, make_test_state_with, make_ui_responder,
        wait_for_open_gate,
    };
    use tokio::sync::mpsc;

    fn noop_fake_driver() -> Arc<FakeAgentDriver> {
        Arc::new(FakeAgentDriver::new("omp-rpc", |_spec, _cmd_rx, _ev_tx| {}))
    }

    async fn resolve_and_notify(
        state: &Arc<AppState>,
        supervisor: &Arc<Supervisor>,
        gate_id: &str,
        choice: &str,
        note: Option<String>,
    ) -> GateRecord {
        let resolved = state
            .store
            .resolve_gate(&GateResolveRequest {
                gate_id: gate_id.to_string(),
                choice: choice.to_string(),
                note,
                expected_revision: None,
                action_digest: None,
                idempotency_key: None,
            })
            .await
            .unwrap();
        supervisor.notify_gate_resolved(resolved.clone());
        resolved
    }

    #[tokio::test]
    async fn wait_gate_choice_times_out_fast_with_fake_clock() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock.clone()));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (gate, _) = state
            .store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Approve command?",
                "summary",
                "high",
                &json!({ "kind": "permission" }),
                vec![GateChoice {
                    id: "allow_once".into(),
                    label: "Allow".into(),
                }],
                Some("allow_once".into()),
                json!({}),
                None,
            )
            .await
            .unwrap();

        let mut rx = supervisor.gate_tx.subscribe();
        let res = wait_gate_choice(&state, &gate.id, &mut rx, &rt, 5_000, clock.as_ref()).await;
        assert!(res.is_none());
        assert_eq!(clock.recorded_sleeps().len(), 10);
    }

    #[tokio::test]
    async fn handle_ui_request_confirm_creates_gate_and_replies_on_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let responder = UiResponder { tx: cmd_tx };

        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let ui_task = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "ui_req_1".into(),
                    "confirm",
                    json!({
                        "approval": true,
                        "title": "Run dangerous command",
                        "command": "rm -rf /tmp/nonexistent_unit_test_target"
                    }),
                )
                .await;
        });

        // Wait briefly for the gate to be persisted in Store.
        let gate = loop {
            let gates = state
                .store
                .list_gates(Some("open".into()), Some(task.id.clone()), 10)
                .await
                .unwrap();
            if let Some(g) = gates.into_iter().next() {
                break g;
            }
            tokio::task::yield_now().await;
        };

        let resolved = state
            .store
            .resolve_gate(&GateResolveRequest {
                gate_id: gate.id.clone(),
                choice: "allow_once".into(),
                note: None,
                expected_revision: None,
                action_digest: None,
                idempotency_key: None,
            })
            .await
            .unwrap();
        supervisor.notify_gate_resolved(resolved);

        ui_task.await.unwrap();

        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "ui_req_1");
                assert_eq!(
                    payload.get("confirmed").and_then(Value::as_bool),
                    Some(true)
                );
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
    }

    #[tokio::test]
    async fn handle_ui_request_cancel_closes_matching_open_gate() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (gate, _) = state
            .store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Pending dialog",
                "summary",
                "medium",
                &json!({ "kind": "permission" }),
                vec![GateChoice {
                    id: "allow_once".into(),
                    label: "Allow".into(),
                }],
                None,
                json!({ "uiRequestId": "req-cancel-99" }),
                None,
            )
            .await
            .unwrap();

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let responder = UiResponder { tx: cmd_tx };

        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "cancel_1".into(),
                "cancel",
                json!({ "targetId": "req-cancel-99" }),
            )
            .await;

        let updated = state.store.get_gate(&gate.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "cancelled");
    }

    #[tokio::test]
    async fn handle_ui_request_acp_fs_write_auto_protected_and_outside() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let outside_dir = tempfile::tempdir().unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&task.id, json!({ "protectedPaths": ["verify.sh"] }))
            .await
            .unwrap();
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 1. Auto-write normal file inside workspace.
        let (responder, mut cmd_rx) = make_ui_responder();
        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "acp_w_1".into(),
                "acp_fs_write",
                json!({ "rawId": 11, "path": "hello.txt", "content": "hello world" }),
            )
            .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcp { id, result } => {
                assert_eq!(id, json!(11));
                assert_eq!(result, json!({}));
            }
            other => panic!(
                "expected ReplyAcp, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
        assert_eq!(
            std::fs::read_to_string(ws_dir.join("hello.txt")).unwrap(),
            "hello world"
        );

        // 2. Protected path: gate opened -> allow_once writes file.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "acp_w_2".into(),
                    "acp_fs_write",
                    json!({ "rawId": 12, "path": "verify.sh", "content": "#!/bin/sh\nexit 0\n" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert_eq!(gate.kind, "permission");
        resolve_and_notify(&state, &supervisor, &gate.id, "allow_once", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcp { id, result } => {
                assert_eq!(id, json!(12));
                assert_eq!(result, json!({}));
            }
            other => panic!(
                "expected ReplyAcp, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
        assert_eq!(
            std::fs::read_to_string(ws_dir.join("verify.sh")).unwrap(),
            "#!/bin/sh\nexit 0\n"
        );

        // 3. Protected path denied -> ReplyAcpError(-32001) and file unchanged.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "acp_w_3".into(),
                    "acp_fs_write",
                    json!({ "rawId": 13, "path": "verify.sh", "content": "overwritten" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        resolve_and_notify(&state, &supervisor, &gate.id, "reject_once", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcpError { id, code, .. } => {
                assert_eq!(id, json!(13));
                assert_eq!(code, -32001);
            }
            other => panic!(
                "expected ReplyAcpError, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
        assert_eq!(
            std::fs::read_to_string(ws_dir.join("verify.sh")).unwrap(),
            "#!/bin/sh\nexit 0\n"
        );

        // 4. Outside-workspace path -> gate opened, deny returns -32001.
        let outside_file = outside_dir.path().join("escape.txt");
        let outside_str = outside_file.to_string_lossy().into_owned();
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "acp_w_4".into(),
                    "acp_fs_write",
                    json!({ "rawId": 14, "path": outside_str, "content": "nope" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert!(gate.title.contains("工作区外"));
        resolve_and_notify(&state, &supervisor, &gate.id, "reject_once", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcpError { id, code, .. } => {
                assert_eq!(id, json!(14));
                assert_eq!(code, -32001);
            }
            other => panic!(
                "expected ReplyAcpError, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
        assert!(!outside_file.exists());
    }

    #[tokio::test]
    async fn handle_ui_request_acp_permission_auto_allow_workspace_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let acp_options = json!([
            { "optionId": "opt_allow_once", "kind": "allow_once", "name": "Allow once" },
            { "optionId": "opt_allow_always", "kind": "allow_always", "name": "Allow always" },
            { "optionId": "opt_reject", "kind": "reject_once", "name": "Reject" }
        ]);

        // 1. Safe read-only command auto-allows without gate in A2.
        let (responder, mut cmd_rx) = make_ui_responder();
        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "acp_p_1".into(),
                "acp_permission",
                json!({
                    "rawId": 21,
                    "acp": {
                        "toolCall": {
                            "toolCallId": "tc1",
                            "title": "List directory",
                            "rawInput": { "command": "ls -la" }
                        },
                        "options": acp_options
                    }
                }),
            )
            .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcp { id, result } => {
                assert_eq!(id, json!(21));
                assert_eq!(
                    result["outcome"]["optionId"].as_str(),
                    Some("opt_allow_once")
                );
            }
            other => panic!(
                "expected ReplyAcp, got {:?}",
                std::mem::discriminant(&other)
            ),
        }

        // Use an A1 task so regular commands require approval gates.
        let task = create_test_task_with(
            &state,
            json!({
                "mode": "task",
                "cwd": ws_dir.to_string_lossy(),
                "driverKind": "omp-rpc",
                "autonomyProfile": "A1",
            }),
        )
        .await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 2. Medium-risk command resolved with allow_workspace persists policy rule + signature.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let opts_c = acp_options.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "acp_p_2".into(),
                    "acp_permission",
                    json!({
                        "rawId": 22,
                        "acp": {
                            "toolCall": {
                                "toolCallId": "tc2",
                                "title": "Build crate",
                                "rawInput": { "command": "cargo build --release" }
                            },
                            "options": opts_c
                        }
                    }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert!(gate.choices.iter().any(|c| c.id == "allow_workspace"));
        resolve_and_notify(&state, &supervisor, &gate.id, "allow_workspace", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcp { id, result } => {
                assert_eq!(id, json!(22));
                assert_eq!(result["outcome"]["outcome"].as_str(), Some("selected"));
            }
            other => panic!(
                "expected ReplyAcp, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
        let rules = state
            .store
            .list_active_policy_rules_for_workspace(&ws_dir.to_string_lossy())
            .await;
        assert!(rules.iter().any(|r| r.program == "cargo"));
        assert!(!rt.allowed_signatures.lock().is_empty());

        // 3. Session allow caches signature so a repeat request auto-allows without gate.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let opts_c = acp_options.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "acp_p_3".into(),
                    "acp_permission",
                    json!({
                        "rawId": 23,
                        "acp": {
                            "toolCall": {
                                "toolCallId": "tc3",
                                "title": "Run npm test",
                                "rawInput": { "command": "npm test" }
                            },
                            "options": opts_c
                        }
                    }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        let session_choice = gate
            .choices
            .iter()
            .find(|c| c.id.contains("session") || c.id.contains("always"))
            .map(|c| c.id.clone())
            .expect("expected session/always choice");
        resolve_and_notify(&state, &supervisor, &gate.id, &session_choice, None).await;
        h.await.unwrap();
        let _ = cmd_rx.try_recv().unwrap();

        // Repeat identical command should auto-allow immediately without creating a gate.
        let (responder, mut cmd_rx) = make_ui_responder();
        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "acp_p_4".into(),
                "acp_permission",
                json!({
                    "rawId": 24,
                    "acp": {
                        "toolCall": {
                            "toolCallId": "tc4",
                            "title": "Run npm test",
                            "rawInput": { "command": "npm test" }
                        },
                        "options": acp_options
                    }
                }),
            )
            .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyAcp { id, result } => {
                assert_eq!(id, json!(24));
                assert_eq!(result["outcome"]["outcome"].as_str(), Some("selected"));
            }
            other => panic!(
                "expected ReplyAcp, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[tokio::test]
    async fn handle_ui_request_omp_notifications_auto_cancelled_and_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;
        let (responder, mut cmd_rx) = make_ui_responder();

        // Notifications do not send replies.
        for (method, params) in [
            ("notify", json!({ "message": "hi", "notifyType": "info" })),
            (
                "setStatus",
                json!({ "statusKey": "k", "statusText": "running" }),
            ),
            (
                "setWidget",
                json!({ "widgetKey": "w", "widgetLines": ["a"], "widgetPlacement": "top" }),
            ),
            ("set_editor_text", json!({ "text": "draft" })),
            ("setTitle", json!({ "title": "Renamed Unit Task" })),
            (
                "open_url",
                json!({ "url": "https://example.com", "instructions": "open it" }),
            ),
        ] {
            supervisor
                .handle_ui_request(
                    &state,
                    &task.id,
                    &responder,
                    &rt,
                    format!("n_{}", method),
                    method,
                    params,
                )
                .await;
        }
        assert!(cmd_rx.try_recv().is_err());

        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.title, "Renamed Unit Task");
        let events = state.store.recent_events(&task.id, 20).await;
        assert!(events.iter().any(|e| e.kind == "agent_open_url"));

        // Auto-cancelled dialogs (form, ask) and unknown method fallback.
        for (id, method) in [
            ("ac_1", "form"),
            ("ac_2", "ask"),
            ("unk_1", "totally_unknown_ui_method"),
        ] {
            supervisor
                .handle_ui_request(
                    &state,
                    &task.id,
                    &responder,
                    &rt,
                    id.into(),
                    method,
                    json!({ "title": "Dialog" }),
                )
                .await;
            match cmd_rx.try_recv().unwrap() {
                DriverCmd::ReplyUi { id: rid, payload } => {
                    assert_eq!(rid, id);
                    assert_eq!(payload["cancelled"], json!(true));
                }
                other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
            }
        }
        let events = state.store.recent_events(&task.id, 30).await;
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "ui_dialog_auto_cancelled")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn handle_ui_request_omp_permission_allow_workspace_reject_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 1. Safe command auto-allows in A2.
        let (responder, mut cmd_rx) = make_ui_responder();
        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "omp_p_1".into(),
                "confirm",
                json!({ "approval": true, "title": "List", "command": "ls" }),
            )
            .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "omp_p_1");
                assert_eq!(payload["confirmed"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }

        // Use an A1 task so regular commands require approval gates.
        let task = create_test_task_with(
            &state,
            json!({
                "mode": "task",
                "cwd": ws_dir.to_string_lossy(),
                "driverKind": "omp-rpc",
                "autonomyProfile": "A1",
            }),
        )
        .await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 2. Medium-risk command resolved with allow_workspace persists rule + allows.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "omp_p_2".into(),
                    "confirm",
                    json!({ "approval": true, "title": "Run cargo test", "command": "cargo test" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        resolve_and_notify(&state, &supervisor, &gate.id, "allow_workspace", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "omp_p_2");
                assert_eq!(payload["confirmed"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
        let rules = state
            .store
            .list_active_policy_rules_for_workspace(&ws_dir.to_string_lossy())
            .await;
        assert!(rules.iter().any(|r| r.program == "cargo"));

        // 3. Reject once replies confirmed: false.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "omp_p_3".into(),
                    "confirm",
                    json!({ "approval": true, "title": "Run npm run build", "command": "npm run build" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        resolve_and_notify(&state, &supervisor, &gate.id, "reject_once", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "omp_p_3");
                assert_eq!(payload["confirmed"], json!(false));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }

        // 4. Timeout with auto-advancing FakeClock cancels gate and replies timedOut.
        let dir2 = tempfile::tempdir().unwrap();
        let ws_dir2 = dir2.path().join("ws");
        std::fs::create_dir_all(&ws_dir2).unwrap();
        let clock2 = Arc::new(FakeClock::auto_advance(1_000));
        let sup2 = Arc::new(Supervisor::new(dir2.path().to_path_buf(), None).with_clock(clock2));
        let state2 = make_test_state_with(dir2.path(), sup2.clone()).await;
        let task2 = create_test_task_with(
            &state2,
            json!({
                "mode": "task",
                "cwd": ws_dir2.to_string_lossy(),
                "driverKind": "omp-rpc",
                "autonomyProfile": "A1",
            }),
        )
        .await;
        let rt2 = sup2.get_or_create_rt(&task2.id).await;
        let (responder, mut cmd_rx) = make_ui_responder();
        sup2.handle_ui_request(
            &state2,
            &task2.id,
            &responder,
            &rt2,
            "omp_p_timeout".into(),
            "confirm",
            json!({ "approval": true, "title": "Timeout cmd", "command": "npm run build", "timeout": 1000 }),
        )
        .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "omp_p_timeout");
                assert_eq!(payload["cancelled"], json!(true));
                assert_eq!(payload["timedOut"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
        let gates = state2
            .store
            .list_gates(None, Some(task2.id.clone()), 10)
            .await
            .unwrap();
        assert_eq!(gates[0].status, "cancelled");
    }

    #[tokio::test]
    async fn handle_ui_request_input_and_editor_prefill_secret_cancel_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 1. Non-secret input falls back to prefill when submitted with empty note.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "inp_1".into(),
                    "input",
                    json!({ "title": "Branch name", "prefill": "feat/default" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert!(gate.summary.contains("feat/default"));
        resolve_and_notify(&state, &supervisor, &gate.id, "submit", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "inp_1");
                assert_eq!(payload["value"], json!("feat/default"));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }

        // 2. Secret input strips prefill from summary/context and delivers ephemeral secret.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "inp_2".into(),
                    "input",
                    json!({ "title": "API Token", "secret": true, "prefill": "do-not-echo" }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert!(!gate.summary.contains("do-not-echo"));
        let gctx = state.store.get_gate_context(&gate.id).await;
        assert_eq!(gctx["isSecret"], json!(true));
        assert!(gctx.get("prefill").is_none());
        supervisor.store_ephemeral_secret_input(&gate.id, "super-secret-value".into());
        resolve_and_notify(&state, &supervisor, &gate.id, "submit", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "inp_2");
                assert_eq!(payload["value"], json!("super-secret-value"));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
        assert!(supervisor.take_ephemeral_secret_input(&gate.id).is_none());

        // 3. Secret editor cancel clears ephemeral secret and replies cancelled.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "inp_3".into(),
                    "editor",
                    json!({ "title": "Private Key", "isSecret": true }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        supervisor.store_ephemeral_secret_input(&gate.id, "discard-me".into());
        resolve_and_notify(&state, &supervisor, &gate.id, "cancel", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "inp_3");
                assert_eq!(payload["cancelled"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
        assert!(supervisor.take_ephemeral_secret_input(&gate.id).is_none());

        // 4. Timeout clears ephemeral secret and replies timedOut.
        let dir2 = tempfile::tempdir().unwrap();
        let ws_dir2 = dir2.path().join("ws");
        std::fs::create_dir_all(&ws_dir2).unwrap();
        let clock2 = Arc::new(FakeClock::auto_advance(1_000));
        let sup2 = Arc::new(Supervisor::new(dir2.path().to_path_buf(), None).with_clock(clock2));
        let state2 = make_test_state_with(dir2.path(), sup2.clone()).await;
        let task2 = create_test_task(&state2, "task", &ws_dir2, "omp-rpc").await;
        let rt2 = sup2.get_or_create_rt(&task2.id).await;
        let (responder, mut cmd_rx) = make_ui_responder();
        sup2.handle_ui_request(
            &state2,
            &task2.id,
            &responder,
            &rt2,
            "inp_timeout".into(),
            "input",
            json!({ "title": "Secret", "secret": true, "timeout": 1000 }),
        )
        .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "inp_timeout");
                assert_eq!(payload["cancelled"], json!(true));
                assert_eq!(payload["timedOut"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
    }

    #[tokio::test]
    async fn handle_ui_request_select_valid_oversized_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        // 1. All options > 200 chars -> auto-cancels without gate.
        let (responder, mut cmd_rx) = make_ui_responder();
        let long_opt = "x".repeat(205);
        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "sel_1".into(),
                "select",
                json!({ "title": "Pick one", "options": [long_opt] }),
            )
            .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "sel_1");
                assert_eq!(payload["cancelled"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }

        // 2. Valid select opens gate with initialIndex recommended and returns chosen value.
        let (responder, mut cmd_rx) = make_ui_responder();
        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let h = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "sel_2".into(),
                    "select",
                    json!({
                        "title": "Choose target",
                        "options": ["opt-a", "opt-b"],
                        "initialIndex": 1
                    }),
                )
                .await;
        });
        let gate = wait_for_open_gate(&state, &task.id).await;
        assert_eq!(gate.kind, "select_request");
        assert_eq!(gate.recommended.as_deref(), Some("opt-b"));
        resolve_and_notify(&state, &supervisor, &gate.id, "opt-b", None).await;
        h.await.unwrap();
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "sel_2");
                assert_eq!(payload["value"], json!("opt-b"));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }

        // 3. Timeout cancels gate and replies timedOut.
        let dir2 = tempfile::tempdir().unwrap();
        let ws_dir2 = dir2.path().join("ws");
        std::fs::create_dir_all(&ws_dir2).unwrap();
        let clock2 = Arc::new(FakeClock::auto_advance(1_000));
        let sup2 = Arc::new(Supervisor::new(dir2.path().to_path_buf(), None).with_clock(clock2));
        let state2 = make_test_state_with(dir2.path(), sup2.clone()).await;
        let task2 = create_test_task(&state2, "task", &ws_dir2, "omp-rpc").await;
        let rt2 = sup2.get_or_create_rt(&task2.id).await;
        let (responder, mut cmd_rx) = make_ui_responder();
        sup2.handle_ui_request(
            &state2,
            &task2.id,
            &responder,
            &rt2,
            "sel_timeout".into(),
            "select",
            json!({ "title": "Choose", "options": ["a", "b"], "timeout": 1000 }),
        )
        .await;
        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "sel_timeout");
                assert_eq!(payload["cancelled"], json!(true));
                assert_eq!(payload["timedOut"], json!(true));
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
    }

    #[tokio::test]
    async fn handle_gate_resolved_followup_stagnation_and_budget() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor =
            make_supervisor_with_driver_and_clock(dir.path(), noop_fake_driver(), clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;

        // 1. stagnation -> retry_new_direction
        let t1 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(
                &t1.id,
                json!({ "status": "waiting_gate", "attempt": 3, "repeatFailCount": 2 }),
            )
            .await
            .unwrap();
        // Prevent background loop spawn from racing with assertions.
        supervisor
            .get_or_create_rt(&t1.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g1 = create_open_gate(
            &state,
            Some(&t1.id),
            "stagnation",
            "high",
            vec![
                GateChoice {
                    id: "retry_new_direction".into(),
                    label: "Retry".into(),
                },
                GateChoice {
                    id: "abort".into(),
                    label: "Abort".into(),
                },
            ],
            json!({}),
        )
        .await;
        let g1_res =
            resolve_and_notify(&state, &supervisor, &g1.id, "retry_new_direction", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g1_res)
            .await;
        let t1_after = state.store.get_task(&t1.id).await.unwrap().unwrap();
        assert_eq!(t1_after.status, "ready");
        assert_eq!(t1_after.repeat_fail_count, 0);
        assert!(t1_after.max_attempts > 3);

        // 2. stagnation -> abort
        let t2 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let g2 = create_open_gate(
            &state,
            Some(&t2.id),
            "stagnation",
            "high",
            vec![GateChoice {
                id: "abort".into(),
                label: "Abort".into(),
            }],
            json!({}),
        )
        .await;
        let g2_res = resolve_and_notify(&state, &supervisor, &g2.id, "abort", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g2_res)
            .await;
        assert_eq!(
            state.store.get_task(&t2.id).await.unwrap().unwrap().status,
            "cancelled"
        );

        // 3. budget (normal) -> continue_more & abort
        let t3 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t3.id, json!({ "status": "waiting_gate", "attempt": 4 }))
            .await
            .unwrap();
        supervisor
            .get_or_create_rt(&t3.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g3 = create_open_gate(
            &state,
            Some(&t3.id),
            "budget",
            "high",
            vec![GateChoice {
                id: "continue_more".into(),
                label: "Continue".into(),
            }],
            json!({}),
        )
        .await;
        let g3_res = resolve_and_notify(&state, &supervisor, &g3.id, "continue_more", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g3_res)
            .await;
        let t3_after = state.store.get_task(&t3.id).await.unwrap().unwrap();
        assert_eq!(t3_after.status, "ready");
        assert!(t3_after.max_attempts > 4);

        let t4 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let g4 = create_open_gate(
            &state,
            Some(&t4.id),
            "budget",
            "high",
            vec![GateChoice {
                id: "abort".into(),
                label: "Abort".into(),
            }],
            json!({}),
        )
        .await;
        let g4_res = resolve_and_notify(&state, &supervisor, &g4.id, "abort", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g4_res)
            .await;
        assert_eq!(
            state.store.get_task(&t4.id).await.unwrap().unwrap().status,
            "cancelled"
        );

        // 4. budget (workflowBudget: true) -> continue_more & abort
        let t5 = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t5.id, json!({ "status": "waiting_gate" }))
            .await
            .unwrap();
        // Keep loop_running=false to exercise the !loop_running patch path, while loop_lifecycle.running=true prevents spawn.
        supervisor
            .get_or_create_rt(&t5.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g5 = create_open_gate(
            &state,
            Some(&t5.id),
            "budget",
            "high",
            vec![GateChoice {
                id: "continue_more".into(),
                label: "Continue".into(),
            }],
            json!({ "workflowBudget": true }),
        )
        .await;
        let g5_res = resolve_and_notify(&state, &supervisor, &g5.id, "continue_more", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g5_res)
            .await;
        assert_eq!(
            state.store.get_task(&t5.id).await.unwrap().unwrap().status,
            "ready"
        );

        let t6 = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        let g6 = create_open_gate(
            &state,
            Some(&t6.id),
            "budget",
            "high",
            vec![GateChoice {
                id: "abort".into(),
                label: "Abort".into(),
            }],
            json!({ "workflowBudget": true }),
        )
        .await;
        let g6_res = resolve_and_notify(&state, &supervisor, &g6.id, "abort", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g6_res)
            .await;
        assert_eq!(
            state.store.get_task(&t6.id).await.unwrap().unwrap().status,
            "cancelled"
        );
    }

    #[tokio::test]
    async fn handle_gate_resolved_followup_verify_required_and_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor =
            make_supervisor_with_driver_and_clock(dir.path(), noop_fake_driver(), clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;

        // 1. verify_required -> accept_unverified
        let t1 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let g1 = create_open_gate(
            &state,
            Some(&t1.id),
            "verify_required",
            "high",
            vec![GateChoice {
                id: "accept_unverified".into(),
                label: "Accept".into(),
            }],
            json!({}),
        )
        .await;
        let g1_res =
            resolve_and_notify(&state, &supervisor, &g1.id, "accept_unverified", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g1_res)
            .await;
        assert_eq!(
            state.store.get_task(&t1.id).await.unwrap().unwrap().status,
            "done"
        );
        let evs = state.store.recent_events(&t1.id, 10).await;
        assert!(
            evs.iter()
                .any(|e| e.kind == workstation_protocol::event::TASK_DONE_KIND)
        );

        // 2. verify_required -> provide_and_retry with empty note re-opens verify_required gate
        let t2 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let g2 = create_open_gate(
            &state,
            Some(&t2.id),
            "verify_required",
            "high",
            vec![GateChoice {
                id: "provide_and_retry".into(),
                label: "Provide".into(),
            }],
            json!({}),
        )
        .await;
        let g2_res = resolve_and_notify(
            &state,
            &supervisor,
            &g2.id,
            "provide_and_retry",
            Some("   ".into()),
        )
        .await;
        supervisor
            .handle_gate_resolved_followup(&state, &g2_res)
            .await;
        assert_eq!(
            state.store.get_task(&t2.id).await.unwrap().unwrap().status,
            "waiting_gate"
        );
        let open_gates = state
            .store
            .list_gates(Some("open".into()), Some(t2.id.clone()), 10)
            .await
            .unwrap();
        assert_eq!(open_gates.len(), 1);
        assert_eq!(open_gates[0].kind, "verify_required");

        // 3. verify_required -> provide_and_retry with commands updates verify_commands & status=ready
        let t3 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        supervisor
            .get_or_create_rt(&t3.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g3 = create_open_gate(
            &state,
            Some(&t3.id),
            "verify_required",
            "high",
            vec![GateChoice {
                id: "provide_and_retry".into(),
                label: "Provide".into(),
            }],
            json!({}),
        )
        .await;
        let g3_res = resolve_and_notify(
            &state,
            &supervisor,
            &g3.id,
            "provide_and_retry",
            Some("cargo test\n./verify.sh".into()),
        )
        .await;
        supervisor
            .handle_gate_resolved_followup(&state, &g3_res)
            .await;
        let t3_after = state.store.get_task(&t3.id).await.unwrap().unwrap();
        assert_eq!(t3_after.status, "ready");
        assert_eq!(t3_after.verify_commands, vec!["cargo test", "./verify.sh"]);

        // 4. verify_required -> abort
        let t4 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let g4 = create_open_gate(
            &state,
            Some(&t4.id),
            "verify_required",
            "high",
            vec![GateChoice {
                id: "abort".into(),
                label: "Abort".into(),
            }],
            json!({}),
        )
        .await;
        let g4_res = resolve_and_notify(&state, &supervisor, &g4.id, "abort", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g4_res)
            .await;
        assert_eq!(
            state.store.get_task(&t4.id).await.unwrap().unwrap().status,
            "cancelled"
        );

        // 5. interrupted (autonomy) -> resume_interrupted
        let t5 = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t5.id, json!({ "status": "paused", "repeatFailCount": 2 }))
            .await
            .unwrap();
        supervisor
            .get_or_create_rt(&t5.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g5 = create_open_gate(
            &state,
            Some(&t5.id),
            "interrupted",
            "medium",
            vec![GateChoice {
                id: "resume_interrupted".into(),
                label: "Resume".into(),
            }],
            json!({}),
        )
        .await;
        let g5_res =
            resolve_and_notify(&state, &supervisor, &g5.id, "resume_interrupted", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g5_res)
            .await;
        let t5_after = state.store.get_task(&t5.id).await.unwrap().unwrap();
        assert_eq!(t5_after.status, "ready");
        assert_eq!(t5_after.repeat_fail_count, 0);

        // 6. interrupted (workflow parent + paused child) -> cancels child gate & sets both ready
        let parent = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        let child = create_test_task_with(
            &state,
            json!({
                "mode": "task",
                "cwd": ws_dir.to_string_lossy(),
                "driverKind": "omp-rpc",
                "parentTaskId": parent.id,
            }),
        )
        .await;
        state
            .store
            .patch_task(&parent.id, json!({ "status": "paused" }))
            .await
            .unwrap();
        state
            .store
            .patch_task(&child.id, json!({ "status": "paused" }))
            .await
            .unwrap();
        supervisor
            .get_or_create_rt(&parent.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        supervisor
            .get_or_create_rt(&child.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let child_gate = create_open_gate(
            &state,
            Some(&child.id),
            "interrupted",
            "medium",
            vec![GateChoice {
                id: "resume_interrupted".into(),
                label: "Resume".into(),
            }],
            json!({}),
        )
        .await;
        let parent_gate = create_open_gate(
            &state,
            Some(&parent.id),
            "interrupted",
            "medium",
            vec![GateChoice {
                id: "resume_interrupted".into(),
                label: "Resume".into(),
            }],
            json!({}),
        )
        .await;
        let pg_res = resolve_and_notify(
            &state,
            &supervisor,
            &parent_gate.id,
            "resume_interrupted",
            None,
        )
        .await;
        supervisor
            .handle_gate_resolved_followup(&state, &pg_res)
            .await;
        assert_eq!(
            state
                .store
                .get_gate(&child_gate.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "cancelled"
        );
        assert_eq!(
            state
                .store
                .get_task(&child.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "ready"
        );
        assert_eq!(
            state
                .store
                .get_task(&parent.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "ready"
        );
    }

    #[tokio::test]
    async fn handle_gate_resolved_followup_workflow_infra_and_cancelled_guard() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor =
            make_supervisor_with_driver_and_clock(dir.path(), noop_fake_driver(), clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;

        // 1. workflow_node_failed -> abort, fail_workflow, retry_node
        let t_abort = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        let g_abort = create_open_gate(
            &state,
            Some(&t_abort.id),
            "workflow_node_failed",
            "high",
            vec![GateChoice {
                id: "abort".into(),
                label: "Abort".into(),
            }],
            json!({}),
        )
        .await;
        let g_abort_res = resolve_and_notify(&state, &supervisor, &g_abort.id, "abort", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g_abort_res)
            .await;
        assert_eq!(
            state
                .store
                .get_task(&t_abort.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "cancelled"
        );
        assert!(
            supervisor
                .get_or_create_rt(&t_abort.id)
                .await
                .flags
                .cancel_requested
                .load(Ordering::SeqCst)
        );

        let t_fail = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t_fail.id, json!({ "status": "waiting_gate" }))
            .await
            .unwrap();
        supervisor
            .get_or_create_rt(&t_fail.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g_fail = create_open_gate(
            &state,
            Some(&t_fail.id),
            "workflow_node_failed",
            "high",
            vec![GateChoice {
                id: "fail_workflow".into(),
                label: "Fail".into(),
            }],
            json!({}),
        )
        .await;
        let g_fail_res =
            resolve_and_notify(&state, &supervisor, &g_fail.id, "fail_workflow", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g_fail_res)
            .await;
        assert_eq!(
            state
                .store
                .get_task(&t_fail.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "ready"
        );

        let t_retry = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t_retry.id, json!({ "status": "waiting_gate" }))
            .await
            .unwrap();
        supervisor
            .get_or_create_rt(&t_retry.id)
            .await
            .loop_lifecycle
            .lock()
            .running = true;
        let g_retry = create_open_gate(
            &state,
            Some(&t_retry.id),
            "workflow_node_failed",
            "high",
            vec![GateChoice {
                id: "retry_node".into(),
                label: "Retry".into(),
            }],
            json!({}),
        )
        .await;
        let g_retry_res =
            resolve_and_notify(&state, &supervisor, &g_retry.id, "retry_node", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g_retry_res)
            .await;
        assert_eq!(
            state
                .store
                .get_task(&t_retry.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "ready"
        );

        // 2. workflow_approval -> approve & reject
        for (choice, label) in [("approve", "Approve"), ("reject", "Reject")] {
            let tw = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
            state
                .store
                .patch_task(&tw.id, json!({ "status": "waiting_gate" }))
                .await
                .unwrap();
            supervisor
                .get_or_create_rt(&tw.id)
                .await
                .loop_lifecycle
                .lock()
                .running = true;
            let gw = create_open_gate(
                &state,
                Some(&tw.id),
                "workflow_approval",
                "medium",
                vec![GateChoice {
                    id: choice.into(),
                    label: label.into(),
                }],
                json!({}),
            )
            .await;
            let gw_res = resolve_and_notify(&state, &supervisor, &gw.id, choice, None).await;
            supervisor
                .handle_gate_resolved_followup(&state, &gw_res)
                .await;
            assert_eq!(
                state.store.get_task(&tw.id).await.unwrap().unwrap().status,
                "ready"
            );
        }

        // 3. infra_paused, pool_exhausted, device_busy -> retry & abort
        for (kind, retry_choice) in [
            ("infra_paused", "retry_launch"),
            ("pool_exhausted", "retry_pool"),
            ("device_busy", "retry_launch"),
        ] {
            let ti = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
            state
                .store
                .patch_task(
                    &ti.id,
                    json!({ "status": "waiting_gate", "repeatFailCount": 1 }),
                )
                .await
                .unwrap();
            supervisor
                .get_or_create_rt(&ti.id)
                .await
                .loop_lifecycle
                .lock()
                .running = true;
            let gi = create_open_gate(
                &state,
                Some(&ti.id),
                kind,
                "medium",
                vec![GateChoice {
                    id: retry_choice.into(),
                    label: "Retry".into(),
                }],
                json!({}),
            )
            .await;
            let gi_res = resolve_and_notify(&state, &supervisor, &gi.id, retry_choice, None).await;
            supervisor
                .handle_gate_resolved_followup(&state, &gi_res)
                .await;
            let ti_after = state.store.get_task(&ti.id).await.unwrap().unwrap();
            assert_eq!(ti_after.status, "ready");
            assert_eq!(ti_after.repeat_fail_count, 0);

            let ti_abort = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
            let gi_abort = create_open_gate(
                &state,
                Some(&ti_abort.id),
                kind,
                "medium",
                vec![GateChoice {
                    id: "abort".into(),
                    label: "Abort".into(),
                }],
                json!({}),
            )
            .await;
            let gi_abort_res =
                resolve_and_notify(&state, &supervisor, &gi_abort.id, "abort", None).await;
            supervisor
                .handle_gate_resolved_followup(&state, &gi_abort_res)
                .await;
            assert_eq!(
                state
                    .store
                    .get_task(&ti_abort.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .status,
                "cancelled"
            );
        }

        // 4. Cancelled-task guard: non-permission gate on cancelled task is a no-op.
        let t_cancelled = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&t_cancelled.id, json!({ "status": "cancelled" }))
            .await
            .unwrap();
        let g_noop = create_open_gate(
            &state,
            Some(&t_cancelled.id),
            "stagnation",
            "high",
            vec![GateChoice {
                id: "retry_new_direction".into(),
                label: "Retry".into(),
            }],
            json!({}),
        )
        .await;
        let g_noop_res =
            resolve_and_notify(&state, &supervisor, &g_noop.id, "retry_new_direction", None).await;
        supervisor
            .handle_gate_resolved_followup(&state, &g_noop_res)
            .await;
        assert_eq!(
            state
                .store
                .get_task(&t_cancelled.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "cancelled"
        );
    }
}
