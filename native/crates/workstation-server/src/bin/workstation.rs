use clap::{CommandFactory, Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use workstation_server::cli_output::{CliError, format_error, format_success};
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

    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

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

    /// Pause a running task
    Pause {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Resume a paused task
    Resume {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Retry a failed or cancelled task
    Retry {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Interrupt the current active turn of a task
    Interrupt {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Archive (or restore with --unarchive) a task
    Archive {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Restore an archived task instead of archiving it
        #[arg(long)]
        unarchive: bool,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Delete a task permanently
    Delete {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Run verification commands for a task
    Verify {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Positional task ID
        task_id: Option<String>,
    },

    /// Repository and GitOps operations
    Repo {
        #[command(subcommand)]
        sub: RepoSubcommand,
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
        /// Gate ID
        #[arg(long)]
        id: Option<String>,
        /// Positional gate ID
        gate_id: Option<String>,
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
enum RepoSubcommand {
    /// Show repository diff for a task or directory
    Diff {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,
    },

    /// Stage a file path in a repository
    Stage {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// File path to stage
        #[arg(long)]
        path: Option<String>,

        /// Positional file path to stage
        path_arg: Option<String>,
    },

    /// Unstage a file path in a repository
    Unstage {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// File path to unstage
        #[arg(long)]
        path: Option<String>,

        /// Positional file path to unstage
        path_arg: Option<String>,
    },

    /// Discard working tree changes for a file path
    Discard {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// File path to discard
        #[arg(long)]
        path: Option<String>,

        /// Positional file path to discard
        path_arg: Option<String>,
    },

    /// Commit staged (or selected) changes in a repository
    Commit {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// Commit message
        #[arg(short = 'm', long)]
        message: String,

        /// Optional branch name to create or commit onto
        #[arg(long)]
        branch: Option<String>,

        /// Specific file paths to stage and commit (repeatable)
        #[arg(long = "path")]
        paths: Vec<String>,

        /// Stage all modified/untracked files before committing
        #[arg(long = "all", alias = "stage-all")]
        stage_all: bool,
    },

    /// Push commits to a remote repository
    Push {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// Remote name (defaults to origin)
        #[arg(long)]
        remote: Option<String>,

        /// Branch name to push
        #[arg(long)]
        branch: Option<String>,

        /// Force push
        #[arg(long)]
        force: bool,

        /// Force push with lease
        #[arg(long)]
        force_with_lease: bool,
    },

    /// Create a GitHub draft pull request
    DraftPr {
        /// Task ID
        #[arg(long)]
        task: Option<String>,

        /// Working directory
        #[arg(long)]
        cwd: Option<String>,

        /// Source branch name
        #[arg(long, alias = "source")]
        source_branch: String,

        /// Target base branch name
        #[arg(long, alias = "target")]
        target_branch: Option<String>,

        /// Pull request title
        #[arg(long)]
        title: String,

        /// Pull request description body
        #[arg(long)]
        body: Option<String>,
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

fn non_empty_trimmed(opt: &Option<String>) -> Option<String> {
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

fn build_rpc_request(cmd: &Command) -> Result<Value, CliError> {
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

fn emit_error_and_exit(err: &CliError, json_mode: bool) -> ! {
    eprintln!("{}", format_error(err, json_mode));
    std::process::exit(err.exit_code);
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
            let err = CliError::bridge_unavailable(&socket, &e);
            emit_error_and_exit(&err, cli.json);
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
                    gate_id,
                    choice,
                    note,
                    text,
                    digest,
                    rev,
                }),
            ..
        } => {
            let resolved_id = match non_empty_trimmed(id).or_else(|| non_empty_trimmed(gate_id)) {
                Some(v) => v,
                None => {
                    let err = CliError::validation(
                        "INVALID_ARGUMENT",
                        "Gate ID is required for `workstation gate resolve`.",
                        "Pass `<gate_id>` or `--id <gate_id>` (run `workstation gate` to list open gates).",
                    );
                    emit_error_and_exit(&err, cli.json);
                }
            };
            let resolved_choice = match choice.clone() {
                Some(c) => c,
                None => {
                    let listed = match pipe
                        .request(
                            "gate.list",
                            json!({ "status": "all", "limit": 500 }),
                            10_000,
                        )
                        .await
                    {
                        Ok(v) => v,
                        Err(e) => {
                            let err = CliError::rpc(&e);
                            emit_error_and_exit(&err, cli.json);
                        }
                    };
                    let found = listed
                        .get("gates")
                        .and_then(Value::as_array)
                        .and_then(|arr| {
                            arr.iter()
                                .find(|g| {
                                    g.get("id").and_then(Value::as_str)
                                        == Some(resolved_id.as_str())
                                })
                                .cloned()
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
                                    let err = if opts.is_empty() {
                                        CliError::validation(
                                            "CHOICE_REQUIRED",
                                            format!(
                                                "No --choice was specified and gate '{}' has no recommended choice.",
                                                resolved_id
                                            ),
                                            "Inspect the gate with `workstation gate` and re-run with `--choice <id>`.",
                                        )
                                    } else {
                                        let list = opts.join(", ");
                                        CliError::validation(
                                            "CHOICE_REQUIRED",
                                            format!(
                                                "No --choice was specified and gate '{}' has no recommended choice. Valid choices: {}",
                                                resolved_id, list
                                            ),
                                            format!(
                                                "Re-run with `--choice <id>` using one of: {}.",
                                                list
                                            ),
                                        )
                                    };
                                    emit_error_and_exit(&err, cli.json);
                                }
                            }
                        }
                        None => {
                            let err = CliError::validation(
                                "CHOICE_REQUIRED",
                                format!(
                                    "Gate '{}' was not found and no --choice was specified.",
                                    resolved_id
                                ),
                                "Run `workstation gate` to list available gates, or pass `--choice <id>` explicitly.",
                            );
                            emit_error_and_exit(&err, cli.json);
                        }
                    }
                }
            };
            json!({
                "method": "gate.resolve",
                "params": {
                    "gateId": resolved_id,
                    "choice": resolved_choice,
                    "note": note.clone().or_else(|| text.clone()),
                    "actionDigest": digest,
                    "expectedRevision": rev,
                }
            })
        }
        other => match build_rpc_request(other) {
            Ok(v) => v,
            Err(err) => emit_error_and_exit(&err, cli.json),
        },
    };

    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    match pipe.request(&method, params, 120_000).await {
        Ok(v) => println!("{}", format_success(&method, &v, cli.json)),
        Err(e) => {
            let err = CliError::rpc(&e);
            emit_error_and_exit(&err, cli.json);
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

    #[test]
    fn global_json_flag_works_before_or_after_subcommand() {
        let before = Cli::try_parse_from(["workstation", "--json", "list"]).unwrap();
        assert!(before.json);

        let after = Cli::try_parse_from(["workstation", "list", "--json"]).unwrap();
        assert!(after.json);

        let default = Cli::try_parse_from(["workstation", "list"]).unwrap();
        assert!(!default.json);
    }

    #[test]
    fn lifecycle_subcommands_parse_and_build_expected_rpc_requests() {
        let cases = [
            (["workstation", "pause", "t_1"], "task.pause", "t_1"),
            (["workstation", "resume", "t_2"], "task.resume", "t_2"),
            (["workstation", "retry", "t_3"], "task.retry", "t_3"),
            (["workstation", "interrupt", "t_4"], "turn.interrupt", "t_4"),
            (["workstation", "delete", "t_5"], "task.delete", "t_5"),
            (["workstation", "verify", "t_6"], "verify.run", "t_6"),
        ];
        for (argv, method, tid) in cases {
            let cli = Cli::try_parse_from(argv).unwrap();
            let req = build_rpc_request(cli.command.as_ref().unwrap()).unwrap();
            assert_eq!(req["method"], method);
            assert_eq!(req["params"]["taskId"], tid);
        }

        let flag_pause = Cli::try_parse_from(["workstation", "pause", "--task", "t_flag"]).unwrap();
        let req = build_rpc_request(flag_pause.command.as_ref().unwrap()).unwrap();
        assert_eq!(req["method"], "task.pause");
        assert_eq!(req["params"]["taskId"], "t_flag");

        let arch = Cli::try_parse_from(["workstation", "archive", "t_7"]).unwrap();
        let arch_req = build_rpc_request(arch.command.as_ref().unwrap()).unwrap();
        assert_eq!(arch_req["method"], "task.archive");
        assert_eq!(arch_req["params"]["taskId"], "t_7");
        assert_eq!(arch_req["params"]["archived"], true);

        let unarch =
            Cli::try_parse_from(["workstation", "archive", "--unarchive", "--task", "t_7"])
                .unwrap();
        let unarch_req = build_rpc_request(unarch.command.as_ref().unwrap()).unwrap();
        assert_eq!(unarch_req["method"], "task.archive");
        assert_eq!(unarch_req["params"]["taskId"], "t_7");
        assert_eq!(unarch_req["params"]["archived"], false);

        let missing = Cli::try_parse_from(["workstation", "pause"]).unwrap();
        let err = build_rpc_request(missing.command.as_ref().unwrap()).unwrap_err();
        assert_eq!(err.code, "INVALID_ARGUMENT");
        assert_eq!(err.exit_code, workstation_server::cli_output::EXIT_USAGE);
    }

    #[test]
    fn repo_subcommands_and_top_level_diff_alias_build_expected_rpc_requests() {
        let diff_alias = Cli::try_parse_from(["workstation", "diff", "--task", "t_1"]).unwrap();
        let diff_alias_req = build_rpc_request(diff_alias.command.as_ref().unwrap()).unwrap();
        assert_eq!(diff_alias_req["method"], "repo.diff");
        assert_eq!(diff_alias_req["params"]["taskId"], "t_1");

        let repo_diff =
            Cli::try_parse_from(["workstation", "repo", "diff", "--cwd", "/tmp/repo"]).unwrap();
        let repo_diff_req = build_rpc_request(repo_diff.command.as_ref().unwrap()).unwrap();
        assert_eq!(repo_diff_req["method"], "repo.diff");
        assert_eq!(repo_diff_req["params"]["cwd"], "/tmp/repo");

        let stage = Cli::try_parse_from([
            "workstation",
            "repo",
            "stage",
            "--task",
            "t_1",
            "src/main.rs",
        ])
        .unwrap();
        let stage_req = build_rpc_request(stage.command.as_ref().unwrap()).unwrap();
        assert_eq!(stage_req["method"], "repo.stage");
        assert_eq!(stage_req["params"]["taskId"], "t_1");
        assert_eq!(stage_req["params"]["path"], "src/main.rs");

        let unstage = Cli::try_parse_from([
            "workstation",
            "repo",
            "unstage",
            "--cwd",
            "/tmp/repo",
            "--path",
            "README.md",
        ])
        .unwrap();
        let unstage_req = build_rpc_request(unstage.command.as_ref().unwrap()).unwrap();
        assert_eq!(unstage_req["method"], "repo.unstage");
        assert_eq!(unstage_req["params"]["cwd"], "/tmp/repo");
        assert_eq!(unstage_req["params"]["path"], "README.md");

        let discard = Cli::try_parse_from([
            "workstation",
            "repo",
            "discard",
            "--task",
            "t_2",
            "src/lib.rs",
        ])
        .unwrap();
        let discard_req = build_rpc_request(discard.command.as_ref().unwrap()).unwrap();
        assert_eq!(discard_req["method"], "repo.discard");
        assert_eq!(discard_req["params"]["taskId"], "t_2");
        assert_eq!(discard_req["params"]["path"], "src/lib.rs");

        let commit = Cli::try_parse_from([
            "workstation",
            "repo",
            "commit",
            "--task",
            "t_3",
            "--message",
            "feat: add cli commands",
            "--branch",
            "feat/cli",
            "--path",
            "a.rs",
            "--path",
            "b.rs",
            "--all",
        ])
        .unwrap();
        let commit_req = build_rpc_request(commit.command.as_ref().unwrap()).unwrap();
        assert_eq!(commit_req["method"], "repo.commit");
        assert_eq!(commit_req["params"]["taskId"], "t_3");
        assert_eq!(commit_req["params"]["message"], "feat: add cli commands");
        assert_eq!(commit_req["params"]["branch"], "feat/cli");
        assert_eq!(commit_req["params"]["paths"], json!(["a.rs", "b.rs"]));
        assert_eq!(commit_req["params"]["stageAll"], true);

        let push = Cli::try_parse_from([
            "workstation",
            "repo",
            "push",
            "--task",
            "t_3",
            "--remote",
            "origin",
            "--branch",
            "feat/cli",
            "--force-with-lease",
        ])
        .unwrap();
        let push_req = build_rpc_request(push.command.as_ref().unwrap()).unwrap();
        assert_eq!(push_req["method"], "repo.push");
        assert_eq!(push_req["params"]["taskId"], "t_3");
        assert_eq!(push_req["params"]["remote"], "origin");
        assert_eq!(push_req["params"]["branch"], "feat/cli");
        assert_eq!(push_req["params"]["forceWithLease"], true);
        assert!(push_req["params"]["force"].is_null());

        let draft_pr = Cli::try_parse_from([
            "workstation",
            "repo",
            "draft-pr",
            "--task",
            "t_3",
            "--source-branch",
            "feat/cli",
            "--target-branch",
            "main",
            "--title",
            "Add CLI lifecycle commands",
            "--body",
            "Summary of changes",
        ])
        .unwrap();
        let pr_req = build_rpc_request(draft_pr.command.as_ref().unwrap()).unwrap();
        assert_eq!(pr_req["method"], "github.createDraftPr");
        assert_eq!(pr_req["params"]["taskId"], "t_3");
        assert_eq!(pr_req["params"]["sourceBranch"], "feat/cli");
        assert_eq!(pr_req["params"]["targetBranch"], "main");
        assert_eq!(pr_req["params"]["title"], "Add CLI lifecycle commands");
        assert_eq!(pr_req["params"]["body"], "Summary of changes");
        assert_eq!(pr_req["params"]["draft"], true);
    }

    #[test]
    fn gate_resolve_accepts_positional_or_flag_id() {
        let pos = Cli::try_parse_from(["workstation", "gate", "resolve", "g_1"]).unwrap();
        match pos.command {
            Some(Command::Gate {
                sub: Some(GateSubcommand::Resolve { id, gate_id, .. }),
                ..
            }) => {
                assert_eq!(id, None);
                assert_eq!(gate_id.as_deref(), Some("g_1"));
            }
            other => panic!("unexpected command: {:?}", other),
        }

        let flag = Cli::try_parse_from([
            "workstation",
            "gate",
            "resolve",
            "--id",
            "g_2",
            "--choice",
            "approve",
        ])
        .unwrap();
        match flag.command {
            Some(Command::Gate {
                sub:
                    Some(GateSubcommand::Resolve {
                        id,
                        gate_id,
                        choice,
                        ..
                    }),
                ..
            }) => {
                assert_eq!(id.as_deref(), Some("g_2"));
                assert_eq!(gate_id, None);
                assert_eq!(choice.as_deref(), Some("approve"));
            }
            other => panic!("unexpected command: {:?}", other),
        }
    }
}
