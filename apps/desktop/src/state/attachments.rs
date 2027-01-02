use super::*;
use workstation_desktop_core::{
    ComposerAttachment, ComposerTarget, MAX_COMPOSER_ATTACHMENTS, MAX_COMPOSER_IMAGE_BYTES,
    MentionCandidate, MentionCandidateKind, apply_at_mention_selection, detect_image_mime,
    make_diff_attachment, make_file_attachment, make_image_attachment,
};

impl Store {
    pub fn attachments_signal(
        &self,
        target: ComposerTarget,
    ) -> ReadSignal<Vec<ComposerAttachment>> {
        self.attachments_signal_mut(target).read_only()
    }

    fn attachments_signal_mut(&self, target: ComposerTarget) -> Signal<Vec<ComposerAttachment>> {
        match target {
            ComposerTarget::Steer => self.mission.steer_attachments,
            ComposerTarget::NewTask => self.launch.launch_attachments,
            ComposerTarget::Omni => self.omni.omni_attachments,
        }
    }

    pub fn composer_text_signal(&self, target: ComposerTarget) -> ReadSignal<String> {
        self.composer_text_signal_mut(target).read_only()
    }

    fn composer_text_signal_mut(&self, target: ComposerTarget) -> Signal<String> {
        match target {
            ComposerTarget::Steer => self.mission.steer_text,
            ComposerTarget::NewTask => self.launch.launch_goal,
            ComposerTarget::Omni => self.omni.omni_goal,
        }
    }

    pub fn mention_picker_signal(&self, target: ComposerTarget) -> ReadSignal<bool> {
        self.mention_picker_signal_mut(target).read_only()
    }

    fn mention_picker_signal_mut(&self, target: ComposerTarget) -> Signal<bool> {
        match target {
            ComposerTarget::Steer => self.mission.steer_mention_open,
            ComposerTarget::NewTask => self.launch.launch_mention_open,
            ComposerTarget::Omni => self.omni.omni_mention_open,
        }
    }

    pub fn close_mention_picker(&self, target: ComposerTarget) {
        self.mention_picker_signal_mut(target).set(false);
    }

    pub fn composer_workspace_target(
        &self,
        target: ComposerTarget,
    ) -> (Option<String>, Option<String>) {
        match target {
            ComposerTarget::Steer => {
                let tid = self.nav.selected_id.get().trim().to_string();
                let cwd = self
                    .mission
                    .ledger
                    .get()
                    .task
                    .effective_cwd
                    .trim()
                    .to_string();
                (
                    (!tid.is_empty()).then_some(tid),
                    (!cwd.is_empty()).then_some(cwd),
                )
            }
            ComposerTarget::NewTask | ComposerTarget::Omni => {
                let cwd = self.launch.launch_cwd.get().trim().to_string();
                let fallback_cwd = self
                    .mission
                    .ledger
                    .get()
                    .task
                    .effective_cwd
                    .trim()
                    .to_string();
                let eff_cwd = if !cwd.is_empty() {
                    Some(cwd)
                } else if !fallback_cwd.is_empty() {
                    Some(fallback_cwd)
                } else {
                    None
                };
                (None, eff_cwd)
            }
        }
    }

    pub fn load_mention_candidates_for(&self, target: ComposerTarget) {
        let (task_id, cwd) = self.composer_workspace_target(target);
        let cache_key = format!(
            "{}|{}",
            task_id.as_deref().unwrap_or(""),
            cwd.as_deref().unwrap_or("")
        );
        if cache_key == "|" {
            return;
        }
        {
            let mut guard = self
                .infra
                .features
                .timeline
                .mention_loaded_key
                .lock()
                .unwrap();
            if *guard == cache_key
                && (!self.mission.mention_files.get().is_empty()
                    || !self.mission.mention_diffs.get().is_empty())
            {
                return;
            }
            *guard = cache_key;
        }
        self.mission.mention_loading.set(true);

        if let Some(ref root) = cwd {
            self.rpc_silent::<Value, _>(
                "repo.tree",
                json!({ "cwd": root, "subdir": "", "limit": 200 }),
                15,
                |st, res| {
                    st.mission.mention_loading.set(false);
                    if let Ok(v) = res
                        && let Some(entries) = v.get("entries").and_then(Value::as_array)
                    {
                        let files: Vec<String> = entries
                            .iter()
                            .filter(|e| {
                                e.get("kind").and_then(Value::as_str) != Some("dir")
                                    && e.get("isDir").and_then(Value::as_bool) != Some(true)
                            })
                            .filter_map(|e| {
                                e.get("path")
                                    .or_else(|| e.get("name"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .collect();
                        st.mission.mention_files.set(files);
                    }
                },
            );
        } else {
            self.mission.mention_loading.set(false);
        }

        let mut diff_params = json!({});
        if let Some(ref tid) = task_id {
            diff_params["taskId"] = json!(tid);
        } else if let Some(ref root) = cwd {
            diff_params["cwd"] = json!(root);
        }
        if diff_params.as_object().is_some_and(|m| !m.is_empty()) {
            self.rpc_silent::<DiffResponse, _>("repo.diff", diff_params, 15, |st, res| {
                if let Ok(d) = res {
                    let paths: Vec<String> = d.files.into_iter().map(|f| f.path).collect();
                    st.mission.mention_diffs.set(paths);
                }
            });
        }
    }

    pub fn toggle_mention_picker(&self, target: ComposerTarget) {
        let sig = self.mention_picker_signal_mut(target);
        let next = !sig.get();
        sig.set(next);
        if next {
            self.load_mention_candidates_for(target);
        }
    }

    fn push_attachment(&self, target: ComposerTarget, att: ComposerAttachment) {
        let sig = self.attachments_signal_mut(target);
        let mut list = sig.get();
        if list.len() >= MAX_COMPOSER_ATTACHMENTS {
            self.set_notice(
                format!("单次最多附加 {MAX_COMPOSER_ATTACHMENTS} 个上下文或图片"),
                "warn",
            );
            return;
        }
        // Deduplicate identical file/diff attachments
        if list.iter().any(|existing| existing.payload == att.payload) {
            return;
        }
        list.push(att);
        sig.set(list);
    }

    pub fn attach_file(&self, target: ComposerTarget, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        let id = format!("att_{}", now_ms());
        self.push_attachment(target, make_file_attachment(id, trimmed));
    }

    pub fn attach_diff(&self, target: ComposerTarget, path: Option<&str>) {
        let id = format!("att_{}", now_ms());
        self.push_attachment(target, make_diff_attachment(id, path));
    }

    pub fn select_mention_candidate(&self, target: ComposerTarget, cand: &MentionCandidate) {
        match cand.kind {
            MentionCandidateKind::File => {
                self.attach_file(target, &cand.path);
                let text_sig = self.composer_text_signal_mut(target);
                let updated = apply_at_mention_selection(&text_sig.get(), &cand.path);
                text_sig.set(updated);
            }
            MentionCandidateKind::Diff => {
                self.attach_diff(target, Some(&cand.path));
                let text_sig = self.composer_text_signal_mut(target);
                let updated = apply_at_mention_selection(&text_sig.get(), &cand.label);
                text_sig.set(updated);
            }
            MentionCandidateKind::DiffAll => {
                self.attach_diff(target, None);
                let text_sig = self.composer_text_signal_mut(target);
                let updated = apply_at_mention_selection(&text_sig.get(), "diff");
                text_sig.set(updated);
            }
        }
        self.mention_picker_signal_mut(target).set(false);
    }

    pub fn attach_image_bytes(
        &self,
        target: ComposerTarget,
        name: &str,
        mime_type: Option<&str>,
        bytes: &[u8],
    ) {
        if bytes.len() > MAX_COMPOSER_IMAGE_BYTES {
            self.set_notice("图片体积超过 4 MB 上限，无法附加", "bad");
            return;
        }
        let Some(mime) = mime_type
            .filter(|m| !m.trim().is_empty())
            .or_else(|| detect_image_mime(name, bytes))
        else {
            self.set_notice("仅支持 PNG、JPEG、WebP 或 GIF 图片", "warn");
            return;
        };
        let b64 = STANDARD.encode(bytes);
        let id = format!("img_{}", now_ms());
        match make_image_attachment(id, name, mime, b64, bytes.len()) {
            Ok(att) => {
                self.push_attachment(target, att);
            }
            Err(err) => {
                self.set_notice(err, "bad");
            }
        }
    }

    pub fn attach_image_from_path(&self, target: ComposerTarget, path: &std::path::Path) {
        match std::fs::read(path) {
            Ok(bytes) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "image.png".to_string());
                self.attach_image_bytes(target, &name, None, &bytes);
            }
            Err(e) => {
                self.set_notice(format!("读取图片失败: {e}"), "bad");
            }
        }
    }

    pub fn paste_clipboard_image(&self, target: ComposerTarget) {
        let st = self.clone();
        rpc_spawn(async move {
            let res = blocking(read_clipboard_image_blocking).await;
            match res {
                Ok(Ok((name, mime, bytes))) => {
                    st.attach_image_bytes(target, &name, Some(&mime), &bytes);
                }
                Ok(Err(msg)) => {
                    st.set_notice(msg, "warn");
                }
                Err(e) => {
                    st.set_notice(format!("剪贴板读取失败: {e}"), "warn");
                }
            }
        });
    }

    pub fn pick_image_file(&self, target: ComposerTarget) {
        let st = self.clone();
        rpc_spawn(async move {
            match blocking(open_native_image_picker_blocking).await {
                Ok(Ok(Some(path))) => {
                    st.attach_image_from_path(target, &path);
                }
                Ok(Ok(None)) => {}
                Ok(Err(msg)) => {
                    st.set_notice(msg, "warn");
                }
                Err(e) => {
                    st.set_notice(format!("打开文件选择器失败: {e}"), "warn");
                }
            }
        });
    }

    pub fn remove_attachment(&self, target: ComposerTarget, id: &str) {
        let sig = self.attachments_signal_mut(target);
        let next: Vec<ComposerAttachment> =
            sig.get().into_iter().filter(|item| item.id != id).collect();
        sig.set(next);
    }

    pub fn clear_attachments(&self, target: ComposerTarget) {
        self.attachments_signal_mut(target).set(Vec::new());
        self.mention_picker_signal_mut(target).set(false);
    }
}

fn read_clipboard_image_blocking() -> Result<(String, String, Vec<u8>), String> {
    #[cfg(target_os = "macos")]
    {
        let tmp_path = std::env::temp_dir().join(format!("ws-clip-{}.png", now_ms()));
        let script = format!(
            "try\n\
             set imgData to the clipboard as «class PNGf»\n\
             set f to open for access POSIX file \"{}\" with write permission\n\
             set eof of f to 0\n\
             write imgData to f\n\
             close access f\n\
             return \"OK\"\n\
             on error errMsg\n\
             return \"ERR:\" & errMsg\n\
             end try",
            tmp_path.display()
        );
        let output = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .map_err(|e| format!("调用 macOS 剪贴板失败: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim() == "OK" && tmp_path.exists() {
            let bytes = std::fs::read(&tmp_path).map_err(|e| format!("读取剪贴板图片失败: {e}"))?;
            let _ = std::fs::remove_file(&tmp_path);
            if !bytes.is_empty() {
                return Ok(("clipboard.png".to_string(), "image/png".to_string(), bytes));
            }
        }
        let _ = std::fs::remove_file(&tmp_path);
        Err("剪贴板中未检测到 PNG 图片".to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        for (bin, args) in [
            ("wl-paste", &["--type", "image/png"][..]),
            (
                "xclip",
                &["-selection", "clipboard", "-t", "image/png", "-o"][..],
            ),
        ] {
            if let Ok(out) = std::process::Command::new(bin).args(args).output()
                && out.status.success()
                && !out.stdout.is_empty()
            {
                return Ok((
                    "clipboard.png".to_string(),
                    "image/png".to_string(),
                    out.stdout,
                ));
            }
        }
        Err("当前环境剪贴板中未检测到图片".to_string())
    }
}

fn open_native_image_picker_blocking() -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        let script = "try\n\
            POSIX path of (choose file with prompt \"选择要附加的图片\" of type {\"public.png\", \"public.jpeg\", \"public.webp\", \"com.compuserve.gif\"})\n\
            on error number -128\n\
            return \"\"\n\
            end try";
        let output = std::process::Command::new("osascript")
            .args(["-e", script])
            .output()
            .map_err(|e| format!("打开 macOS 文件选择器失败: {e}"))?;
        let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if selected.is_empty() {
            Ok(None)
        } else {
            Ok(Some(std::path::PathBuf::from(selected)))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(output) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--title=选择图片",
                "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.gif",
            ])
            .output()
            && output.status.success()
        {
            let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !selected.is_empty() {
                return Ok(Some(std::path::PathBuf::from(selected)));
            }
        }
        Ok(None)
    }
}
