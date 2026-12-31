#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let socket = args
        .iter()
        .position(|a| a == "--socket")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .or_else(|| std::env::var("WORKBENCH_CORE_SOCKET").ok())
        .or_else(|| std::env::var("WB_CORE_SOCKET").ok())
        .unwrap_or_default();
    wb_server::bridge::run_stdio_bridge(socket).await;
}
