use super::*;

impl Store {
    pub fn tick_refresh_coalescer(&self) {
        if self.conn.toast_visible.get()
            && now_ms()
                >= self
                    .infra
                    .features
                    .notice
                    .toast_expire_ms
                    .load(Ordering::SeqCst)
        {
            self.conn.toast_visible.set(false);
        }
        let Some(dirty) = self.infra.features.dirty.take_ready(now_ms()) else {
            return;
        };
        if dirty.overview {
            self.refresh_overview();
        }
        let has_sel = !self.nav.selected_id.get().is_empty();
        if dirty.mission && has_sel {
            self.refresh_ledger();
        }
        if dirty.timeline && has_sel {
            self.load_timeline();
        }
        if dirty.resources && self.nav.active_tab.get() == "pool" {
            self.refresh_resources();
            if self.supports_feature(workstation_desktop_core::DesktopFeature::MobileVerify) {
                self.load_mobile_devices();
            }
        }
    }

    pub(crate) fn reset_push_health(&self) {
        self.infra.transport.push.reset_health();
    }

    pub fn push_streams_healthy(&self) -> bool {
        self.infra.transport.push.streams_healthy()
    }

    pub fn poll_fallback_interval_ms(&self) -> u64 {
        workstation_desktop_core::poll_fallback_interval_ms(self.push_streams_healthy())
    }

    pub fn should_skip_fallback_ledger_poll(&self, selected_id: &str) -> bool {
        let ledger = self.mission.ledger.get_untracked();
        workstation_desktop_core::should_skip_fallback_ledger_poll(
            selected_id,
            &ledger.task.id,
            &ledger.task.status,
            ledger.steer_queue.turn_in_flight,
        )
    }

    pub fn tick_poll_fallback(&self) {
        if !self.conn.connected.get_untracked() {
            return;
        }
        let now = now_ms();
        let last_poll = self
            .infra
            .transport
            .push
            .last_poll_ms
            .load(Ordering::SeqCst);
        if now.saturating_sub(last_poll) < self.poll_fallback_interval_ms() {
            return;
        }
        if self.infra.features.dirty.snapshot().blocks_fallback_poll() {
            return;
        }
        self.infra
            .transport
            .push
            .last_poll_ms
            .store(now, Ordering::SeqCst);
        self.refresh_overview();
        let sel = self.nav.selected_id.get_untracked();
        if self.nav.active_tab.get_untracked() == "task"
            && !sel.is_empty()
            && !self.should_skip_fallback_ledger_poll(&sel)
        {
            self.refresh_ledger();
        }
    }

    pub fn subscribe_streams_if_needed(&self) {
        let Some(_tr) = self.transport() else { return };
        if !self.conn.connected.get() {
            return;
        }
        let epoch = self.infra.transport.push.conn_epoch.load(Ordering::SeqCst);

        if self
            .infra
            .transport
            .push
            .domain_sub_epoch
            .load(Ordering::SeqCst)
            != epoch
        {
            self.infra
                .transport
                .push
                .domain_sub_epoch
                .store(epoch, Ordering::SeqCst);
            let after_seq = *self.infra.transport.push.last_seen_seq.lock().unwrap();
            let seed_tid = {
                let s = self.nav.selected_id.get();
                if !s.is_empty() {
                    s
                } else {
                    self.nav
                        .overview
                        .get()
                        .missions
                        .first()
                        .map(|m| m.id.clone())
                        .unwrap_or_default()
                }
            };
            self.rpc_silent::<Value, _>(
                "context.events",
                json!({"taskId": seed_tid, "limit": 1, "tail": true}),
                10,
                move |st, res| {
                    let mut cursor = after_seq;
                    if let Ok(v) = res
                        && let Some(evs) = v.get("events").and_then(Value::as_array)
                        && let Some(last_ev) = evs.last()
                        && let Some(sq) = last_ev.get("seq").and_then(Value::as_i64)
                    {
                        cursor = cursor.max(sq);
                    }
                    *st.infra.transport.push.last_seen_seq.lock().unwrap() = cursor;
                    let params = json!({
                        "channel": "workstation_domain_events",
                        "subscriptionId": format!("workstation_domain_events_{epoch}"),
                        "method": "events.subscribe",
                        "params": {"channel": "workstation_domain_events"},
                        "afterSeq": cursor,
                    });
                    if let Some(tr_b) = st.transport() {
                        let st_err = st.clone();
                        rpc_spawn(async move {
                            match blocking(move || {
                                tr_b.call("bridge.subscribe", params, Duration::from_secs(10))
                            })
                            .await
                            {
                                Ok(Ok(_)) => {
                                    if st_err
                                        .infra
                                        .transport
                                        .push
                                        .conn_epoch
                                        .load(Ordering::SeqCst)
                                        == epoch
                                    {
                                        st_err
                                            .infra
                                            .transport
                                            .push
                                            .domain_push_active_epoch
                                            .store(epoch, Ordering::SeqCst);
                                    }
                                }
                                Ok(Err(e)) => {
                                    log::warn!(
                                        "bridge.subscribe failed (will retry on reconnect): {e}"
                                    );
                                    let _ = st_err
                                        .infra
                                        .transport
                                        .push
                                        .domain_sub_epoch
                                        .compare_exchange(
                                            epoch,
                                            0,
                                            Ordering::SeqCst,
                                            Ordering::SeqCst,
                                        );
                                    let _ = st_err
                                        .infra
                                        .transport
                                        .push
                                        .domain_push_active_epoch
                                        .compare_exchange(
                                            epoch,
                                            0,
                                            Ordering::SeqCst,
                                            Ordering::SeqCst,
                                        );
                                }
                                Err(e) => {
                                    log::warn!("bridge.subscribe task error: {e}");
                                    let _ = st_err
                                        .infra
                                        .transport
                                        .push
                                        .domain_sub_epoch
                                        .compare_exchange(
                                            epoch,
                                            0,
                                            Ordering::SeqCst,
                                            Ordering::SeqCst,
                                        );
                                    let _ = st_err
                                        .infra
                                        .transport
                                        .push
                                        .domain_push_active_epoch
                                        .compare_exchange(
                                            epoch,
                                            0,
                                            Ordering::SeqCst,
                                            Ordering::SeqCst,
                                        );
                                }
                            }
                        });
                    }
                },
            );
            self.rpc_silent::<Value, _>(
                "live.subscribe",
                json!({"channel": "workstation_hub_push", "topic": "overview"}),
                10,
                move |st, res| match res {
                    Ok(_) => {
                        if st.infra.transport.push.conn_epoch.load(Ordering::SeqCst) == epoch {
                            st.infra
                                .transport
                                .push
                                .hub_push_active_epoch
                                .store(epoch, Ordering::SeqCst);
                        }
                    }
                    Err(e) => {
                        log::warn!(
                            "live.subscribe(overview) failed (will retry on reconnect): {e}"
                        );
                        let _ = st
                            .infra
                            .transport
                            .push
                            .hub_push_active_epoch
                            .compare_exchange(epoch, 0, Ordering::SeqCst, Ordering::SeqCst);
                    }
                },
            );
        }

        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let key = format!("{epoch}:{tid}");
        let already = {
            let mut set = self.infra.transport.push.stream_sub_keys.lock().unwrap();
            if set.contains(&key) {
                true
            } else {
                set.insert(key.clone());
                false
            }
        };
        if already {
            return;
        }
        let ch_name = format!("workstation_stream:{tid}");
        let topic = format!("task_stream:{tid}");
        self.rpc_silent::<Value, _>(
            "live.subscribe",
            json!({"channel": ch_name, "topic": topic}),
            10,
            move |st, res| {
                if let Err(e) = res {
                    log::warn!("live.subscribe({topic}) failed: {e}");
                    st.infra
                        .transport
                        .push
                        .stream_sub_keys
                        .lock()
                        .unwrap()
                        .remove(&key);
                }
            },
        );
    }
}
