use super::{ApplyGraphOutcome, InstanceGraphAppService, truncate_str};
use crate::error::AppError;
use crate::ports::{OutboxEvent, UnitOfWork};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use workstation_domain::planner::PlannedMutation;
use workstation_domain::{DomainError, WorkflowSpec};
use workstation_protocol::WorkflowMutationResponse;

pub(super) const GRAPH_IDEM_SCOPE: &str = "workflow.graph";

pub(super) struct PlannedTx {
    pub(super) plan: PlannedMutation,
    pub(super) ops_json: Value,
    pub(super) layout: Option<Value>,
    pub(super) extra_result: Option<Value>,
}

type PlanGraphFn = Box<
    dyn FnOnce(
            &WorkflowSpec,
            &std::collections::HashMap<String, workstation_domain::planner::NodeRuntimeInfo>,
            i64,
        ) -> Result<PlannedTx, AppError>
        + Send
        + 'static,
>;

pub(super) struct GraphTxArgs {
    pub(super) task_id: String,
    pub(super) expected_gv: Option<i64>,
    pub(super) idem_key: Option<String>,
    pub(super) actor: String,
    pub(super) reason: String,
    pub(super) revive: bool,
    pub(super) default_reason: String,
    pub(super) plan_fn: PlanGraphFn,
}

fn workstation_domain_builtin_spec(objective: &str) -> workstation_domain::WorkflowSpec {
    workstation_domain::builtin_workflow_with_verify(objective, None, &[])
}

/// 将 applySpec 等附加字段并入 typed 结果（applied/diff 提升；其余进 extra）。
fn merge_extra_result(
    mut res: WorkflowMutationResponse,
    extra: Option<Value>,
) -> WorkflowMutationResponse {
    let Some(Value::Object(map)) = extra else {
        return res;
    };
    for (k, v) in map {
        match k.as_str() {
            "applied" => res.applied = v.as_bool(),
            "noop" => res.noop = v.as_bool(),
            _ => {
                res.extra.insert(k, v);
            }
        }
    }
    res
}

fn parse_idem_snapshot(stored: &str) -> Result<WorkflowMutationResponse, AppError> {
    serde_json::from_str(stored).map_err(|e| {
        AppError::infra(
            "INTERNAL_ERROR",
            format!("幂等快照反序列化失败: {}", e),
            false,
        )
    })
}

impl<U: UnitOfWork> InstanceGraphAppService<U> {
    pub(super) async fn run_graph_tx(
        &self,
        args: GraphTxArgs,
    ) -> Result<ApplyGraphOutcome, AppError> {
        let now_ms = self.clock.now_ms();
        let scope = GRAPH_IDEM_SCOPE.to_string();
        let idem_key = args.idem_key.filter(|s| !s.trim().is_empty());
        let task_id = args.task_id.clone();
        let default_reason = if args.reason.is_empty() {
            args.default_reason.clone()
        } else {
            args.reason.clone()
        };
        let actor_s = truncate_str(&args.actor, 120);
        let reason_s = truncate_str(&default_reason, 500);
        let plan_fn = args.plan_fn;
        let expected_gv = args.expected_gv;
        let revive = args.revive;

        let (result, cancel_child_ids, should_spawn, replayed) = self.uow.run(Box::new(move |tx, events| {
            if let Some(key) = &idem_key
                && let Some(stored) = tx.idempotency_lookup(&scope, &task_id, key)? {
                    let mut res = parse_idem_snapshot(&stored)?;
                    if res.spec.is_null() {
                        let (spec_js, lay_js) = tx.load_spec_and_layout(&task_id)?;
                        res.spec = spec_js
                            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                            .unwrap_or(Value::Null);
                        if res.layout.is_null() || res.layout == json!({}) {
                            res.layout = lay_js
                                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                                .unwrap_or_else(|| json!({}));
                        }
                    }
                    if res.layout.is_null() {
                        let (_, lay_js) = tx.load_spec_and_layout(&task_id)?;
                        res.layout = lay_js
                            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                            .unwrap_or_else(|| json!({}));
                    }
                    res.task_id = task_id.clone();
                    res.idempotent_replay = true;
                    res.parent_should_run = false;
                    res.should_start_loop = false;
                    res.rewired_edges = Vec::new();
                    // warnings 保留快照值；缺省时保持空 Vec。
                    return Ok((res, Vec::new(), false, true));
                }

            let header = tx.task_header(&task_id)?.ok_or_else(|| DomainError::not_found("任务", &task_id))?;
            if header.mode != "workflow" {
                return Err(DomainError::invalid(format!("只有 mode=workflow 的任务支持动态图编辑（当前 mode={}）", header.mode)).into());
            }
            let cur_gv = header.graph_version;
            if let Some(exp) = expected_gv
                && exp != cur_gv {
                    return Err(DomainError::VersionConflict { expected: exp, actual: cur_gv }.into());
                }

            let (spec_js, layout_js) = tx.load_spec_and_layout(&task_id)?;
            let mut cur_spec: WorkflowSpec = match spec_js.as_deref() {
                Some(s) => serde_json::from_str(s).map_err(|e| AppError::infra("INTERNAL_ERROR", format!("存储的工作流定义解析失败: {}", e), false))?,
                None => workstation_domain_builtin_spec(&header.objective),
            };
            cur_spec.graph_version = cur_gv;
            let cur_rows = tx.runtime_states(&task_id)?;

            let out = (plan_fn)(&cur_spec, &cur_rows, cur_gv)?;
            workstation_domain::validate_dag_domain(&out.plan.next_spec)?;

            let next_gv = cur_gv.max(1) + 1;
            let mut next_spec = out.plan.next_spec.clone();
            next_spec.graph_version = next_gv;
            let layout_str_opt = out.layout.as_ref().map(|l| l.to_string());

            let cur_lay: Value = layout_js.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!({}));
            let lay_unchanged = match &layout_str_opt {
                None => true,
                Some(ls) => serde_json::from_str::<Value>(ls).ok() == Some(cur_lay.clone()),
            };
            let nodes_same = next_spec.nodes == cur_spec.nodes;
            let spec_meta_same = next_spec.max_parallel == cur_spec.max_parallel && next_spec.name == cur_spec.name;
            if nodes_same && spec_meta_same && out.plan.node_writes.is_empty()
                && out.plan.cancel_gate_node_ids.is_empty() && out.plan.cancel_child_task_ids.is_empty()
                && out.plan.rewired_edges.is_empty() && !out.plan.parent_should_run && lay_unchanged
            {
                let res = merge_extra_result(
                    WorkflowMutationResponse {
                        task_id: task_id.clone(),
                        graph_version: cur_gv,
                        previous_version: cur_gv,
                        spec: serde_json::to_value(&cur_spec).unwrap_or(Value::Null),
                        layout: cur_lay,
                        idempotent_replay: false,
                        parent_should_run: false,
                        should_start_loop: false,
                        rewired_edges: Vec::new(),
                        warnings: out.plan.warnings.clone(),
                        cancel_running_node_ids: Vec::new(),
                        noop: Some(true),
                        applied: None,
                        extra: BTreeMap::new(),
                    },
                    out.extra_result,
                );
                return Ok((res, Vec::new(), false, false));
            }

            let spec_json = serde_json::to_string(&next_spec).map_err(|e| AppError::infra("INTERNAL_ERROR", e.to_string(), false))?;
            tx.save_graph_spec(&task_id, &spec_json, layout_str_opt.as_deref(), next_gv, now_ms)?;
            tx.write_node_rows(&task_id, &out.plan.node_writes, now_ms)?;

            if !out.plan.cancel_gate_node_ids.is_empty() {
                let cancelled = tx.cancel_open_gates_for_nodes(&task_id, &out.plan.cancel_gate_node_ids, now_ms)?;
                for gid in cancelled {
                    events.push(OutboxEvent {
                        task_id: Some(task_id.clone()),
                        run_id: None,
                        kind: "gate_cancelled".to_string(),
                        payload: json!({ "gateId": gid, "reason": "workflow_graph_mutation" }).into(),
                    });
                }
            }

            tx.prune_graph_history(&task_id, next_gv - 100, now_ms)?;
            tx.insert_graph_version(crate::ports::GraphVersionInsert {
                task_id: &task_id,
                graph_version: next_gv,
                previous_version: cur_gv,
                spec_json: &spec_json,
                ops_json: &out.ops_json.to_string(),
                actor: &actor_s,
                reason: &reason_s,
                idem_key: idem_key.as_deref(),
                now_ms,
            })?;

            let should_spawn = out.plan.parent_should_run && revive;
            if should_spawn {
                tx.revive_task_to_ready(&task_id)?;
            } else {
                tx.clear_waiting_gate_if_no_open_gates(&task_id)?;
            }

            let ops_arr = if out.ops_json.is_array() { out.ops_json.clone() } else { json!([out.ops_json]) };
            let payload = json!({
                "graphVersion": next_gv, "previousVersion": cur_gv,
                "actor": actor_s, "reason": reason_s, "ops": ops_arr, "opsCount": ops_arr.as_array().map(|a| a.len()).unwrap_or(0),
                "rewiredEdges": out.plan.rewired_edges, "warnings": out.plan.warnings,
                "diffSummary": out.extra_result.as_ref().and_then(|e| e.get("diff")).and_then(|d| d.get("summary")).cloned().unwrap_or(Value::Null),
            });
            events.push(OutboxEvent {
                task_id: Some(task_id.clone()),
                run_id: None,
                kind: "workflow_graph_mutated".to_string(),
                payload: payload.clone().into(),
            });

            let effective_layout: Value = match layout_str_opt.as_deref() {
                Some(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                None => cur_lay.clone(),
            };
            let mut result = WorkflowMutationResponse {
                task_id: task_id.clone(),
                graph_version: next_gv,
                previous_version: cur_gv,
                spec: serde_json::to_value(&next_spec).unwrap_or(Value::Null),
                layout: effective_layout,
                idempotent_replay: false,
                parent_should_run: out.plan.parent_should_run,
                should_start_loop: should_spawn,
                rewired_edges: out.plan.rewired_edges.clone(),
                warnings: out.plan.warnings.clone(),
                cancel_running_node_ids: out.plan.cancel_running_node_ids.clone(),
                noop: None,
                applied: None,
                extra: BTreeMap::new(),
            };
            result.extra.insert("mutation".into(), payload);
            result = merge_extra_result(result, out.extra_result);
            if let Some(key) = &idem_key {
                let snap = serde_json::to_string(&result).map_err(|e| {
                    AppError::infra("INTERNAL_ERROR", format!("幂等快照序列化失败: {}", e), false)
                })?;
                tx.idempotency_record(&scope, &task_id, key, &snap, now_ms)?;
            }
            Ok((result, out.plan.cancel_child_task_ids, should_spawn, false))
        })).await?;

        let _ = replayed;
        Ok(ApplyGraphOutcome {
            result,
            cancel_child_task_ids: cancel_child_ids,
            should_spawn,
        })
    }
}
