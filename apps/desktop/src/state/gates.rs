use super::*;

impl Store {
    pub fn gate_note_signal(&self, gate_id: &str) -> Signal<String> {
        let mut map = self.infra.gate_note_signals.lock().unwrap();
        if let Some(s) = map.get(gate_id) {
            return *s;
        }
        let s = signal(String::new());
        map.insert(gate_id.to_string(), s);
        s
    }

    pub fn lookup_gate_choice_label(&self, gate_id: &str, choice_id: &str) -> Option<String> {
        let ledger = self.ledger.get();
        let in_ledger = ledger
            .open_gates
            .iter()
            .chain(ledger.child_open_gates.iter())
            .find(|g| g.id == gate_id)
            .and_then(|g| g.choices.iter().find(|c| c.id == choice_id))
            .map(|c| c.label.trim().to_string())
            .filter(|s| !s.is_empty());
        if in_ledger.is_some() {
            return in_ledger;
        }
        let overview = self.overview.get();
        overview
            .open_gates
            .iter()
            .find(|g| g.id == gate_id)
            .and_then(|g| g.choices.iter().find(|c| c.id == choice_id))
            .map(|c| c.label.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                overview
                    .attention
                    .items
                    .iter()
                    .find(|a| a.gate_id == gate_id)
                    .and_then(|a| a.choices.iter().find(|c| c.id == choice_id))
                    .map(|c| c.label.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }

    pub fn resolve_gate(&self, gate_id: &str, choice: &str, digest: &str, revision: i64) {
        self.resolve_gate_with_note(gate_id, choice, digest, revision, "");
    }

    pub fn resolve_gate_with_note(
        &self,
        gate_id: &str,
        choice: &str,
        digest: &str,
        revision: i64,
        note: &str,
    ) {
        self.busy_gate.set(gate_id.to_string());
        let mut p = json!({ "gateId": gate_id, "choice": choice });
        if !digest.is_empty() {
            p["actionDigest"] = json!(digest);
        }
        if revision > 0 {
            p["expectedRevision"] = json!(revision);
        }
        if !note.trim().is_empty() {
            p["note"] = json!(note);
        }
        let gate_key = gate_id.to_string();
        let choice_owned = choice.to_string();
        let choice_label = self.lookup_gate_choice_label(gate_id, choice);
        let digest_owned = digest.to_string();
        let st = self.clone();
        let Some(tr) = self.transport() else {
            self.busy_gate.set(String::new());
            return;
        };
        rpc_spawn(async move {
            let res = blocking(move || tr.call("gate.resolve", p, Duration::from_secs(20))).await;
            st.busy_gate.set(String::new());
            match res {
                Ok(Ok(_)) => {
                    st.gate_note_signal(&gate_key).set(String::new());
                    st.set_notice(
                        crate::ui_copy::format_gate_resolved_toast(
                            &choice_owned,
                            choice_label.as_deref(),
                        ),
                        "ok",
                    );
                    st.refresh_overview();
                    st.refresh_ledger();
                    st.load_timeline();
                }
                Ok(Err(e)) => {
                    let msg = format!("{} {}", e.code, e.message).to_lowercase();
                    if msg.contains("step_up")
                        || msg.contains("step-up")
                        || msg.contains("elevated")
                    {
                        *st.infra.pending_gate.lock().unwrap() = Some(PendingGate {
                            gate_id: gate_key,
                            choice: choice_owned,
                            digest: digest_owned,
                            revision,
                        });
                        st.step_up_code.set(String::new());
                        st.step_up_error.set(String::new());
                        st.step_up_open.set(true);
                        st.set_notice("远程高危门禁需 TOTP 二次提权，请输入 6 位验证码", "warn");
                    } else {
                        st.set_notice(format!("门禁裁决失败: {e}"), "bad");
                    }
                }
                Err(e) => st.set_notice(format!("门禁任务异常: {e}"), "bad"),
            }
        });
    }

    pub fn submit_step_up(&self) {
        let code = self.step_up_code.get().trim().to_string();
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            self.step_up_error
                .set("请输入 6 位数字 TOTP 验证码".to_string());
            return;
        }
        if self.step_up_busy.get() {
            return;
        }
        let Some(tr) = self.transport() else {
            self.step_up_error.set("当前无活动连接".to_string());
            return;
        };
        self.step_up_busy.set(true);
        self.step_up_error.set(String::new());
        let jwk = self.infra.dpop.public_jwk_value();
        let st = self.clone();
        rpc_spawn(async move {
            let res = blocking(move || tr.step_up(&code, jwk)).await;
            st.step_up_busy.set(false);
            match res {
                Ok(Ok(scopes)) => {
                    if !scopes.is_empty() {
                        st.active_scopes.set(scopes.join(", "));
                    }
                    st.step_up_open.set(false);
                    st.set_notice("提权成功（5 分钟有效），正在重试刚才的门禁操作…", "ok");
                    let pending = st.infra.pending_gate.lock().unwrap().take();
                    if let Some(p) = pending {
                        st.resolve_gate(&p.gate_id, &p.choice, &p.digest, p.revision);
                    }
                }
                Ok(Err(e)) => st
                    .step_up_error
                    .set(format!("提权失败（TOTP 错误或服务器未配置密钥）: {e}")),
                Err(e) => st.step_up_error.set(format!("提权异常: {e}")),
            }
        });
    }
}
