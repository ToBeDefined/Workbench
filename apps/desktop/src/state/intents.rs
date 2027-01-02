use super::Store;
use crate::store_logic::{
    EnterAction, EscapeAction, ShellModalState, resolve_escape_action, resolve_mod_enter_action,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    Task,
    Mr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopIntent {
    // Shell shortcuts & chrome
    ToggleOmni,
    OpenOmni,
    CloseOmni,
    ToggleSidebar,
    HandleShellEscape,
    HandleShellModEnter,
    CloseThemeModal,

    // Detached windows
    SetDiffWindowOpen(bool),
    SetTermWindowOpen(bool),
    SetBoardWindowOpen(bool),
    SetStudioWindowOpen(bool),
    OpenStudioWindow,

    // Diff controls
    SetDiffShowAll { target: DiffTarget, show_all: bool },
    SetDiffLayout { target: DiffTarget, layout: String },
    SelectDiffFile { target: DiffTarget, index: usize },
    CloseDiffReview,

    // Filters, tabs & steer mode
    SetBoardFilter(String),
    SetCtxSubtab(String),
    SetCapsuleDriver(String),
    SetMrStateFilter(String),
    SelectMrProject(String),
    SetPoolSubtab(String),
    SetMobilePlatformFilter(String),
    RunMobileVerifyForPlatform(String),
    SetSteerMode(String),
    SetPlanReviseOpen(bool),

    // Launch / composer modal controls
    SetLaunchMode(String),
    ToggleLaunchPlanMode,
    ToggleComposerAdvanced,
    SetLaunchIso(String),
    SetLaunchAuto(String),
    SetLaunchDriver(String),
    ToggleLaunchMobile,
    SetLaunchMobilePlatform(String),

    // Omni modal controls
    SetOmniMode(String),
    ToggleOmniWarroom,

    // Draft MR/PR modal controls
    CloseMrDraft,
    SetMrDraftProvider(String),
    ToggleMrDraftDoCommit,
    ToggleMrDraftDoPush,

    // Workflow node modal controls
    CloseWfNodeModal,
    SetWfNodeKind(String),
    ToggleWfNodeResetRerun,

    // Mobile screenshot zoom modal
    OpenShotZoom { from_all: bool },
    CloseShotZoom,

    // Settings & security modal controls
    ToggleRemoteInsecure,
    SetMintPreset(String),
    CloseStepUp,
    SetPolicyRuleScope(String),
}

impl Store {
    pub fn shell_modal_state(&self) -> ShellModalState {
        ShellModalState {
            cancel_modal_open: self.gates.cancel_modal_open.get(),
            shortcuts_modal_open: self.conn.shortcuts_modal_open.get(),
            theme_modal_open: self.conn.theme_modal_open.get(),
            omni_open: self.omni.omni_open.get(),
            composer_open: self.launch.composer_open.get(),
            step_up_open: self.settings.step_up_open.get(),
            mr_draft_open: self.mr.mr_draft_open.get(),
            shot_zoom_open: self.mobile.shot_zoom_open.get(),
            wf_node_modal_open: self.wf.wf_node_modal_open.get(),
            wf_remove_open: self.wf.wf_remove_open.get(),
            rewind_modal_open: self.gates.rewind_modal_open.get(),
            fork_modal_open: self.gates.fork_modal_open.get(),
            diff_discard_open: !self.diff.diff_discard_target.get().is_empty(),
            workflow_studio_active: self.nav.active_tab.get() == "workflow_studio",
            studio_blocking_modal: self.studio_has_blocking_modal_in_window("main"),
        }
    }

    pub fn dispatch(&self, intent: DesktopIntent) {
        match intent {
            // Shell shortcuts & chrome
            DesktopIntent::ToggleOmni
            | DesktopIntent::OpenOmni
            | DesktopIntent::CloseOmni
            | DesktopIntent::ToggleSidebar
            | DesktopIntent::HandleShellEscape
            | DesktopIntent::HandleShellModEnter
            | DesktopIntent::CloseThemeModal
            | DesktopIntent::SetDiffWindowOpen(_)
            | DesktopIntent::SetTermWindowOpen(_)
            | DesktopIntent::SetBoardWindowOpen(_)
            | DesktopIntent::SetStudioWindowOpen(_)
            | DesktopIntent::OpenStudioWindow => self.apply_shell_intent(intent),

            // Diff controls
            DesktopIntent::SetDiffShowAll { .. }
            | DesktopIntent::SetDiffLayout { .. }
            | DesktopIntent::SelectDiffFile { .. }
            | DesktopIntent::CloseDiffReview => self.apply_diff_intent(intent),

            // Filters & subtabs
            DesktopIntent::SetBoardFilter(_)
            | DesktopIntent::SetCtxSubtab(_)
            | DesktopIntent::SetCapsuleDriver(_)
            | DesktopIntent::SetMrStateFilter(_)
            | DesktopIntent::SelectMrProject(_)
            | DesktopIntent::SetPoolSubtab(_)
            | DesktopIntent::SetMobilePlatformFilter(_)
            | DesktopIntent::RunMobileVerifyForPlatform(_)
            | DesktopIntent::SetSteerMode(_)
            | DesktopIntent::SetPlanReviseOpen(_) => self.apply_filter_intent(intent),

            // Modals (composer, omni, mr draft, workflow node, shot zoom)
            DesktopIntent::SetLaunchMode(_)
            | DesktopIntent::ToggleLaunchPlanMode
            | DesktopIntent::ToggleComposerAdvanced
            | DesktopIntent::SetLaunchIso(_)
            | DesktopIntent::SetLaunchAuto(_)
            | DesktopIntent::SetLaunchDriver(_)
            | DesktopIntent::ToggleLaunchMobile
            | DesktopIntent::SetLaunchMobilePlatform(_)
            | DesktopIntent::SetOmniMode(_)
            | DesktopIntent::ToggleOmniWarroom
            | DesktopIntent::CloseMrDraft
            | DesktopIntent::SetMrDraftProvider(_)
            | DesktopIntent::ToggleMrDraftDoCommit
            | DesktopIntent::ToggleMrDraftDoPush
            | DesktopIntent::CloseWfNodeModal
            | DesktopIntent::SetWfNodeKind(_)
            | DesktopIntent::ToggleWfNodeResetRerun
            | DesktopIntent::OpenShotZoom { .. }
            | DesktopIntent::CloseShotZoom => self.apply_modal_intent(intent),

            // Settings & security
            DesktopIntent::ToggleRemoteInsecure
            | DesktopIntent::SetMintPreset(_)
            | DesktopIntent::CloseStepUp
            | DesktopIntent::SetPolicyRuleScope(_) => self.apply_settings_intent(intent),
        }
    }

    fn apply_shell_intent(&self, intent: DesktopIntent) {
        match intent {
            DesktopIntent::ToggleOmni => {
                if self.omni.omni_open.get() {
                    self.close_omni_palette();
                } else {
                    self.open_omni_palette();
                }
            }
            DesktopIntent::OpenOmni => {
                self.omni.omni_goal.set(String::new());
                self.open_omni_palette();
            }
            DesktopIntent::CloseOmni => {
                self.close_omni_palette();
            }
            DesktopIntent::ToggleSidebar => {
                let open = !self.nav.sidebar_open.get();
                self.nav.sidebar_open.set(open);
            }
            DesktopIntent::HandleShellEscape => {
                match resolve_escape_action(self.shell_modal_state()) {
                    EscapeAction::DismissCancelModal => self.dismiss_cancel_modal(),
                    EscapeAction::CloseShortcutsModal => self.close_shortcuts_modal(),
                    EscapeAction::CloseThemeModal => self.conn.theme_modal_open.set(false),
                    EscapeAction::CloseOmni => {
                        if self.omni.omni_dispatch_mode.get() {
                            self.exit_omni_dispatch_mode();
                        } else {
                            self.close_omni_palette();
                        }
                    }
                    EscapeAction::CloseComposer => self.close_composer(),
                    EscapeAction::CloseStepUp => self.settings.step_up_open.set(false),
                    EscapeAction::CloseMrDraft => self.close_draft_pr_modal(),
                    EscapeAction::CloseShotZoom => self.mobile.shot_zoom_open.set(false),
                    EscapeAction::CloseWfNodeModal => self.wf.wf_node_modal_open.set(false),
                    EscapeAction::CancelWfRemove => self.cancel_wf_remove(),
                    EscapeAction::CancelRewind => self.cancel_rewind(),
                    EscapeAction::CancelFork => self.cancel_fork(),
                    EscapeAction::CancelDiscardDiffFile => self.cancel_discard_diff_file(),
                    EscapeAction::WorkflowStudio => {
                        self.studio_escape_action_in_window("main");
                    }
                    EscapeAction::None => {}
                }
            }
            DesktopIntent::HandleShellModEnter => {
                let action = resolve_mod_enter_action(
                    self.omni.omni_open.get() && self.omni.omni_dispatch_mode.get(),
                    self.launch.composer_open.get(),
                    &self.nav.active_tab.get(),
                    !self.nav.selected_id.get().is_empty(),
                );
                match action {
                    EnterAction::OmniLaunch => self.launch_omni(),
                    EnterAction::ComposerLaunch => self.launch_from_composer(),
                    EnterAction::SteerSubmit => {
                        let other_modal_open = self.shell_modal_state().has_blocking_modal();
                        if !other_modal_open && !self.mission.steer_text.get().trim().is_empty() {
                            self.submit_steer();
                        }
                    }
                    EnterAction::None => {}
                }
            }
            DesktopIntent::CloseThemeModal => {
                self.conn.theme_modal_open.set(false);
            }
            DesktopIntent::SetDiffWindowOpen(open) => {
                self.windows.diff_window_open.set(open);
            }
            DesktopIntent::SetTermWindowOpen(open) => {
                self.windows.term_window_open.set(open);
            }
            DesktopIntent::SetBoardWindowOpen(open) => {
                self.windows.board_window_open.set(open);
            }
            DesktopIntent::SetStudioWindowOpen(open) => {
                self.wf_studio.window_open.set(open);
            }
            DesktopIntent::OpenStudioWindow => {
                self.set_tab("workflow_studio");
                self.wf_studio.window_open.set(true);
            }
            _ => {}
        }
    }

    fn apply_diff_intent(&self, intent: DesktopIntent) {
        match intent {
            DesktopIntent::SetDiffShowAll { target, show_all } => match target {
                DiffTarget::Task => self.set_diff_all_files(show_all),
                DiffTarget::Mr => self.mr.mr_all_files.set(show_all),
            },
            DesktopIntent::SetDiffLayout { target, layout } => match target {
                DiffTarget::Task => self.diff.diff_layout.set(layout),
                DiffTarget::Mr => self.mr.mr_diff_layout.set(layout),
            },
            DesktopIntent::SelectDiffFile { target, index } => match target {
                DiffTarget::Task => self.select_diff_file(index),
                DiffTarget::Mr => {
                    self.mr.mr_all_files.set(false);
                    self.mr.mr_diff_sel.set(index);
                }
            },
            DesktopIntent::CloseDiffReview => {
                self.diff.diff_review_open.set(false);
                self.diff.diff_review_confirm_clear.set(false);
            }
            _ => {}
        }
    }

    fn apply_filter_intent(&self, intent: DesktopIntent) {
        match intent {
            DesktopIntent::SetBoardFilter(filter) => {
                self.nav.board_filter.set(filter);
            }
            DesktopIntent::SetCtxSubtab(subtab) => {
                let is_dag = subtab == "dag";
                let is_rules = subtab == "rules";
                self.capsule.ctx_subtab.set(subtab);
                if is_dag {
                    self.refresh_workflow_graph();
                } else if is_rules {
                    self.load_task_instructions();
                }
            }
            DesktopIntent::SetCapsuleDriver(driver) => {
                self.capsule.capsule_driver.set(driver);
            }
            DesktopIntent::SetMrStateFilter(state_filter) => {
                self.mr.mr_state_filter.set(state_filter);
                if self.mr.mr_provider.get() == "github"
                    || !self.mr.mr_project_id.get().trim().is_empty()
                {
                    self.refresh_mr_view();
                }
            }
            DesktopIntent::SelectMrProject(project_id) => {
                self.mr.mr_project_id.set(project_id);
                self.load_gitlab_mrs();
            }
            DesktopIntent::SetPoolSubtab(subtab) => {
                self.pool.pool_subtab.set(subtab);
            }
            DesktopIntent::SetMobilePlatformFilter(platform) => {
                self.mobile.mobile_platform_filter.set(platform);
            }
            DesktopIntent::RunMobileVerifyForPlatform(platform) => {
                self.mobile.mobile_platform_filter.set(platform);
                self.run_mobile_for_task();
            }
            DesktopIntent::SetSteerMode(mode) => {
                self.mission.steer_mode.set(mode);
            }
            DesktopIntent::SetPlanReviseOpen(open) => {
                self.set_plan_revise_open(open);
            }
            _ => {}
        }
    }

    fn apply_modal_intent(&self, intent: DesktopIntent) {
        match intent {
            DesktopIntent::SetLaunchMode(mode) => {
                self.launch.launch_mode.set(mode);
            }
            DesktopIntent::ToggleLaunchPlanMode => {
                self.toggle_launch_plan_mode();
            }
            DesktopIntent::ToggleComposerAdvanced => {
                let cur = self.launch.composer_advanced_open.get();
                self.launch.composer_advanced_open.set(!cur);
            }
            DesktopIntent::SetLaunchIso(iso) => {
                self.launch.launch_iso.set(iso);
            }
            DesktopIntent::SetLaunchAuto(auto) => {
                self.launch.launch_auto.set(auto);
            }
            DesktopIntent::SetLaunchDriver(driver) => {
                self.select_composer_driver(driver);
            }
            DesktopIntent::ToggleLaunchMobile => {
                let cur = self.launch.launch_mobile_on.get();
                self.launch.launch_mobile_on.set(!cur);
            }
            DesktopIntent::SetLaunchMobilePlatform(platform) => {
                self.launch.launch_mobile_plat.set(platform);
            }
            DesktopIntent::SetOmniMode(mode) => {
                self.omni.omni_mode.set(mode);
            }
            DesktopIntent::ToggleOmniWarroom => {
                let cur = self.omni.omni_warroom.get();
                self.omni.omni_warroom.set(!cur);
            }
            DesktopIntent::CloseMrDraft => {
                self.close_draft_pr_modal();
            }
            DesktopIntent::SetMrDraftProvider(provider) => {
                self.mr.mr_draft_provider.set(provider);
            }
            DesktopIntent::ToggleMrDraftDoCommit => {
                let cur = self.mr.mr_draft_do_commit.get();
                self.mr.mr_draft_do_commit.set(!cur);
            }
            DesktopIntent::ToggleMrDraftDoPush => {
                let cur = self.mr.mr_draft_do_push.get();
                self.mr.mr_draft_do_push.set(!cur);
            }
            DesktopIntent::CloseWfNodeModal => {
                self.wf.wf_node_modal_open.set(false);
            }
            DesktopIntent::SetWfNodeKind(kind) => {
                self.wf.wf_node_kind.set(kind);
            }
            DesktopIntent::ToggleWfNodeResetRerun => {
                let cur = self.wf.wf_node_reset_rerun.get();
                self.wf.wf_node_reset_rerun.set(!cur);
            }
            DesktopIntent::OpenShotZoom { from_all } => {
                let uri = if from_all {
                    self.mobile.mobile_all_shot_uri.get()
                } else {
                    self.mobile.mobile_shot_uri.get()
                };
                if !uri.is_empty() {
                    self.mobile.mobile_sel_from_all.set(from_all);
                    self.mobile.shot_zoom_open.set(true);
                }
            }
            DesktopIntent::CloseShotZoom => {
                self.mobile.shot_zoom_open.set(false);
            }
            _ => {}
        }
    }

    fn apply_settings_intent(&self, intent: DesktopIntent) {
        match intent {
            DesktopIntent::ToggleRemoteInsecure => {
                let cur = self.settings.remote_insecure.get();
                self.settings.remote_insecure.set(!cur);
            }
            DesktopIntent::SetMintPreset(preset) => {
                self.settings.mint_preset.set(preset);
            }
            DesktopIntent::CloseStepUp => {
                self.settings.step_up_open.set(false);
            }
            DesktopIntent::SetPolicyRuleScope(scope) => {
                self.settings.policy_rule_scope.set(scope);
            }
            _ => {}
        }
    }
}
