use super::params::{encode_dto, parse_create_token, parse_pool_import, req_str};
use crate::server::need_scope;
use crate::types::*;
use serde_json::Value;
use std::sync::Arc;
use workstation_application::policy::ActorContext;

pub(super) async fn dispatch_method(
    state: &Arc<crate::AppState>,
    auth: &crate::server::ConnAuth,
    actor: &ActorContext,
    method: &str,
    params: Value,
) -> RpcResult<Value> {
    // RPC 边界：AppState → AppHandles，Port 层不再整体借用 AppState。
    let system_ports = state
        .app_runtime
        .system_port(crate::app_runtime::AppHandles::from_state(state));
    match method {
        "system.health" | "server.info" => {
            need_scope(auth, "local:read")?;
            encode_dto(
                system_ports
                    .service()
                    .health(actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "system.schemas" => encode_dto(system_ports.service().schemas()),

        "system.capabilities" => encode_dto(
            system_ports
                .service()
                .capabilities(actor)
                .await
                .map_err(RpcError::from)?,
        ),

        "workstation.launch" => {
            need_scope(auth, "task:submit")?;
            let req: workstation_protocol::LaunchRequest = serde_json::from_value(params)
                .map_err(|e| RpcError::invalid(format!("invalid launch params: {}", e)))?;
            encode_dto(
                system_ports
                    .service()
                    .launch(req, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "workstation.overview" => {
            need_scope(auth, "task:read")?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(100);
            let archive = workstation_protocol::ArchiveFilter::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .overview(limit, archive, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "workstation.mission" => {
            need_scope(auth, "task:read")?;
            let tid = req_str(&params, "taskId", "taskId required")?;
            encode_dto(
                system_ports
                    .service()
                    .mission(tid, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "workstation.resources" => {
            need_scope(auth, "local:read")?;
            encode_dto(
                system_ports
                    .service()
                    .resources()
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "events.subscribe" => {
            need_scope(auth, "task:read")?;
            encode_dto(system_ports.service().events_subscribe())
        }

        "pool.list" => {
            need_scope(auth, "local:read")?;
            encode_dto(
                system_ports
                    .service()
                    .pool_list()
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "pool.import" => {
            need_scope(auth, "local:control")?;
            let (paths, labels, reset_cmd) = parse_pool_import(&params);
            encode_dto(
                system_ports
                    .service()
                    .pool_import(paths, labels, reset_cmd, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "pool.release" => {
            need_scope(auth, "local:control")?;
            let sid = req_str(&params, "slotId", "slotId required")?;
            let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
            let quarantine = params
                .get("quarantine")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            encode_dto(
                system_ports
                    .service()
                    .pool_release(sid, tid, quarantine)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "worktree.remove" => {
            need_scope(auth, "local:control")?;
            let input = workstation_application::WorktreeRemoveInput::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .worktree_remove(input)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "worktree.prune" => {
            need_scope(auth, "local:control")?;
            let input = workstation_application::WorktreePruneInput::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .worktree_prune(input)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "device.list" => {
            need_scope(auth, "local:read")?;
            encode_dto(
                system_ports
                    .service()
                    .device_list()
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "device.acquire" => {
            need_scope(auth, "local:control")?;
            let did = req_str(&params, "deviceId", "deviceId required")?;
            let tid = req_str(&params, "taskId", "taskId required")?;
            let ttl = params
                .get("ttlMs")
                .and_then(Value::as_i64)
                .unwrap_or(30 * 60_000);
            encode_dto(
                system_ports
                    .service()
                    .device_acquire(did, tid, ttl)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "device.release" => {
            need_scope(auth, "local:control")?;
            let did = req_str(&params, "deviceId", "deviceId required")?;
            let tid = req_str(&params, "taskId", "taskId required")?;
            encode_dto(
                system_ports
                    .service()
                    .device_release(did, tid)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "verify.run" => {
            need_scope(auth, "task:submit")?;
            let tid = req_str(&params, "taskId", "taskId required")?;
            encode_dto(
                system_ports
                    .service()
                    .verify_run(tid, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "tools.exec" | "policy.analyzeCommand" => {
            need_scope(auth, "local:read")?;
            let cmd = params.get("command").and_then(Value::as_str).unwrap_or("");
            let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or(".");
            let prof = params
                .get("autonomyProfile")
                .and_then(Value::as_str)
                .unwrap_or("A2");
            encode_dto(
                system_ports
                    .service()
                    .analyze_command(cmd, cwd, prof)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "policy.listRules" => {
            need_scope(auth, "local:read")?;
            let scope = params
                .get("scope")
                .and_then(Value::as_str)
                .map(str::to_string);
            let root = params
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::to_string);
            encode_dto(
                system_ports
                    .service()
                    .policy_list_rules(scope, root)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "policy.addRule" => {
            if auth.full {
                need_scope(auth, "local:control")?;
            }
            let input = workstation_application::AddPolicyRuleInput::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .policy_add_rule(input, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "policy.deleteRule" => {
            if auth.full {
                need_scope(auth, "local:control")?;
            }
            let id = params
                .get("id")
                .or_else(|| params.get("ruleId"))
                .and_then(Value::as_str);
            encode_dto(
                system_ports
                    .service()
                    .policy_delete_rule(id, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "driver.list" => {
            need_scope(auth, "local:read")?;
            encode_dto(system_ports.service().driver_list(actor))
        }

        "doctor" => {
            need_scope(auth, "local:read")?;
            encode_dto(
                system_ports
                    .service()
                    .doctor(actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "auth.createToken" | "auth.createInvite" => {
            let (pid, scopes, ttl, jwk) = parse_create_token(&params);
            encode_dto(
                system_ports
                    .service()
                    .auth_create_token(&pid, scopes, ttl, jwk, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "auth.stepUp" => {
            if auth.peer != "uds" {
                need_scope(auth, "gate:resolve")?;
            }
            let input = workstation_application::StepUpInput::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .auth_step_up(input, actor, &auth.peer)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "settings.get" => {
            need_scope(auth, "settings:read")?;
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            encode_dto(
                system_ports
                    .service()
                    .settings_get(key)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "settings.set" => {
            need_scope(auth, "local:control")?;
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            let val = params.get("value").and_then(Value::as_str).unwrap_or("");
            encode_dto(
                system_ports
                    .service()
                    .settings_set(key, val, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "mcp.list" => {
            need_scope(auth, "settings:read")?;
            let input = workstation_application::McpListInput::from_rpc_params(&params);
            encode_dto(
                system_ports
                    .service()
                    .mcp_list(input)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "mcp.upsert" => {
            let raw = params.get("server").unwrap_or(&params);
            let input: workstation_protocol::McpServerUpsertInput =
                serde_json::from_value(raw.clone())
                    .map_err(|e| RpcError::invalid(format!("invalid mcp.upsert params: {}", e)))?;
            encode_dto(
                system_ports
                    .service()
                    .mcp_upsert(input, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        "mcp.delete" => {
            let input = workstation_application::McpDeleteInput::from_rpc_params(&params)
                .ok_or_else(|| RpcError::invalid("id or name is required"))?;
            encode_dto(
                system_ports
                    .service()
                    .mcp_delete(input, actor)
                    .await
                    .map_err(RpcError::from)?,
            )
        }

        _ => Err(
            RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                .with_reason("method_not_found"),
        ),
    }
}
