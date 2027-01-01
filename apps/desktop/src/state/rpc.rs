use super::*;

impl Store {
    pub fn transport(&self) -> Option<Arc<dyn RpcTransport>> {
        self.infra.transport.lock().unwrap().clone()
    }

    pub fn rpc_do<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, T) + 'static,
    {
        let Some(tr) = self.transport() else {
            self.set_notice("尚未配置 Server 连接", "bad");
            return;
        };
        let method_s = method.to_string();
        let method_err = method.to_string();
        let st = self.clone();
        rpc_spawn(async move {
            let join =
                blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs)))
                    .await;
            match join {
                Ok(Ok(v)) => match serde_json::from_value::<T>(v) {
                    Ok(val) => apply(st, val),
                    Err(e) => {
                        st.conn.connected.set(true);
                        st.set_notice(format!("{method_err} 响应解析失败: {e}"), "bad");
                    }
                },
                Ok(Err(e)) => st.set_notice(format!("{method_err}: {e}"), "bad"),
                Err(e) => st.set_notice(format!("后台任务异常: {e}"), "bad"),
            }
        });
    }

    pub fn rpc_silent<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, Result<T, RpcError>) + 'static,
    {
        let Some(tr) = self.transport() else {
            apply(
                self.clone(),
                Err(RpcError::new("BRIDGE_UNAVAILABLE", "未连接")),
            );
            return;
        };
        let method_s = method.to_string();
        let st = self.clone();
        rpc_spawn(async move {
            let join =
                blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs)))
                    .await;
            let out = match join {
                Ok(Ok(v)) => serde_json::from_value::<T>(v)
                    .map_err(|e| RpcError::new("DECODE_ERROR", e.to_string())),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(RpcError::new("JOIN_ERROR", e.to_string())),
            };
            apply(st, out);
        });
    }

    pub fn run_self_test_rpc(socket_path: &str) -> Result<Value, RpcError> {
        let client = UdsClient::new(
            socket_path,
            Arc::new(|_| {}),
            Arc::new(|_, _| {}),
            Arc::new(|| {}),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_connected() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let health: Value =
            call_typed(&*client, "system.health", json!({}), Duration::from_secs(5))?;
        let engine = health.get("engine").and_then(Value::as_str).unwrap_or("");
        if engine != "rust-workstation-server" {
            return Err(RpcError::new(
                "ENGINE_MISMATCH",
                format!("expected rust-workstation-server, got {engine}"),
            ));
        }
        let ov: Overview = call_typed(
            &*client,
            "workstation.overview",
            json!({"limit": 10}),
            Duration::from_secs(5),
        )?;
        let res: Resources = call_typed(
            &*client,
            "workstation.resources",
            json!({}),
            Duration::from_secs(10),
        )?;
        let out = json!({
            "ok": true,
            "engine": engine,
            "pid": std::process::id(),
            "tasks": ov.missions.len(),
            "attention": ov.attention.total,
            "poolSlots": res.pool_slots.len(),
            "ui": "NSH (Native Shell) pure Rust, zero WebView, zero QuickJS",
        });
        client.close();
        Ok(out)
    }
}

pub(crate) fn rpc_spawn<F>(future: F) -> Spawned<F::Output>
where
    F: std::future::Future<Output = ()> + 'static,
{
    Owner::detached().run(|| spawn(future))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn pty_spawn(cwd: &str, cols: u16, rows: u16) -> std::io::Result<Arc<PtySession>> {
    PtySession::spawn_shell(cwd, cols, rows)
}
