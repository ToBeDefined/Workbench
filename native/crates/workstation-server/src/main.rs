use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use workstation_server::ServerConfig;
use workstation_server::server::start_server;

#[derive(Debug, Parser)]
#[command(
    name = "workstation-server",
    version,
    about = "Workstation core daemon, RPC server, and bridge utilities"
)]
struct ServerCli {
    /// Override Workstation data directory (default: $WORKSTATION_HOME or ~/.workstation)
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    /// Override Unix domain socket path (default: $WORKSTATION_CORE_SOCKET or <home>/workstation.sock)
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    #[command(flatten)]
    serve: ServeArgs,

    #[command(subcommand)]
    command: Option<ServerCommand>,
}

#[derive(Debug, Clone, Default, Args)]
struct ServeArgs {
    /// Path to omp binary
    #[arg(long)]
    omp_bin: Option<String>,

    /// Bind address for remote WSS listener (e.g. 127.0.0.1:8787)
    #[arg(long)]
    wss_bind: Option<String>,

    /// Allow plaintext ws:// on loopback
    #[arg(long)]
    allow_plain_ws: bool,

    /// TLS certificate PEM path for WSS
    #[arg(long)]
    tls_cert: Option<PathBuf>,

    /// TLS private key PEM path for WSS
    #[arg(long)]
    tls_key: Option<PathBuf>,

    /// Optional public base URL for reverse-proxy deployments (used to derive expected DPoP htu; also reads WORKSTATION_PUBLIC_BASE_URL)
    #[arg(long)]
    public_base_url: Option<String>,

    /// Override TOTP secret (hex) for step-up authentication
    #[arg(long)]
    totp_secret_hex: Option<String>,

    /// Allowed workspace root directory for repository RPCs (repeatable; also reads WORKSTATION_ALLOWED_WORKSPACE_ROOTS)
    #[arg(long = "allow-workspace-root")]
    allowed_workspace_roots: Vec<PathBuf>,

    /// Opt in to allowing repository Git hooks during repo.commit and repo.push (also reads WORKSTATION_GIT_ALLOW_HOOKS=1)
    #[arg(long = "git-allow-hooks")]
    git_allow_hooks: bool,

    /// Opt in to allowing custom core.sshCommand during repo.push (also reads WORKSTATION_GIT_ALLOW_CUSTOM_SSH_COMMAND=1)
    #[arg(long = "git-allow-custom-ssh-command")]
    git_allow_custom_ssh_command: bool,
}

#[derive(Debug, Subcommand)]
enum ServerCommand {
    /// Start the Workstation core daemon (default when no subcommand is provided)
    #[command(visible_alias = "start")]
    Serve(ServeArgs),

    /// Print JSON schemas for Workstation RPC types and exit
    Schema,

    /// Run ACP stdio adapter connected to the core socket
    AcpStdio {
        /// Working directory for ACP sessions
        #[arg(long)]
        cwd: Option<String>,
    },

    /// Run NDJSON stdio bridge to the core socket
    StdioBridge,
}

fn resolve_allowed_workspace_roots(cli_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in cli_roots {
        let s = p.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(env_roots) = std::env::var("WORKSTATION_ALLOWED_WORKSPACE_ROOTS") {
        for p in std::env::split_paths(&env_roots) {
            if !p.as_os_str().is_empty() {
                out.push(p);
            }
        }
    }
    out
}

fn default_home() -> PathBuf {
    std::env::var("WORKSTATION_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".workstation")
        })
}

fn resolve_home_and_socket(cli: &ServerCli) -> (PathBuf, PathBuf) {
    let home = cli.home.clone().unwrap_or_else(default_home);
    let socket = cli
        .socket
        .clone()
        .or_else(|| {
            std::env::var("WORKSTATION_CORE_SOCKET")
                .ok()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| home.join("workstation.sock"));
    (home, socket)
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn build_server_config(home: PathBuf, socket: PathBuf, args: &ServeArgs) -> ServerConfig {
    let remote = args.wss_bind.is_some();
    ServerConfig {
        home,
        socket_path: socket,
        omp_bin: args.omp_bin.clone(),
        wss_bind: args.wss_bind.clone(),
        wss_plain_loopback: args.allow_plain_ws,
        tls_cert: args.tls_cert.clone(),
        tls_key: args.tls_key.clone(),
        remote_enabled: remote,
        public_base_url: args
            .public_base_url
            .clone()
            .or_else(|| std::env::var("WORKSTATION_PUBLIC_BASE_URL").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        totp_secret_hex: args.totp_secret_hex.clone(),
        allowed_workspace_roots: resolve_allowed_workspace_roots(&args.allowed_workspace_roots),
        git_allow_hooks: args.git_allow_hooks || env_flag_enabled("WORKSTATION_GIT_ALLOW_HOOKS"),
        git_allow_custom_ssh_command: args.git_allow_custom_ssh_command
            || env_flag_enabled("WORKSTATION_GIT_ALLOW_CUSTOM_SSH_COMMAND"),
        ..Default::default()
    }
}

fn build_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime")
}

fn main() {
    let cli = ServerCli::parse();
    let (home, socket) = resolve_home_and_socket(&cli);

    let serve_args = match cli.command {
        Some(ServerCommand::Schema) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&workstation_server::types::export_json_schemas())
                    .unwrap_or_default()
            );
            return;
        }
        Some(ServerCommand::AcpStdio { cwd }) => {
            // SAFETY: Called in single-threaded main() before constructing the Tokio runtime.
            unsafe {
                std::env::set_var("WORKSTATION_CORE_SOCKET", &socket);
            }
            let cwd = cwd
                .or_else(|| {
                    std::env::current_dir()
                        .ok()
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "/tmp".into());
            let rt = build_runtime();
            if let Err(e) = rt.block_on(workstation_server::acp_stdio::run_acp_stdio(
                socket.clone(),
                cwd,
                "omp-rpc".to_string(),
            )) {
                eprintln!("acp-stdio error: {}", e);
                std::process::exit(1);
            }
            return;
        }
        Some(ServerCommand::StdioBridge) => {
            let rt = build_runtime();
            rt.block_on(workstation_server::bridge::run_stdio_bridge(
                socket.to_string_lossy().into_owned(),
            ));
            return;
        }
        Some(ServerCommand::Serve(args)) => args,
        None => cli.serve,
    };

    let wss_bind = serve_args.wss_bind.clone();
    let config = build_server_config(home.clone(), socket.clone(), &serve_args);

    let rt = build_runtime();
    rt.block_on(async move {
        let handle = match start_server(config).await {
            Ok(h) => h,
            Err(e) => {
                eprintln!("workstation-server failed to start: {}", e);
                std::process::exit(1);
            }
        };

        let ready = serde_json::json!({
            "engine": "rust-workstation-server", "pid": std::process::id(), "socket": socket, "home": home,
            "wssBind": wss_bind, "wssAddr": handle.local_addr.lock().unwrap().map(|a| a.to_string()), "ready": true
        });
        eprintln!(
            "WORKSTATION_SERVER_READY {}",
            serde_json::to_string(&ready).unwrap_or_default()
        );

        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("signal handler");
        tokio::select! {
            _ = sigterm.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        handle.shutdown().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn help_flag_exits_with_display_help_without_starting_server() {
        let err = ServerCli::try_parse_from(["workstation-server", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
    }

    #[test]
    fn version_flag_exits_with_display_version() {
        let err = ServerCli::try_parse_from(["workstation-server", "--version"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayVersion);
    }

    #[test]
    fn parses_serve_subcommand_and_direct_flags() {
        let cli = ServerCli::try_parse_from([
            "workstation-server",
            "serve",
            "--home",
            "/tmp/ws-home",
            "--socket",
            "/tmp/ws.sock",
            "--wss-bind",
            "127.0.0.1:8787",
            "--allow-plain-ws",
        ])
        .expect("serve subcommand should parse");
        assert_eq!(cli.home, Some(PathBuf::from("/tmp/ws-home")));
        assert_eq!(cli.socket, Some(PathBuf::from("/tmp/ws.sock")));
        match cli.command {
            Some(ServerCommand::Serve(args)) => {
                assert_eq!(args.wss_bind.as_deref(), Some("127.0.0.1:8787"));
                assert!(args.allow_plain_ws);
            }
            other => panic!("expected Serve subcommand, got {other:?}"),
        }

        let direct = ServerCli::try_parse_from([
            "workstation-server",
            "--socket",
            "/tmp/direct.sock",
            "--omp-bin",
            "/usr/local/bin/omp",
            "--allow-workspace-root",
            "/tmp/repo-a",
            "--allow-workspace-root",
            "/tmp/repo-b",
        ])
        .expect("direct flags without subcommand should parse");
        assert!(direct.command.is_none());
        assert_eq!(direct.socket, Some(PathBuf::from("/tmp/direct.sock")));
        assert_eq!(direct.serve.omp_bin.as_deref(), Some("/usr/local/bin/omp"));
        assert_eq!(
            direct.serve.allowed_workspace_roots,
            vec![PathBuf::from("/tmp/repo-a"), PathBuf::from("/tmp/repo-b")]
        );
    }

    #[test]
    fn parses_schema_and_acp_stdio_subcommands() {
        let schema = ServerCli::try_parse_from(["workstation-server", "schema"])
            .expect("schema subcommand should parse");
        assert!(matches!(schema.command, Some(ServerCommand::Schema)));

        let acp = ServerCli::try_parse_from([
            "workstation-server",
            "acp-stdio",
            "--socket",
            "/tmp/acp.sock",
            "--cwd",
            "/tmp/repo",
        ])
        .expect("acp-stdio subcommand should parse");
        assert_eq!(acp.socket, Some(PathBuf::from("/tmp/acp.sock")));
        match acp.command {
            Some(ServerCommand::AcpStdio { cwd }) => {
                assert_eq!(cwd.as_deref(), Some("/tmp/repo"));
            }
            other => panic!("expected AcpStdio, got {other:?}"),
        }
    }
}
