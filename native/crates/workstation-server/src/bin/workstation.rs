use clap::{CommandFactory, Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use workstation_server::rpc_pipe::RpcPipe;

#[derive(Debug, Parser)]
#[command(
    name = "workstation",
    version,
    about = "Workstation CLI client for interacting with workstation-server"
)]
struct Cli {
    /// Path to workstation-server Unix domain socket
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run health and environment diagnostics
    Doctor,

    /// Fetch workspace overview
    Overview {
        /// Maximum number of tasks to return
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },

    /// List tasks
    #[command(visible_alias = "tasks")]
    List {
        /// Filter tasks by status (e.g. running, done, waiting_gate)
        #[arg(long)]
        status: Option<String>,

        /// Maximum number of tasks to return
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },

    /// Get detailed mission state for a task
    #[command(visible_alias = "mission")]
    Get {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Launch a new Workstation task
    Launch {
        /// Explicit goal text (overrides positional goal words)
        #[arg(long)]
        goal: Option<String>,

        /// Launch mode (autonomy, workflow, session)
        #[arg(long, default_value = "autonomy")]
        mode: String,

        /// Working directory for the task
        #[arg(long)]
        cwd: Option<String>,

        /// Create task without starting execution immediately
        #[arg(long)]
        no_start: bool,

        /// Verification command (repeatable)
        #[arg(long)]
        verify: Vec<String>,

        /// Autonomy profile (A1, A2, A3)
        #[arg(long, default_value = "A2")]
        autonomy: String,

        /// Workspace isolation mode (auto, in-place, worktree, pool)
        #[arg(long)]
        isolation: Option<String>,

        /// Harness driver kind (e.g. omp-rpc, acp)
        #[arg(long)]
        driver: Option<String>,

        /// Custom ACP driver command
        #[arg(long)]
        driver_command: Option<String>,

        /// Budget cap in USD
        #[arg(long)]
        budget: Option<f64>,

        /// Maximum self-heal attempts
        #[arg(long)]
        max_attempts: Option<i64>,

        /// Protected paths (repeatable or comma-separated)
        #[arg(long)]
        protected: Vec<String>,

        /// Optional task title
        #[arg(long)]
        title: Option<String>,

        /// Workflow spec JSON string or file path
        #[arg(long)]
        workflow_spec: Option<String>,

        /// Workflow template ID
        #[arg(long)]
        tpl: Option<String>,

        /// Workflow template version
        #[arg(long = "version")]
        template_version: Option<i64>,

        /// Positional goal words when --goal is not provided
        goal_parts: Vec<String>,
    },

    /// Inspect or mutate task workflows and templates
    Workflow {
        /// Task ID (when invoking `workflow` directly without subcommand)
        #[arg(long)]
        task: Option<String>,

        #[command(subcommand)]
        sub: Option<WorkflowSubcommand>,
    },

    /// Submit a steer/follow-up prompt to a task
    Steer {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Prompt text
        #[arg(long, default_value = "")]
        text: String,

        /// Steer delivery mode (auto, steer, interrupt)
        #[arg(long, default_value = "auto")]
        mode: String,
    },

    /// Cancel a running task
    Cancel {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// List or resolve approval gates
    #[command(visible_alias = "gates")]
    Gate {
        /// Filter gates by status
        #[arg(long)]
        status: Option<String>,

        #[command(subcommand)]
        sub: Option<GateSubcommand>,
    },

    /// Manage workspace directory pool
    Pool {
        #[command(subcommand)]
        sub: Option<PoolSubcommand>,
    },

    /// List connected mobile devices/simulators
    Devices,

    /// Show repository diff for a task or directory
    Diff {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,
    },

    /// Apply a worktree task's local changes back to its base repository checkout
    Apply {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Open a task's worktree (or base repo) in an external editor or Finder
    Open {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,

        /// Editor ID (cursor, vscode, zed, xcode, terminal)
        #[arg(long)]
        editor: Option<String>,

        /// Reveal the task directory in Finder instead of launching an editor
        #[arg(long)]
        finder: bool,

        /// Open the base repository checkout (`cwd`) instead of the task worktree (`effectiveCwd`)
        #[arg(long)]
        base: bool,
    },

    /// Print JSON schemas for Workstation RPC types (works offline)
    Schemas,
}

#[derive(Debug, Subcommand)]
enum WorkflowSubcommand {
    /// Show workflow DAG graph for a task
    Show {
        #[arg(long)]
        task: Option<String>,
        task_id: Option<String>,
    },
    /// Add a node to a task workflow
    Add {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "command")]
        kind: String,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long)]
        command: Option<String>,
        #[arg(long)]
        deps: Option<String>,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        before: Option<String>,
        #[arg(long)]
        ver: Option<i64>,
        #[arg(long)]
        idem: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Remove a node from a task workflow
    Remove {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, default_value = "bypass")]
        rewire: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        ver: Option<i64>,
        #[arg(long)]
        idem: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Retry a workflow node
    Retry {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        downstream: bool,
        #[arg(long)]
        ver: Option<i64>,
        #[arg(long)]
        idem: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Set max parallel nodes for a workflow
    Parallel {
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 3)]
        max: usize,
        #[arg(long)]
        ver: Option<i64>,
        #[arg(long)]
        idem: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// List workflow templates
    Templates {
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Get a workflow template by ID
    TemplateGet {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        tpl: Option<String>,
        template_id: Option<String>,
    },
    /// Create a workflow template
    TemplateCreate {
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        workflow_spec: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        tpl: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Publish a new version of a workflow template
    TemplatePublish {
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        workflow_spec: Option<String>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        tpl: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        ver: Option<i64>,
    },
    /// Apply a workflow spec to a task
    Apply {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        workflow_spec: Option<String>,
        #[arg(long)]
        no_start: bool,
        #[arg(long)]
        ver: Option<i64>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Validate a workflow spec
    Validate {
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        workflow_spec: Option<String>,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        template: bool,
    },
    /// Show workflow mutation history
    History {
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    /// Rollback a workflow to a previous graph version
    Rollback {
        #[arg(long)]
        task: Option<String>,
        #[arg(long = "version")]
        target_version: Option<i64>,
        #[arg(long)]
        ver: Option<i64>,
    },
}

#[derive(Debug, Subcommand)]
enum GateSubcommand {
    /// Resolve an open approval gate
    Resolve {
        #[arg(long, default_value = "")]
        id: String,
        #[arg(long)]
        choice: Option<String>,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        digest: Option<String>,
        #[arg(long)]
        rev: Option<i64>,
    },
}

#[derive(Debug, Subcommand)]
enum PoolSubcommand {
    /// Import directories into the workspace pool
    Import { paths: Vec<String> },
}

fn split_csv(opt: Option<&str>) -> Vec<String> {
    opt.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

fn load_spec_json(file: Option<&str>, workflow_spec: Option<&str>) -> Result<Value, String> {
    let raw = file
        .or(workflow_spec)
        .ok_or_else(|| "--file SPEC.json required".to_string())?;
    let txt = if raw.trim_start().starts_with('{') {
        raw.to_string()
    } else {
        std::fs::read_to_string(raw).map_err(|e| format!("cannot read {}: {}", raw, e))?
    };
    serde_json::from_str::<Value>(&txt).map_err(|e| format!("invalid spec JSON: {}", e))
}

fn build_rpc_request(cmd: &Command) -> Result<Value, String> {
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
                        std::fs::read_to_string(v)
                            .map_err(|e| format!("cannot read --workflow-spec {}: {}", v, e))?
                    };
                    Some(
                        serde_json::from_str::<Value>(&txt)
                            .map_err(|e| format!("invalid workflowSpec JSON: {}", e))?,
                    )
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
                    .unwrap_or_else(|| "新节点".into());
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
                        "name": name.clone().or_else(|| title.clone()).unwrap_or_else(|| "自定义工作流模板".into()),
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
            let tid = task
                .clone()
                .or_else(|| task_id.clone())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "task_id required: workstation apply <task_id>".to_string())?;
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

fn resolve_socket(cli: &Cli) -> PathBuf {
    cli.socket
        .clone()
        .or_else(|| {
            std::env::var("WORKSTATION_CORE_SOCKET")
                .ok()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| {
            let h = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(h).join(".workstation/workstation.sock")
        })
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    let Some(cmd) = &cli.command else {
        let mut c = Cli::command();
        let _ = c.print_help();
        println!();
        return;
    };

    if matches!(cmd, Command::Schemas) {
        println!(
            "{}",
            serde_json::to_string_pretty(&workstation_server::types::export_json_schemas())
                .unwrap_or_default()
        );
        return;
    }

    let socket = resolve_socket(&cli);
    let pipe = match RpcPipe::connect(&socket).await {
        Ok(p) => p,
        Err(e) => {
            println!(
                "{}",
                json!({ "ok": false, "error": { "code": e.code, "message": e.message } })
            );
            std::process::exit(4);
        }
    };

    let req: Value = match cmd {
        Command::Open {
            task,
            task_id,
            editor,
            finder,
            base,
        } => {
            let Some(tid) = task
                .clone()
                .or_else(|| task_id.clone())
                .filter(|s| !s.trim().is_empty())
            else {
                eprintln!("task_id required: workstation open <task_id>");
                std::process::exit(2);
            };
            let mission = match pipe
                .request("workstation.mission", json!({ "taskId": tid }), 15_000)
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    println!(
                        "{}",
                        json!({ "error": { "code": e.code, "message": e.message, "reasonCode": e.reason_code } })
                    );
                    std::process::exit(3);
                }
            };
            let task_obj = mission.get("task").unwrap_or(&Value::Null);
            let target_path = if *base {
                task_obj.get("cwd").and_then(Value::as_str).unwrap_or("")
            } else {
                task_obj
                    .get("effectiveCwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| task_obj.get("cwd").and_then(Value::as_str))
                    .unwrap_or("")
            };
            if target_path.trim().is_empty() {
                println!(
                    "{}",
                    json!({ "error": { "code": "NOT_FOUND", "message": "task has no workspace directory" } })
                );
                std::process::exit(3);
            }
            if *finder {
                match workstation_server::editor::reveal_in_finder(target_path) {
                    Ok(p) => {
                        println!(
                            "{}",
                            json!({
                                "ok": true,
                                "taskId": tid,
                                "action": "reveal_in_finder",
                                "path": p.to_string_lossy(),
                            })
                        );
                        return;
                    }
                    Err(msg) => {
                        println!(
                            "{}",
                            json!({ "error": { "code": "OPEN_FAILED", "message": msg } })
                        );
                        std::process::exit(3);
                    }
                }
            }
            let chosen_editor = if let Some(ed) = editor.as_deref().filter(|s| !s.trim().is_empty())
            {
                ed.to_string()
            } else {
                let detected = workstation_server::editor::detect_installed_editors();
                if let Some(first) = detected.first() {
                    first.id.to_string()
                } else {
                    match workstation_server::editor::reveal_in_finder(target_path) {
                        Ok(p) => {
                            println!(
                                "{}",
                                json!({
                                    "ok": true,
                                    "taskId": tid,
                                    "action": "reveal_in_finder",
                                    "path": p.to_string_lossy(),
                                })
                            );
                            return;
                        }
                        Err(msg) => {
                            println!(
                                "{}",
                                json!({ "error": { "code": "OPEN_FAILED", "message": msg } })
                            );
                            std::process::exit(3);
                        }
                    }
                }
            };
            match workstation_server::editor::open_in_editor(&chosen_editor, target_path) {
                Ok(ed) => {
                    println!(
                        "{}",
                        json!({
                            "ok": true,
                            "taskId": tid,
                            "editor": ed.id,
                            "editorName": ed.name,
                            "path": target_path,
                        })
                    );
                    return;
                }
                Err(msg) => {
                    println!(
                        "{}",
                        json!({ "error": { "code": "OPEN_FAILED", "message": msg } })
                    );
                    std::process::exit(3);
                }
            }
        }
        Command::Gate {
            sub:
                Some(GateSubcommand::Resolve {
                    id,
                    choice,
                    note,
                    text,
                    digest,
                    rev,
                }),
            ..
        } => {
            let resolved_choice = match choice.clone() {
                Some(c) => c,
                None => {
                    let listed = pipe
                        .request(
                            "gate.list",
                            json!({ "status": "all", "limit": 500 }),
                            10_000,
                        )
                        .await;
                    let found = listed.ok().and_then(|v| {
                        v.get("gates").and_then(Value::as_array).and_then(|arr| {
                            arr.iter()
                                .find(|g| g.get("id").and_then(Value::as_str) == Some(id.as_str()))
                                .cloned()
                        })
                    });
                    match found {
                        Some(g) => {
                            let rec = g
                                .get("recommended")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string());
                            match rec {
                                Some(r) => r,
                                None => {
                                    let opts: Vec<&str> = g
                                        .get("choices")
                                        .and_then(Value::as_array)
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(|c| c.get("id").and_then(Value::as_str))
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    println!(
                                        "{}",
                                        json!({
                                            "error": {
                                                "code": "CHOICE_REQUIRED",
                                                "message": format!("未指定 --choice，且该门禁没有推荐选项；可选 choice: {:?}", opts)
                                            }
                                        })
                                    );
                                    std::process::exit(2);
                                }
                            }
                        }
                        None => {
                            println!(
                                "{}",
                                json!({
                                    "error": {
                                        "code": "CHOICE_REQUIRED",
                                        "message": "未找到该 gate，且未指定 --choice"
                                    }
                                })
                            );
                            std::process::exit(2);
                        }
                    }
                }
            };
            json!({
                "method": "gate.resolve",
                "params": {
                    "gateId": id,
                    "choice": resolved_choice,
                    "note": note.clone().or_else(|| text.clone()),
                    "actionDigest": digest,
                    "expectedRevision": rev,
                }
            })
        }
        other => match build_rpc_request(other) {
            Ok(v) => v,
            Err(msg) => {
                eprintln!("{}", msg);
                std::process::exit(2);
            }
        },
    };

    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    match pipe.request(&method, params, 120_000).await {
        Ok(v) => println!("{}", serde_json::to_string(&v).unwrap_or_default()),
        Err(e) => {
            println!(
                "{}",
                json!({ "error": { "code": e.code, "message": e.message, "reasonCode": e.reason_code } })
            );
            std::process::exit(3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn help_and_version_work_offline_via_clap() {
        let help = Cli::try_parse_from(["workstation", "--help"]).unwrap_err();
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);

        let ver = Cli::try_parse_from(["workstation", "--version"]).unwrap_err();
        assert_eq!(ver.kind(), ErrorKind::DisplayVersion);

        let schemas = Cli::try_parse_from(["workstation", "schemas"]).unwrap();
        assert!(matches!(schemas.command, Some(Command::Schemas)));
    }

    #[test]
    fn list_overview_and_launch_flags_bind_without_positional_leakage() {
        let list_cli = Cli::try_parse_from(["workstation", "list", "--status", "running"]).unwrap();
        let list_req = build_rpc_request(list_cli.command.as_ref().unwrap()).unwrap();
        assert_eq!(list_req["method"], "task.list");
        assert_eq!(list_req["params"]["status"], "running");
        assert_eq!(list_req["params"]["limit"], 50);

        let ov_cli = Cli::try_parse_from(["workstation", "overview", "--limit", "10"]).unwrap();
        let ov_req = build_rpc_request(ov_cli.command.as_ref().unwrap()).unwrap();
        assert_eq!(ov_req["method"], "workstation.overview");
        assert_eq!(ov_req["params"]["limit"], 10);

        let launch_cli = Cli::try_parse_from([
            "workstation",
            "launch",
            "--autonomy",
            "A3",
            "--protected",
            "verify.sh, guard.spec",
            "--verify",
            "cargo test",
            "--version",
            "2",
            "fix bug",
        ])
        .unwrap();
        let launch_req = build_rpc_request(launch_cli.command.as_ref().unwrap()).unwrap();
        assert_eq!(launch_req["method"], "workstation.launch");
        assert_eq!(launch_req["params"]["autonomyProfile"], "A3");
        assert_eq!(launch_req["params"]["goal"], "fix bug");
        assert_eq!(
            launch_req["params"]["protectedPaths"],
            json!(["verify.sh", "guard.spec"])
        );
        assert_eq!(
            launch_req["params"]["verifyCommands"],
            json!(["cargo test"])
        );
        assert_eq!(launch_req["params"]["templateVersion"], 2);
    }

    #[test]
    fn global_socket_works_before_or_after_subcommand() {
        let before =
            Cli::try_parse_from(["workstation", "--socket", "/tmp/a.sock", "doctor"]).unwrap();
        assert_eq!(before.socket, Some(PathBuf::from("/tmp/a.sock")));

        let after =
            Cli::try_parse_from(["workstation", "doctor", "--socket", "/tmp/b.sock"]).unwrap();
        assert_eq!(after.socket, Some(PathBuf::from("/tmp/b.sock")));
    }

    #[test]
    fn workflow_rollback_version_flag_parses_cleanly() {
        let cli = Cli::try_parse_from([
            "workstation",
            "workflow",
            "rollback",
            "--task",
            "t_1",
            "--version",
            "3",
        ])
        .unwrap();
        let req = build_rpc_request(cli.command.as_ref().unwrap()).unwrap();
        assert_eq!(req["method"], "workflow.rollback");
        assert_eq!(req["params"]["taskId"], "t_1");
        assert_eq!(req["params"]["targetGraphVersion"], 3);
    }

    #[test]
    fn apply_and_open_subcommands_parse_cleanly() {
        let apply_pos = Cli::try_parse_from(["workstation", "apply", "tsk_8f2a"]).unwrap();
        let req = build_rpc_request(apply_pos.command.as_ref().unwrap()).unwrap();
        assert_eq!(req["method"], "repo.applyToBase");
        assert_eq!(req["params"]["taskId"], "tsk_8f2a");

        let apply_flag =
            Cli::try_parse_from(["workstation", "apply", "--task", "tsk_9b1c"]).unwrap();
        let req2 = build_rpc_request(apply_flag.command.as_ref().unwrap()).unwrap();
        assert_eq!(req2["method"], "repo.applyToBase");
        assert_eq!(req2["params"]["taskId"], "tsk_9b1c");

        let open_cli = Cli::try_parse_from([
            "workstation",
            "open",
            "tsk_8f2a",
            "--editor",
            "cursor",
            "--base",
        ])
        .unwrap();
        match open_cli.command {
            Some(Command::Open {
                task,
                task_id,
                editor,
                finder,
                base,
            }) => {
                assert_eq!(task, None);
                assert_eq!(task_id.as_deref(), Some("tsk_8f2a"));
                assert_eq!(editor.as_deref(), Some("cursor"));
                assert!(!finder);
                assert!(base);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
