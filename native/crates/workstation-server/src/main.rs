use std::path::PathBuf;
use workstation_server::ServerConfig;
use workstation_server::server::start_server;

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn arg_values(args: &[String], flag: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag
            && let Some(v) = args.get(i + 1)
        {
            if !v.trim().is_empty() {
                out.push(PathBuf::from(v.trim()));
            }
            i += 2;
            continue;
        }
        i += 1;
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

fn build_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sub = args.first().map(|s| s.as_str()).unwrap_or("serve");

    let home = arg_value(&args, "--home")
        .map(PathBuf::from)
        .unwrap_or_else(default_home);
    let socket = arg_value(&args, "--socket")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("WORKSTATION_CORE_SOCKET")
                .ok()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| home.join("workstation.sock"));

    match sub {
        "schema" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&workstation_server::types::export_json_schemas())
                    .unwrap_or_default()
            );
            return;
        }
        "acp-stdio" => {
            // SAFETY: Called in single-threaded main() before constructing the Tokio runtime.
            unsafe {
                std::env::set_var("WORKSTATION_CORE_SOCKET", &socket);
            }
            let cwd = arg_value(&args, "--cwd")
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
        "stdio-bridge" => {
            let rt = build_runtime();
            rt.block_on(workstation_server::bridge::run_stdio_bridge(
                socket.to_string_lossy().into_owned(),
            ));
            return;
        }
        "serve" | "start" => {}
        _ => {
            // Also accept flags directly without subcommand
        }
    }

    let wss_bind = arg_value(&args, "--wss-bind");
    let tls_cert = arg_value(&args, "--tls-cert").map(PathBuf::from);
    let tls_key = arg_value(&args, "--tls-key").map(PathBuf::from);
    let remote = wss_bind.is_some();
    let config = ServerConfig {
        home: home.clone(),
        socket_path: socket.clone(),
        omp_bin: arg_value(&args, "--omp-bin"),
        wss_bind: wss_bind.clone(),
        wss_plain_loopback: args.iter().any(|a| a == "--allow-plain-ws"),
        tls_cert,
        tls_key,
        remote_enabled: remote,
        totp_secret_hex: arg_value(&args, "--totp-secret-hex"),
        allowed_workspace_roots: arg_values(&args, "--allow-workspace-root"),
        ..Default::default()
    };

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
        eprintln!("WORKSTATION_SERVER_READY {}", serde_json::to_string(&ready).unwrap_or_default());

        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! {
            _ = sigterm.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        handle.shutdown().await;
    });
}
