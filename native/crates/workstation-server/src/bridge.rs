use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

pub async fn run_stdio_bridge(socket: String) {
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let mut stdin = BufReader::new(tokio::io::stdin());
        loop {
            let mut line = Vec::new();
            match stdin.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if line.iter().all(|b| b.is_ascii_whitespace()) {
                        continue;
                    }
                    if stdin_tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut stdout = tokio::io::stdout();
    let mut attempt = 0u32;

    loop {
        let stream = UnixStream::connect(&socket).await;
        let Ok(s) = stream else {
            attempt += 1;
            tokio::time::sleep(std::time::Duration::from_millis(
                (200u64 * 2u64.pow(attempt.min(6))).min(5000),
            ))
            .await;
            continue;
        };
        attempt = 0;
        let (r, mut w) = tokio::io::split(s);
        let mut reader = BufReader::new(r);

        loop {
            let mut line = Vec::new();
            tokio::select! {
                res = async {
                    let n = reader.read_until(b'\n', &mut line).await?;
                    Ok::<usize, std::io::Error>(n)
                } => {
                    match res {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() { return; }
                        }
                    }
                }
                msg = stdin_rx.recv() => {
                    match msg {
                        Some(line) => {
                            if w.write_all(&line).await.is_err() || w.flush().await.is_err() { break; }
                        }
                        None => { let _ = w.shutdown().await; return; }
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}
