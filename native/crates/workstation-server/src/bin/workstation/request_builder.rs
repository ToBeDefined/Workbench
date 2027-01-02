use crate::cli::{Command, GateSubcommand, PoolSubcommand, RepoSubcommand, WorkflowSubcommand};
use serde_json::{Value, json};
use workstation_server::cli_output::CliError;

fn split_csv(opt: Option<&str>) -> Vec<String> {
    opt.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

fn load_spec_json(file: Option<&str>, workflow_spec: Option<&str>) -> Result<Value, CliError> {
    let raw = file.or(workflow_spec).ok_or_else(|| {
        CliError::validation(
            "INVALID_ARGUMENT",
            "A workflow spec is required.",
            "Pass `--file <spec.json>` or `--workflow-spec <json-or-path>`.",
        )
    })?;
    let txt = if raw.trim_start().starts_with('{') {
        raw.to_string()
    } else {
        std::fs::read_to_string(raw).map_err(|e| {
            CliError::validation(
                "INVALID_SPEC_FILE",
                format!("Unable to read spec file '{}': {}", raw, e),
                "Verify the file path exists and is readable.",
            )
        })?
    };
    serde_json::from_str::<Value>(&txt).map_err(|e| {
        CliError::validation(
            "INVALID_SPEC_JSON",
            format!("Invalid workflow spec JSON: {}", e),
            "Ensure the spec is valid JSON.",
        )
    })
}

pub(crate) fn non_empty_trimmed(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn require_task_id(
    task: &Option<String>,
    task_id: &Option<String>,
    cmd_name: &str,
) -> Result<String, CliError> {
    non_empty_trimmed(task)
        .or_else(|| non_empty_trimmed(task_id))
        .ok_or_else(|| {
            CliError::validation(
                "INVALID_ARGUMENT",
                format!("Task ID is required for `workstation {}`.", cmd_name),
                "Pass `<task_id>` or `--task <task_id>` (run `workstation list` to see task IDs).",
            )
        })
}

fn require_repo_target(
    task: &Option<String>,
    cwd: &Option<String>,
    sub_name: &str,
) -> Result<(), CliError> {
    if non_empty_trimmed(task).is_none() && non_empty_trimmed(cwd).is_none() {
        return Err(CliError::validation(
            "INVALID_ARGUMENT",
            format!(
                "Either `--task <task_id>` or `--cwd <path>` is required for `workstation repo {}`.",
                sub_name
            ),
            format!(
                "Re-run `workstation repo {}` with `--task <task_id>` or `--cwd <path>`.",
                sub_name
            ),
        ));
    }
    Ok(())
}

fn require_repo_path(
    path: &Option<String>,
    path_arg: &Option<String>,
    sub_name: &str,
) -> Result<String, CliError> {
    non_empty_trimmed(path)
        .or_else(|| non_empty_trimmed(path_arg))
        .ok_or_else(|| {
            CliError::validation(
                "INVALID_ARGUMENT",
                format!(
                    "A file path is required for `workstation repo {}`.",
                    sub_name
                ),
                format!(
                    "Pass `<path>` or `--path <path>` to `workstation repo {}`.",
                    sub_name
                ),
            )
        })
}

pub(crate) fn build_rpc_request(cmd: &Command) -> Result<Value, CliError> {
    Ok(match cmd {
        Command::Doctor => json!({ "method": "doctor", "params": {} }),
        Command::Overview { limit } => {
            json!({ "method": "workstation.overview", "params": { "limit": limit } })
        }
        Command::List { status, limit } => {
            json!({ "method": "task.list", "params": { "limit": limit, "status": status } })
        }
        Command::Get { task, task_id } => json!({
            "method": "workstation.mission",
            "params": { "taskId": task.clone().or_else(|| task_id.clone()).unwrap_or_default() }
        }),
        Command::Launch {
            goal,
            mode,
            cwd,
            no_start,
            verify,
            autonomy,
            isolation,
            driver,
            driver_command,
            budget,
            max_attempts,
            protected,
            title,
            workflow_spec,
            tpl,
            template_version,
            goal_parts,
        } => {
            let goal_text = goal.clone().unwrap_or_else(|| goal_parts.join(" "));
            let protected_paths: Vec<String> = protected
                .iter()
                .flat_map(|s| s.split(','))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let wf_spec = match workflow_spec {
                Some(v) => {
                    let txt = if v.trim_start().starts_with('{') {
                        v.clone()
                    } else {
                        std::fs::read_to_string(v).map_err(|e| {
                            CliError::validation(
                                "INVALID_SPEC_FILE",
                                format!("Unable to read --workflow-spec '{}': {}", v, e),
                                "Verify the file path exists and is readable.",
                            )
                        })?
                    };
                    Some(serde_json::from_str::<Value>(&txt).map_err(|e| {
                        CliError::validation(
                            "INVALID_SPEC_JSON",
                            format!("Invalid --workflow-spec JSON: {}", e),
                            "Ensure the workflow spec is valid JSON.",
                        )
                    })?)
                }
                None => None,
            };
            json!({
                "method": "workstation.launch",
                "params": {
                    "goal": goal_text,
                    "mode": mode,
                    "cwd": cwd,
                    "autoStart": !no_start,
                    "verifyCommands": verify,
                    "autonomyProfile": autonomy,
                    "isolationMode": isolation,
                    "driverKind": driver,
                    "driverCommand": driver_command,
                    "budgetUsd": budget,
                    "maxAttempts": max_attempts,
                    "protectedPaths": protected_paths,
                    "title": title,
                    "workflowSpec": wf_spec,
                    "templateId": tpl,
                    "templateVersion": template_version,
                }
            })
        }
        Command::Workflow { task, sub } => match sub {
            None => json!({ "method": "workflow.getGraph", "params": { "taskId": task } }),
            Some(WorkflowSubcommand::Show { task: t, task_id }) => json!({
                "method": "workflow.getGraph",
                "params": { "taskId": t.clone().or_else(|| task.clone()).or_else(|| task_id.clone()) }
            }),
            Some(WorkflowSubcommand::Add {
                task: t,
                node,
                title,
                kind,
                goal,
                command,
                deps,
                after,
                before,
                ver,
                idem,
                reason,
            }) => {
                let node_id = node.clone().unwrap_or_default();
                let node_title = title
                    .clone()
                    .or_else(|| node.clone())
                    .unwrap_or_else(|| "New node".into());
                let ops = vec![json!({
                    "op": "addNode",
                    "node": {
                        "id": node_id,
                        "title": node_title,
                        "kind": kind,
                        "goal": goal,
                        "command": command,
                        "verifyCommands": [],
                        "dependsOn": split_csv(deps.as_deref()),
                    },
                    "insertAfter": split_csv(after.as_deref()),
                    "before": split_csv(before.as_deref()),
                })];
                json!({
                    "method": "workflow.mutate",
                    "params": {
                        "taskId": t.clone().or_else(|| task.clone()),
                        "ops": ops,
                        "expectedGraphVersion": ver,
                        "idempotencyKey": idem,
                        "reason": reason.clone().unwrap_or_else(|| "workstation workflow add".into()),
                        "actor": "workstation-cli",
                    }
                })
            }
            Some(WorkflowSubcommand::Remove {
                task: t,
                node,
                id,
                rewire,
                force,
                ver,
                idem,
                reason,
            }) => {
                let ops = vec![json!({
                    "op": "removeNode",
                    "nodeId": node.clone().or_else(|| id.clone()),
                    "rewire": rewire,
                    "force": force,
                })];
                json!({
                    "method": "workflow.mutate",
                    "params": {
                        "taskId": t.clone().or_else(|| task.clone()),
                        "ops": ops,
                        "expectedGraphVersion": ver,
                        "idempotencyKey": idem,
                        "reason": reason.clone().unwrap_or_else(|| "workstation workflow remove".into()),
                        "actor": "workstation-cli",
                    }
                })
            }
            Some(WorkflowSubcommand::Retry {
                task: t,
                node,
                id,
                downstream,
                ver,
                idem,
                reason,
            }) => {
                let ops = vec![json!({
                    "op": "retryNode",
                    "nodeId": node.clone().or_else(|| id.clone()),
                    "includeDownstream": downstream,
                })];
                json!({
                    "method": "workflow.mutate",
                    "params": {
                        "taskId": t.clone().or_else(|| task.clone()),
                        "ops": ops,
                        "expectedGraphVersion": ver,
                        "idempotencyKey": idem,
                        "reason": reason.clone().unwrap_or_else(|| "workstation workflow retry".into()),
                        "actor": "workstation-cli",
                    }
                })
            }
            Some(WorkflowSubcommand::Parallel {
                task: t,
                max,
                ver,
                idem,
                reason,
            }) => {
                let ops = vec![json!({
                    "op": "setMaxParallel",
                    "maxParallel": max,
                })];
                json!({
                    "method": "workflow.mutate",
                    "params": {
                        "taskId": t.clone().or_else(|| task.clone()),
                        "ops": ops,
                        "expectedGraphVersion": ver,
                        "idempotencyKey": idem,
                        "reason": reason.clone().unwrap_or_else(|| "workstation workflow parallel".into()),
                        "actor": "workstation-cli",
                    }
                })
            }
            Some(WorkflowSubcommand::Templates {
                category,
                query,
                limit,
            }) => json!({
                "method": "workflow.listTemplates",
                "params": {
                    "category": category,
                    "query": query,
                    "limit": limit,
                }
            }),
            Some(WorkflowSubcommand::TemplateGet {
                id,
                tpl,
                template_id,
            }) => json!({
                "method": "workflow.getTemplate",
                "params": {
                    "id": id.clone().or_else(|| tpl.clone()).or_else(|| template_id.clone()).unwrap_or_default()
                }
            }),
            Some(WorkflowSubcommand::TemplateCreate {
                file,
                workflow_spec,
                id,
                tpl,
                name,
                title,
                category,
                note,
            }) => {
                let spec = load_spec_json(file.as_deref(), workflow_spec.as_deref())?;
                json!({
                    "method": "workflow.createTemplate",
                    "params": {
                        "id": id.clone().or_else(|| tpl.clone()),
                        "name": name.clone().or_else(|| title.clone()).unwrap_or_else(|| "Custom workflow template".into()),
                        "category": category,
                        "note": note,
                        "spec": spec,
                        "publish": true,
                    }
                })
            }
            Some(WorkflowSubcommand::TemplatePublish {
                file,
                workflow_spec,
                id,
                tpl,
                note,
                ver,
            }) => {
                let spec = load_spec_json(file.as_deref(), workflow_spec.as_deref())?;
                json!({
                    "method": "workflow.publishTemplate",
                    "params": {
                        "id": id.clone().or_else(|| tpl.clone()).unwrap_or_default(),
                        "note": note,
                        "spec": spec,
                        "expectedHeadVersion": ver,
                    }
                })
            }
            Some(WorkflowSubcommand::Apply {
                task: t,
                file,
                workflow_spec,
                no_start,
                ver,
                reason,
            }) => {
                let spec = load_spec_json(file.as_deref(), workflow_spec.as_deref())?;
                json!({
                    "method": "workflow.applySpec",
                    "params": {
                        "taskId": t.clone().or_else(|| task.clone()),
                        "spec": spec,
                        "start": !no_start,
                        "expectedGraphVersion": ver,
                        "actor": "workstation-cli",
                        "reason": reason.clone().unwrap_or_else(|| "workstation workflow apply".into()),
                    }
                })
            }
            Some(WorkflowSubcommand::Validate {
                file,
                workflow_spec,
                cwd,
                template,
            }) => {
                let spec = load_spec_json(file.as_deref(), workflow_spec.as_deref())?;
                json!({
                    "method": "workflow.validate",
                    "params": {
                        "spec": spec,
                        "cwd": cwd,
                        "mode": if *template { "template" } else { "instance" },
                    }
                })
            }
            Some(WorkflowSubcommand::History { task: t, limit }) => json!({
                "method": "workflow.history",
                "params": {
                    "taskId": t.clone().or_else(|| task.clone()),
                    "limit": limit,
                }
            }),
            Some(WorkflowSubcommand::Rollback {
                task: t,
                target_version,
                ver,
            }) => json!({
                "method": "workflow.rollback",
                "params": {
                    "taskId": t.clone().or_else(|| task.clone()),
                    "targetGraphVersion": target_version.or(*ver),
                    "expectedGraphVersion": ver,
                }
            }),
        },
        Command::Steer { task, text, mode } => json!({
            "method": "prompt.submit",
            "params": {
                "taskId": task,
                "text": text,
                "mode": mode,
            }
        }),
        Command::Cancel { task, task_id } => json!({
            "method": "task.cancel",
            "params": { "taskId": task.clone().or_else(|| task_id.clone()) }
        }),
        Command::Pause { task, task_id } => {
            let tid = require_task_id(task, task_id, "pause")?;
            json!({ "method": "task.pause", "params": { "taskId": tid } })
        }
        Command::Resume { task, task_id } => {
            let tid = require_task_id(task, task_id, "resume")?;
            json!({ "method": "task.resume", "params": { "taskId": tid } })
        }
        Command::Retry { task, task_id } => {
            let tid = require_task_id(task, task_id, "retry")?;
            json!({ "method": "task.retry", "params": { "taskId": tid } })
        }
        Command::Interrupt { task, task_id } => {
            let tid = require_task_id(task, task_id, "interrupt")?;
            json!({ "method": "turn.interrupt", "params": { "taskId": tid } })
        }
        Command::Archive {
            task,
            unarchive,
            task_id,
        } => {
            let tid = require_task_id(task, task_id, "archive")?;
            json!({
                "method": "task.archive",
                "params": { "taskId": tid, "archived": !*unarchive }
            })
        }
        Command::Delete { task, task_id } => {
            let tid = require_task_id(task, task_id, "delete")?;
            json!({ "method": "task.delete", "params": { "taskId": tid } })
        }
        Command::Verify { task, task_id } => {
            let tid = require_task_id(task, task_id, "verify")?;
            json!({ "method": "verify.run", "params": { "taskId": tid } })
        }
        Command::Repo { sub } => match sub {
            RepoSubcommand::Diff { task, cwd } => json!({
                "method": "repo.diff",
                "params": { "taskId": task, "cwd": cwd }
            }),
            RepoSubcommand::Stage {
                task,
                cwd,
                path,
                path_arg,
            } => {
                require_repo_target(task, cwd, "stage")?;
                let p = require_repo_path(path, path_arg, "stage")?;
                json!({
                    "method": "repo.stage",
                    "params": { "taskId": task, "cwd": cwd, "path": p }
                })
            }
            RepoSubcommand::Unstage {
                task,
                cwd,
                path,
                path_arg,
            } => {
                require_repo_target(task, cwd, "unstage")?;
                let p = require_repo_path(path, path_arg, "unstage")?;
                json!({
                    "method": "repo.unstage",
                    "params": { "taskId": task, "cwd": cwd, "path": p }
                })
            }
            RepoSubcommand::Discard {
                task,
                cwd,
                path,
                path_arg,
            } => {
                require_repo_target(task, cwd, "discard")?;
                let p = require_repo_path(path, path_arg, "discard")?;
                json!({
                    "method": "repo.discard",
                    "params": { "taskId": task, "cwd": cwd, "path": p }
                })
            }
            RepoSubcommand::Commit {
                task,
                cwd,
                message,
                branch,
                paths,
                stage_all,
            } => {
                require_repo_target(task, cwd, "commit")?;
                if message.trim().is_empty() {
                    return Err(CliError::validation(
                        "INVALID_ARGUMENT",
                        "Commit message cannot be empty.",
                        "Pass a non-empty commit message with `--message \"...\"`.",
                    ));
                }
                json!({
                    "method": "repo.commit",
                    "params": {
                        "taskId": task,
                        "cwd": cwd,
                        "message": message,
                        "branch": branch,
                        "paths": paths,
                        "stageAll": if *stage_all { Some(true) } else { None::<bool> },
                    }
                })
            }
            RepoSubcommand::Push {
                task,
                cwd,
                remote,
                branch,
                force,
                force_with_lease,
            } => {
                require_repo_target(task, cwd, "push")?;
                json!({
                    "method": "repo.push",
                    "params": {
                        "taskId": task,
                        "cwd": cwd,
                        "remote": remote,
                        "branch": branch,
                        "force": if *force { Some(true) } else { None::<bool> },
                        "forceWithLease": if *force_with_lease { Some(true) } else { None::<bool> },
                    }
                })
            }
            RepoSubcommand::DraftPr {
                task,
                cwd,
                source_branch,
                target_branch,
                title,
                body,
            } => {
                require_repo_target(task, cwd, "draft-pr")?;
                if source_branch.trim().is_empty() {
                    return Err(CliError::validation(
                        "INVALID_ARGUMENT",
                        "Source branch cannot be empty.",
                        "Pass `--source-branch <branch>`.",
                    ));
                }
                if title.trim().is_empty() {
                    return Err(CliError::validation(
                        "INVALID_ARGUMENT",
                        "Pull request title cannot be empty.",
                        "Pass `--title \"...\"`.",
                    ));
                }
                json!({
                    "method": "github.createDraftPr",
                    "params": {
                        "taskId": task,
                        "cwd": cwd,
                        "sourceBranch": source_branch,
                        "targetBranch": target_branch,
                        "title": title,
                        "body": body,
                        "draft": true,
                    }
                })
            }
        },
        Command::Gate { status, sub: None } => json!({
            "method": "gate.list",
            "params": { "status": status }
        }),
        Command::Gate {
            sub: Some(GateSubcommand::Resolve { .. }),
            ..
        } => {
            unreachable!(
                "gate resolve is handled asynchronously so missing --choice can query recommended choice"
            )
        }
        Command::Pool { sub } => match sub {
            Some(PoolSubcommand::Import { paths }) => {
                let filtered: Vec<String> =
                    paths.iter().filter(|s| !s.contains('=')).cloned().collect();
                json!({ "method": "pool.import", "params": { "paths": filtered } })
            }
            None => json!({ "method": "pool.list", "params": {} }),
        },
        Command::Devices => json!({ "method": "device.list", "params": {} }),
        Command::Diff { task, cwd } => {
            json!({ "method": "repo.diff", "params": { "taskId": task, "cwd": cwd } })
        }
        Command::Apply { task, task_id } => {
            let tid = require_task_id(task, task_id, "apply")?;
            json!({ "method": "repo.applyToBase", "params": { "taskId": tid } })
        }
        Command::Open { .. } => {
            unreachable!("open is handled asynchronously via workstation.mission + local launcher")
        }
        Command::Schemas => {
            unreachable!("schemas is handled offline before RpcPipe::connect")
        }
    })
}
