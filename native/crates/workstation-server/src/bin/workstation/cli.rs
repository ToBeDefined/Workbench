use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "workstation",
    version,
    about = "Workstation CLI client for interacting with workstation-server"
)]
pub(crate) struct Cli {
    /// Path to workstation-server Unix domain socket
    #[arg(long, global = true)]
    pub(crate) socket: Option<PathBuf>,

    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    pub(crate) json: bool,

    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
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
pub(crate) enum WorkflowSubcommand {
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
pub(crate) enum GateSubcommand {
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
pub(crate) enum RepoSubcommand {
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
pub(crate) enum PoolSubcommand {
    /// Import directories into the workspace pool
    Import { paths: Vec<String> },
}
