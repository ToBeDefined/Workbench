use super::helpers::{
    build_choices_from_acp, command_sig, is_allow_choice, pick_acp_option, pick_omp_option, short6,
    worst_policy_decision_with_rules,
};
use super::{Clock, Supervisor, TaskRuntime};
use crate::AppState;
use crate::drivers::UiResponder;
use crate::policy;
use crate::types::*;
use crate::verify;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;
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
        let gate_rx = &mut gate_rx;
        if method == "acp_fs_write" {
            let raw_id = params.get("rawId").cloned().unwrap_or(Value::Null);
            let p = params.get("path").and_then(Value::as_str).unwrap_or("");
            let content = params.get("content").and_then(Value::as_str).unwrap_or("");
            let task_opt = state.store.get_task(task_id).await.ok().flatten();
            if let Some(t) = &task_opt
                && supervisor_policy::is_plan_write_blocked(t.plan_mode, t.plan_phase.as_deref())
            {
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "plan_mode_write_blocked",
                        json!({ "path": p, "planPhase": t.plan_phase }),
                    )
                    .await
                    .ok();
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
                        let base = std::fs::canonicalize(&eff_cwd)
                            .unwrap_or_else(|_| PathBuf::from(&eff_cwd));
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
                    responder.reply_acp_error(
                        raw_id.clone(),
                        -32003,
                        &format!("write failed: {}", e),
                    );
                    return;
                }
                AutoWriteOutcome::NeedsGate { is_prot_or_out } => is_prot_or_out,
            };
            // Outside workspace / sensitive dir / protected verification file: require explicit human Gate approval.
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
            let (g, _) = match state.store.create_gate(Some(task_id.to_string()), "permission", title_txt, &summary_txt, "high", &json!({ "kind": "file_write", "path": p_abs_str, "bytes": content.len(), "contentDigest": crate::types::action_digest(&json!(content)) }), vec![
                GateChoice { id: "allow_once".into(), label: "批准一次".into() }, GateChoice { id: "reject_once".into(), label: "拒绝".into() },
            ], Some("reject_once".into()), json!({ "path": p_abs_str, "content": content }), None).await {
                Ok(v) => v, Err(e) => { responder.reply_acp_error(raw_id.clone(), -32603, &format!("cannot create approval gate: {}", e.message)); return; }
            };
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            match wait_gate_choice(
                state,
                &g.id,
                gate_rx,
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
                Some(_) => {
                    responder.reply_acp_error(raw_id.clone(), -32001, "write denied by user")
                }
                None => {
                    responder.reply_acp_error(raw_id.clone(), -32004, "write approval timed out")
                }
            }
            return;
        }

        if method == "acp_permission" {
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
                        state
                            .store
                            .append_event(
                                Some(task_id.to_string()),
                                None,
                                "policy_auto_allowed",
                                json!({ "title": title, "policy": "plan_mode_readonly" }),
                            )
                            .await
                            .ok();
                        return;
                    }
                } else {
                    state
                        .store
                        .append_event(
                            Some(task_id.to_string()),
                            None,
                            "plan_mode_command_blocked",
                            json!({ "title": title, "command": eval_target, "planPhase": t.plan_phase }),
                        )
                        .await
                        .ok();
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
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "policy_auto_allowed",
                        json!({ "title": title, "policy": policy_reason }),
                    )
                    .await
                    .ok();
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
            let action = json!({ "kind": "acp_permission", "toolCallId": tool.get("toolCallId"), "command": command, "title": title, "riskClass": decide.risk_class });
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
                    gate_rx,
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
                        if is_allow
                            && decide.risk_class != "high"
                            && decide.risk_class != "critical"
                        {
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
            return;
        }

        // omp extension_ui_request (aligned with omp RPC v2 ExtensionUiRequest schema)
        // Fire-and-forget notifications in omp never register a pendingRequests entry: never reply or open a Gate for them.
        match method {
            "notify" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "notice", "message": params.get("message").and_then(Value::as_str).unwrap_or(""),
                    "notifyType": params.get("notifyType").cloned().unwrap_or(Value::Null)
                }));
                return;
            }
            "setStatus" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "status", "statusKey": params.get("statusKey").cloned().unwrap_or(Value::Null),
                    "statusText": params.get("statusText").cloned().unwrap_or(Value::Null)
                }));
                return;
            }
            "setWidget" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "widget", "widgetKey": params.get("widgetKey").cloned().unwrap_or(Value::Null),
                    "widgetLines": params.get("widgetLines").cloned().unwrap_or(Value::Null),
                    "widgetPlacement": params.get("widgetPlacement").cloned().unwrap_or(Value::Null)
                }));
                return;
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
                return;
            }
            "set_editor_text" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "editor_text", "text": params.get("text").and_then(Value::as_str).unwrap_or("")
                }));
                return;
            }
            "open_url" => {
                let url = params.get("url").and_then(Value::as_str).unwrap_or("");
                state.store.append_event(Some(task_id.to_string()), None, "agent_open_url", json!({
                    "url": truncate_chars(url, 500),
                    "instructions": truncate_chars(params.get("instructions").and_then(Value::as_str).unwrap_or(""), 300)
                })).await.ok();
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({ "kind": "open_url", "url": url }),
                );
                return;
            }
            "cancel" => {
                // omp timed out or aborted a dialog and removed pendingRequests[targetId]: close our matching Gate and do not reply.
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
                            state.hub.publish_push("overview", json!({ "reason": "gate_cancelled", "gateId": g.id, "taskId": task_id }));
                        }
                    }
                }
                return;
            }
            _ => {}
        }

        // HTML form (would require WebView which is forbidden) and opt-in `ask` dialog: reply with schema-valid cancel immediately.
        if method == "form" || method == "ask" {
            state.store.append_event(Some(task_id.to_string()), None, "ui_dialog_auto_cancelled", json!({
                "method": method, "title": params.get("title").and_then(Value::as_str).unwrap_or(""),
                "reason": "dialog kind not renderable without WebView or requires opt-in"
            })).await.ok();
            responder.reply_ui(&id, json!({ "cancelled": true }));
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
        let task = state.store.get_task(task_id).await.ok().flatten();
        let cwd = task
            .as_ref()
            .map(|t| t.effective_cwd.clone())
            .unwrap_or_default();
        let prof = task
            .as_ref()
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into());

        let is_permission = supervisor_policy::classify_ui_dialog_is_permission(
            method,
            approval_flag,
            command,
            &options,
        );

        if is_permission {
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
                command,
                &title,
                &summary,
                &cwd,
                &prof,
                &active_rules,
            );
            if let Some(t) = &task
                && supervisor_policy::is_plan_write_blocked(t.plan_mode, t.plan_phase.as_deref())
            {
                if policy::is_readonly_plan_shell_command(&best_cmd) {
                    self.reply_omp_allow(responder, &id, method, &options);
                    state
                        .store
                        .append_event(
                            Some(task_id.to_string()),
                            None,
                            "policy_auto_allowed",
                            json!({ "title": title, "policy": "plan_mode_readonly" }),
                        )
                        .await
                        .ok();
                    return;
                }
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "plan_mode_command_blocked",
                        json!({ "title": title, "command": best_cmd, "planPhase": t.plan_phase }),
                    )
                    .await
                    .ok();
                self.reply_omp_reject(responder, &id, method, &options);
                return;
            }
            let sig = command_sig(&best_cmd, &title);
            let session_ok = dec.risk_class != "critical"
                && dec.risk_class != "high"
                && sig
                    .as_ref()
                    .is_some_and(|s| rt.allowed_signatures.lock().contains(s));
            if dec.allowed_without_gate || session_ok {
                self.reply_omp_allow(responder, &id, method, &options);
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
                        json!({ "title": title, "policy": policy_reason }),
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
                method,
                &dec.risk_class,
                can_allow_workspace,
            );
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
                m.insert("command".into(), json!(best_cmd));
            }
            let action = json!({ "kind": "shell_permission", "command": best_cmd, "title": title, "method": method, "riskClass": dec.risk_class });
            if let Ok((g, _)) = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "permission",
                    &title,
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
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms, self.clock.as_ref())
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
                                self.reply_omp_allow(responder, &id, method, &options);
                            } else {
                                self.reply_omp_reject(responder, &id, method, &options);
                            }
                            state
                                .store
                                .patch_task(task_id, json!({ "status": "running" }))
                                .await
                                .ok();
                        }
                        // status != resolved means omp itself cancelled/expired the dialog: pendingRequests already cleaned, do not reply.
                    }
                    None => {
                        let _ = state.store.cancel_gate_from_driver(&g.id).await;
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        if method == "input" || method == "editor" {
            let prefill = params.get("prefill").and_then(Value::as_str).unwrap_or("");
            let is_secret = params
                .get("secret")
                .or_else(|| params.get("isSecret"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let is_multiline = !is_secret
                && params
                    .get("multiline")
                    .and_then(Value::as_bool)
                    .unwrap_or(method == "editor");
            let sum = if is_secret {
                format!("敏感输入请求（内容不回显在摘要）: {}", title)
            } else if !prefill.is_empty() {
                format!(
                    "{}\n预填内容：{}\n（备注/输入框填写自定义内容后选「提交输入」，直接选提交则采用预填内容）",
                    title,
                    truncate_chars(prefill, 600)
                )
            } else {
                format!("{}\n（在备注/输入框填写文本并选择「提交输入」）", title)
            };
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
                m.insert("method".into(), json!(method));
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
                    &title,
                    &sum,
                    "medium",
                    &json!({ "kind": "input_request", "method": method, "title": title }),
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
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms, self.clock.as_ref())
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
                            responder.reply_ui(&id, json!({ "value": val }));
                        } else {
                            if is_secret {
                                let _ = self.take_ephemeral_secret_input(&g.id);
                            }
                            responder.reply_ui(&id, json!({ "cancelled": true }));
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
                    } // driver cancelled
                    None => {
                        if is_secret {
                            let _ = self.take_ephemeral_secret_input(&g.id);
                        }
                        let _ = state.store.cancel_gate_from_driver(&g.id).await;
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        // Non-permission `select` with real choices: present the actual option strings and return the chosen string in `value`.
        if method == "select" && !options.is_empty() {
            let usable: Vec<String> = options
                .iter()
                .filter(|o| o.chars().count() <= 200)
                .take(50)
                .cloned()
                .collect();
            if usable.is_empty() {
                responder.reply_ui(&id, json!({ "cancelled": true }));
                return;
            }
            let init_idx = params
                .get("initialIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let rec = usable.get(init_idx).or_else(|| usable.first()).cloned();
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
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
                    &title,
                    &truncate_chars(&summary, 600),
                    "medium",
                    &json!({ "kind": "select_request", "method": method, "title": title }),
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
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms, self.clock.as_ref())
                    .await
                {
                    Some(res) if res.status == "resolved" => {
                        if let Some(c) = res.choice.filter(|c| usable.iter().any(|u| u == c)) {
                            responder.reply_ui(&id, json!({ "value": c }));
                        } else {
                            responder.reply_ui(&id, json!({ "cancelled": true }));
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
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
        }

        // Fallback: never leave an unknown interactive dialog hanging forever without a protocol-valid reply.
        responder.reply_ui(&id, json!({ "cancelled": true }));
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
            "stagnation" => {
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
                    self.ensure_loop_running(state.clone(), tid, Some("人工已审阅停滞现场并批准换方向继续。请彻底放弃此前已证伪的实现思路，分析根因后采用不同方案修复，直到通过 Core 独立验收。".into())).await.ok();
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "budget" => {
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
                    state.store.patch_task(tid, json!({ "status": "ready", "maxAttempts": next_max, "repeatFailCount": 0 })).await.ok();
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
            "verify_required" => {
                if choice == "accept_unverified" {
                    state.store.patch_task(tid, json!({ "status": "done", "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 })).await.ok();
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
                    state.store.append_task_done(tid, None, workstation_protocol::TaskDonePayload::new("人工在 verify_required 门禁明确确认接受未验证交付（未执行命令级验收）").with_verification_kind("human_accepted_unverified")).await.ok();
                    state.hub.publish_push("overview", json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": tid }));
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
                        let _ = state.store.create_gate(Some(tid.clone()), "verify_required", "补充验收命令不能为空",
                            "上一次选择了「补充命令后重验」，但备注中没有可执行的命令。请在备注/输入框中按行写入验收命令（例如：cargo test 或 ./verify.sh）后再次提交。",
                            "high", &json!({ "kind": "verify_required", "retryOf": gate.id }),
                            vec![
                                GateChoice { id: "provide_and_retry".into(), label: "补充命令后重验（备注填写命令）".into() },
                                GateChoice { id: "accept_unverified".into(), label: "接受未验证交付（明确知情确认）".into() },
                                GateChoice { id: "abort".into(), label: "终止任务".into() },
                            ], Some("provide_and_retry".into()), json!({}), None).await.ok();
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
                    for sp in
                        verify::extract_script_protected_paths(&cmds, std::path::Path::new(&cwd))
                    {
                        if !prot.contains(&sp) {
                            prot.push(sp);
                        }
                    }
                    state.store.patch_task(tid, json!({ "status": "ready", "verifyCommands": cmds, "protectedPaths": prot, "activeRunId": Value::Null, "repeatFailCount": 0, "failureSig": "" })).await.ok();
                    self.ensure_loop_running(state.clone(), tid, Some("人工已补充独立验收命令。请核对当前实现是否满足原始目标，确认后由 Core 运行新验收命令独立复验。".into())).await.ok();
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "plan_approval" => {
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
                        .upsert_work_unit(
                            tid,
                            &format!("wu_{}_0", short6(tid)),
                            "理解与设计",
                            "done",
                        )
                        .await
                        .ok();
                    state
                        .store
                        .upsert_work_unit(
                            tid,
                            &format!("wu_{}_1", short6(tid)),
                            "代码实现",
                            "running",
                        )
                        .await
                        .ok();
                    state
                        .store
                        .append_event(
                            Some(tid.clone()),
                            None,
                            "plan_approved",
                            json!({ "gateId": gate.id }),
                        )
                        .await
                        .ok();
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
                    state
                        .store
                        .append_event(
                            Some(tid.clone()),
                            None,
                            "plan_revision_requested",
                            json!({ "gateId": gate.id, "feedback": fb }),
                        )
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "plan_revision_requested", "taskId": tid }),
                    );
                    let rev_prompt =
                        supervisor_policy::build_plan_mode_prompt(&objective, Some(fb));
                    self.ensure_loop_running(state.clone(), tid, Some(rev_prompt))
                        .await
                        .ok();
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "interrupted" => {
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
            "workflow_node_failed" => {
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
            "workflow_approval" => {
                let rt = self.get_or_create_rt(tid).await;
                rt.wf_notify.notify_waiters();
                if !matches!(cur_status.as_str(), "done" | "cancelled" | "failed") {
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
            "infra_paused" | "pool_exhausted" | "device_busy" => {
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
            _ => {}
        }
    }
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
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};
    use tokio::sync::mpsc;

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
}
