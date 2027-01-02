use super::*;

impl Store {
    pub fn start_engine_loops(&self) {
        self.start_intervals_only();
        self.connect_local_with_persist(&self.local_socket_path(), false);
    }

    pub fn start_engine_loops_with(&self, transport: Arc<dyn RpcTransport>) {
        self.start_intervals_only();
        self.infra.transport_gen.fetch_add(1, Ordering::SeqCst);
        self.reset_push_health();
        self.close_active_transports();
        self.infra.transport.lock().unwrap().replace(transport);
        self.set_connection_state(workstation_desktop_core::ConnectionState::Connected);
        self.conn.last_conn_error.set(String::new());
        self.infra
            .last_dirty_ms
            .store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.subscribe_streams_if_needed();
        self.refresh_capabilities();
        self.refresh_all();
    }

    pub fn refresh_capabilities(&self) {
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);
        self.conn.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::FetchStarted { epoch },
            );
        });
        self.rpc_silent::<CapabilityManifest, _>(
            "system.capabilities",
            json!({}),
            8,
            move |st, res| {
                let mut succeeded = false;
                st.conn.capabilities.update(|cap| match res {
                    Ok(manifest) => {
                        succeeded = true;
                        workstation_desktop_core::reduce_capabilities(
                            cap,
                            workstation_desktop_core::CapabilityEvent::FetchSucceeded {
                                epoch,
                                manifest,
                            },
                        );
                    }
                    Err(e) => {
                        workstation_desktop_core::reduce_capabilities(
                            cap,
                            workstation_desktop_core::CapabilityEvent::FetchFailed {
                                epoch,
                                code: e.code,
                                message: e.message,
                            },
                        );
                    }
                });
                if succeeded {
                    st.reconcile_driver_selections();
                }
            },
        );
    }

    pub fn reconcile_driver_selections(&self) {
        let cap = self.conn.capabilities.get_untracked();
        let launch_opts = cap.driver_options(false);
        let next_launch =
            cap.resolve_selected_driver(&self.launch.launch_driver.get_untracked(), &launch_opts);
        if self.launch.launch_driver.get_untracked() != next_launch {
            self.launch.launch_driver.set(next_launch);
        }
        let capsule_opts = cap.driver_options(true);
        let next_capsule = cap
            .resolve_selected_driver(&self.capsule.capsule_driver.get_untracked(), &capsule_opts);
        if self.capsule.capsule_driver.get_untracked() != next_capsule {
            self.capsule.capsule_driver.set(next_capsule);
        }
        let studio_launch_opts = cap.studio_driver_options(false);
        let next_studio_launch = cap.resolve_selected_driver(
            &self.wf_studio.launch_driver.get_untracked(),
            &studio_launch_opts,
        );
        if self.wf_studio.launch_driver.get_untracked() != next_studio_launch {
            self.wf_studio.launch_driver.set(next_studio_launch);
        }
        let studio_node_opts = cap.studio_driver_options(true);
        let next_studio_node = cap.resolve_selected_driver(
            &self.wf_studio.sel_driver_kind.get_untracked(),
            &studio_node_opts,
        );
        if self.wf_studio.sel_driver_kind.get_untracked() != next_studio_node {
            self.wf_studio.sel_driver_kind.set(next_studio_node);
        }
    }

    pub fn has_capability(&self, capability_id: &str) -> bool {
        self.conn.capabilities.get().has_capability(capability_id)
    }

    pub fn supports_feature(&self, feature: workstation_desktop_core::DesktopFeature) -> bool {
        self.conn.capabilities.get().supports_feature(feature)
    }

    pub fn driver_options(&self, compact: bool) -> Vec<workstation_desktop_core::DriverOption> {
        self.conn.capabilities.get().driver_options(compact)
    }

    pub fn studio_driver_options(
        &self,
        include_inherit: bool,
    ) -> Vec<workstation_desktop_core::DriverOption> {
        self.conn
            .capabilities
            .get()
            .studio_driver_options(include_inherit)
    }

    fn start_intervals_only(&self) {
        if self.infra.intervals_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let st = self.clone();
        set_interval(Duration::from_millis(110), move || {
            st.engine_tick();
        });
    }

    fn engine_tick(&self) {
        self.tick_pushes();
        self.tick_refresh_coalescer();
        self.tick_poll_fallback();
        self.tick_workflow_studio();
        self.tick_omni_search();
        self.tick_mr_poll();
    }

    pub fn tick_pushes(&self) {
        let current_gen = self.infra.transport_gen.load(Ordering::SeqCst);
        let mut events: Vec<(String, Value)> = Vec::new();
        {
            let rx = self.infra.tagged_push_rx.lock().unwrap();
            for (ev_gen, ch, data) in rx.try_iter().take(1000) {
                if ev_gen == current_gen {
                    events.push((ch, data));
                }
            }
        }
        {
            let rx = self.infra.push_rx.lock().unwrap();
            events.extend(rx.try_iter().take(1000));
        }
        if events.is_empty() {
            return;
        }
        let sel = self.nav.selected_id.get();
        let out = {
            let mut seq_guard = self.infra.last_seen_seq.lock().unwrap();
            crate::store_logic::reduce_push_batch(events, &sel, &mut seq_guard)
        };

        for lc in out.lifecycle_events {
            match lc {
                ConnectionEvent::Connecting => {
                    if !self.conn.connected.get() {
                        self.set_connection_state(
                            workstation_desktop_core::ConnectionState::Connecting,
                        );
                    }
                    if self.conn.conn_mode.get() == "wss" && !self.conn.connected.get() {
                        self.conn
                            .active_scopes
                            .set("正在完成 DPoP 鉴权…".to_string());
                    }
                }
                ConnectionEvent::Connected { scopes } => {
                    let was_connected = self.conn.connected.get();
                    self.set_connection_state(workstation_desktop_core::ConnectionState::Connected);
                    self.conn.last_conn_error.set(String::new());
                    let mode = self.conn.conn_mode.get();
                    if mode == "wss" {
                        self.conn.active_scopes.set(if scopes.is_empty() {
                            "已鉴权（服务器未返回 scope 列表）".to_string()
                        } else {
                            scopes.join(", ")
                        });
                    } else {
                        self.conn
                            .active_scopes
                            .set("本机全权 (local UDS)".to_string());
                    }
                    let should_notify = self
                        .infra
                        .pending_connect_notice
                        .swap(false, Ordering::SeqCst);
                    if should_notify || !was_connected {
                        if mode == "wss" {
                            self.set_notice("远程 WSS 已连接并完成 DPoP 设备绑定鉴权", "ok");
                        } else if should_notify {
                            self.set_notice("已连接到本地 UDS 服务", "ok");
                        }
                    }
                }
                ConnectionEvent::Failed { error } => {
                    self.reset_push_health();
                    self.set_connection_state(
                        workstation_desktop_core::ConnectionState::Disconnected,
                    );
                    let error = crate::ui_copy::format_connection_error(&error);
                    let prev_err = self.conn.last_conn_error.get();
                    self.conn.last_conn_error.set(error.clone());
                    let mode = self.conn.conn_mode.get();
                    if mode == "wss" {
                        self.conn.active_scopes.set(format!("连接失败: {error}"));
                    }
                    let had_pending = self
                        .infra
                        .pending_connect_notice
                        .swap(false, Ordering::SeqCst);
                    if had_pending || prev_err != error {
                        if mode == "wss" {
                            self.set_notice(format!("远程连接失败: {error}"), "bad");
                        } else if had_pending {
                            self.set_notice(format!("本地连接失败: {error}"), "bad");
                        }
                    }
                }
                ConnectionEvent::Disconnected { reason } => {
                    self.reset_push_health();
                    self.set_connection_state(
                        workstation_desktop_core::ConnectionState::Disconnected,
                    );
                    self.set_dock_badge(0);
                    if let Some(r) = reason
                        && !r.is_empty()
                        && self.conn.last_conn_error.get().is_empty()
                    {
                        self.conn
                            .last_conn_error
                            .set(crate::ui_copy::format_connection_error(&r));
                    }
                }
            }
        }

        if let Some(err) = out.conn_error {
            self.conn
                .last_conn_error
                .set(crate::ui_copy::format_connection_error(&err));
        }
        if let Some(next_state) = out.conn_state {
            self.set_connection_state(next_state);
            if next_state == workstation_desktop_core::ConnectionState::Connected {
                self.conn.last_conn_error.set(String::new());
            } else if next_state == workstation_desktop_core::ConnectionState::Disconnected {
                self.reset_push_health();
                self.set_dock_badge(0);
            }
        } else if let Some(conn) = out.status_conn {
            self.set_connection_state(if conn {
                workstation_desktop_core::ConnectionState::Connected
            } else {
                workstation_desktop_core::ConnectionState::Disconnected
            });
            if conn {
                self.conn.last_conn_error.set(String::new());
            } else {
                self.reset_push_health();
                self.set_dock_badge(0);
            }
        }
        if !out.notifications.is_empty() {
            let ov = self.nav.overview.get();
            for ev in out.notifications {
                let should_send = self
                    .infra
                    .notified_events
                    .lock()
                    .unwrap()
                    .insert_if_new(&ev.dedup_key);
                if should_send {
                    let body = Self::enrich_notification_body(&ov, &ev);
                    self.infra
                        .notifier
                        .notify(&ev.title, &body, ev.sound.as_deref());
                }
            }
        }
        if out.clear_stream {
            self.mission.stream_text.set(String::new());
            self.mission.stream_thought.set(String::new());
        }
        if !out.text_delta.is_empty() {
            self.mission
                .stream_text
                .update(|s| s.push_str(&out.text_delta));
        }
        if !out.thought_delta.is_empty() {
            self.mission.stream_thought.update(|s| {
                crate::store_logic::append_bounded_thought(
                    s,
                    &out.thought_delta,
                    crate::store_logic::STREAM_THOUGHT_MAX_BYTES,
                );
            });
        }
        if let Some(usage) = out.live_usage {
            self.mission.ledger.update(|m_arc| {
                let m = Arc::make_mut(m_arc);
                if let Some(toks) = usage.total_tokens {
                    m.budget.total_tokens = toks.max(0);
                }
                if usage.cost_known {
                    m.budget.cost_known = true;
                    if let Some(spent) = usage.spent_usd {
                        m.budget.spent_usd = spent;
                        m.task.spent_usd = m.task.spent_usd.max(spent);
                    }
                }
                if usage.context_used.is_some() {
                    m.budget.context_used = usage.context_used;
                }
                if usage.context_size.is_some() {
                    m.budget.context_size = usage.context_size;
                }
            });
        }
        if out.opened {
            self.set_connection_state(workstation_desktop_core::ConnectionState::Connected);
            let epoch = self.infra.conn_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            self.reset_push_health();
            self.conn.capabilities.update(|cap| {
                workstation_desktop_core::reduce_capabilities(
                    cap,
                    workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
                );
            });
            self.infra.stream_sub_keys.lock().unwrap().clear();
            // Reset incremental timeline cursor on connection open/reconnect so next refresh does a full tail snapshot.
            self.infra.timeline_latest_seq.store(0, Ordering::SeqCst);
            self.infra.timeline_fallback_seq.store(0, Ordering::SeqCst);
            self.infra.timeline_raw_events.lock().unwrap().clear();
            self.infra.timeline_open_tools.lock().unwrap().clear();
            self.infra.last_poll_ms.store(now_ms(), Ordering::SeqCst);
            self.subscribe_streams_if_needed();
            self.refresh_capabilities();
        }
        if out.dirty_overview || out.dirty_mission || out.dirty_timeline || out.dirty_resources {
            self.mark_dirty_scoped(
                out.dirty_overview,
                out.dirty_mission,
                out.dirty_timeline,
                out.dirty_resources,
            );
        }
    }

    pub fn tick_refresh_coalescer(&self) {
        if self.conn.toast_visible.get()
            && now_ms() >= self.infra.toast_expire_ms.load(Ordering::SeqCst)
        {
            self.conn.toast_visible.set(false);
        }
        let dirty_o = self.infra.dirty_overview.load(Ordering::SeqCst);
        let dirty_m = self.infra.dirty_mission.load(Ordering::SeqCst);
        let dirty_t = self.infra.dirty_timeline.load(Ordering::SeqCst);
        let dirty_r = self.infra.dirty_resources.load(Ordering::SeqCst);
        if !(dirty_o || dirty_m || dirty_t || dirty_r) {
            return;
        }
        let now = now_ms();
        let last = self.infra.last_dirty_ms.load(Ordering::SeqCst);
        let first = self.infra.first_dirty_ms.load(Ordering::SeqCst);
        if !workstation_desktop_core::should_flush_dirty_window(now, first, last) {
            return;
        }
        self.infra.first_dirty_ms.store(0, Ordering::SeqCst);
        if dirty_o {
            self.infra.dirty_overview.store(false, Ordering::SeqCst);
            self.refresh_overview();
        }
        let has_sel = !self.nav.selected_id.get().is_empty();
        if dirty_m {
            self.infra.dirty_mission.store(false, Ordering::SeqCst);
            if has_sel {
                self.refresh_ledger();
            }
        }
        if dirty_t {
            self.infra.dirty_timeline.store(false, Ordering::SeqCst);
            if has_sel {
                self.load_timeline();
            }
        }
        if dirty_r {
            self.infra.dirty_resources.store(false, Ordering::SeqCst);
            if self.nav.active_tab.get() == "pool" {
                self.refresh_resources();
                if self.supports_feature(workstation_desktop_core::DesktopFeature::MobileVerify) {
                    self.load_mobile_devices();
                }
            }
        }
    }

    pub(crate) fn reset_push_health(&self) {
        self.infra
            .domain_push_active_epoch
            .store(0, Ordering::SeqCst);
        self.infra.hub_push_active_epoch.store(0, Ordering::SeqCst);
    }

    pub fn push_streams_healthy(&self) -> bool {
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);
        epoch > 0
            && self.infra.domain_push_active_epoch.load(Ordering::SeqCst) == epoch
            && self.infra.hub_push_active_epoch.load(Ordering::SeqCst) == epoch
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
        let last_poll = self.infra.last_poll_ms.load(Ordering::SeqCst);
        if now.saturating_sub(last_poll) < self.poll_fallback_interval_ms() {
            return;
        }
        if self.infra.dirty_overview.load(Ordering::SeqCst)
            || self.infra.dirty_mission.load(Ordering::SeqCst)
            || self.infra.dirty_timeline.load(Ordering::SeqCst)
        {
            return;
        }
        self.infra.last_poll_ms.store(now, Ordering::SeqCst);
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
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);

        if self.infra.domain_sub_epoch.load(Ordering::SeqCst) != epoch {
            self.infra.domain_sub_epoch.store(epoch, Ordering::SeqCst);
            let after_seq = *self.infra.last_seen_seq.lock().unwrap();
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
                    *st.infra.last_seen_seq.lock().unwrap() = cursor;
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
                                    if st_err.infra.conn_epoch.load(Ordering::SeqCst) == epoch {
                                        st_err
                                            .infra
                                            .domain_push_active_epoch
                                            .store(epoch, Ordering::SeqCst);
                                    }
                                }
                                Ok(Err(e)) => {
                                    log::warn!(
                                        "bridge.subscribe failed (will retry on reconnect): {e}"
                                    );
                                    let _ = st_err.infra.domain_sub_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                    let _ = st_err.infra.domain_push_active_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                }
                                Err(e) => {
                                    log::warn!("bridge.subscribe task error: {e}");
                                    let _ = st_err.infra.domain_sub_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                    let _ = st_err.infra.domain_push_active_epoch.compare_exchange(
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
                        if st.infra.conn_epoch.load(Ordering::SeqCst) == epoch {
                            st.infra
                                .hub_push_active_epoch
                                .store(epoch, Ordering::SeqCst);
                        }
                    }
                    Err(e) => {
                        log::warn!(
                            "live.subscribe(overview) failed (will retry on reconnect): {e}"
                        );
                        let _ = st.infra.hub_push_active_epoch.compare_exchange(
                            epoch,
                            0,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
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
            let mut set = self.infra.stream_sub_keys.lock().unwrap();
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
                    st.infra.stream_sub_keys.lock().unwrap().remove(&key);
                }
            },
        );
    }
}
