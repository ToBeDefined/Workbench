use crate::types::TaskSummary;

pub use workstation_desktop_core::store_logic::{
    ConnectionEvent, EnterAction, EscapeAction, LiveUsageUpdate, PIPELINE_STAGE_LABELS,
    PushBatchOutcome, PushNotificationEvent, STREAM_THOUGHT_MAX_BYTES, ShellModalState,
    SidebarMissionSortKey, StageState, append_bounded_thought, mission_pipeline,
    mission_pipeline_with_plan, mission_status_rank, reduce_push_batch,
    resolve_detail_tab_shortcut, resolve_escape_action, resolve_mod_enter_action,
    sort_missions_for_sidebar,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PaletteSection {
    Actions,
    Views,
    Tasks,
    TranscriptMatches,
}

impl PaletteSection {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Actions => "快捷操作",
            Self::Views => "视图切换",
            Self::Tasks => "任务",
            Self::TranscriptMatches => "对话与事件记录",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    QuickDispatch(String),
    NewTaskComposer,
    ToggleSidebar,
    FocusSidebarSearch,
    OpenThemePicker,
    OpenShortcuts,
    SwitchView(String),
    SelectTask(String),
    JumpToEvent { task_id: String, seq: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub section: PaletteSection,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<&'static str>,
    pub badge: Option<String>,
    pub action: PaletteAction,
}

fn score_text_match(
    query_lower: &str,
    primary: &str,
    secondary: &str,
    keywords: &str,
) -> Option<u32> {
    if query_lower.is_empty() {
        return Some(100);
    }
    let p = primary.to_lowercase();
    let s = secondary.to_lowercase();
    let k = keywords.to_lowercase();
    if p == query_lower {
        return Some(0);
    }
    if p.starts_with(query_lower) {
        return Some(10);
    }
    if p.contains(query_lower) {
        return Some(25);
    }
    if s.contains(query_lower) {
        return Some(45);
    }
    if k.contains(query_lower) {
        return Some(60);
    }
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.len() > 1 {
        let combined = format!("{p} {s} {k}");
        if tokens.iter().all(|tok| combined.contains(tok)) {
            return Some(70);
        }
    }
    None
}

pub fn clamp_palette_selection(selected: usize, len: usize) -> usize {
    if len == 0 { 0 } else { selected.min(len - 1) }
}

pub fn step_palette_selection(selected: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = selected.min(len - 1) as isize;
    let next = (cur + delta).rem_euclid(len as isize);
    next as usize
}

/// Builds ranked and grouped command palette items across Actions, Views, Tasks,
/// and remote FTS5 Transcript Matches.
pub fn build_palette_items(
    raw_query: &str,
    missions: &[TaskSummary],
    remote_tasks: &[crate::types::TaskSearchTaskHit],
    remote_events: &[crate::types::TaskSearchEventHit],
) -> Vec<PaletteItem> {
    let q = raw_query.trim();
    let q_lower = q.to_lowercase();
    let mut out = Vec::new();

    // 1. Actions
    struct StaticCmd {
        id: &'static str,
        title: &'static str,
        subtitle: &'static str,
        keywords: &'static str,
        shortcut: Option<&'static str>,
        action: PaletteAction,
    }
    let static_actions = [
        StaticCmd {
            id: "act-quick-dispatch",
            title: "快速派发任务",
            subtitle: "在当前弹窗中用一句话派发 Super-agent 任务",
            keywords: "quick dispatch launch task run omni 派发 快速 新建",
            shortcut: Some("⌘K"),
            action: PaletteAction::QuickDispatch(q.to_string()),
        },
        StaticCmd {
            id: "act-new-task",
            title: "新建任务（完整配置）",
            subtitle: "打开完整新建任务弹窗（工作区隔离、验收命令、驱动等）",
            keywords: "new task composer create 完整 新建 任务",
            shortcut: Some("⌘N"),
            action: PaletteAction::NewTaskComposer,
        },
        StaticCmd {
            id: "act-toggle-sidebar",
            title: "折叠 / 展开侧栏",
            subtitle: "切换左侧任务导航栏显示状态",
            keywords: "sidebar toggle nav 侧栏 导航",
            shortcut: Some("⌘B"),
            action: PaletteAction::ToggleSidebar,
        },
        StaticCmd {
            id: "act-focus-sidebar-search",
            title: "聚焦侧栏任务搜索",
            subtitle: "展开侧栏并将焦点移至任务搜索框",
            keywords: "search filter sidebar find 搜索 侧栏 筛选",
            shortcut: Some("⌘⇧F"),
            action: PaletteAction::FocusSidebarSearch,
        },
        StaticCmd {
            id: "act-theme",
            title: "切换主题色板",
            subtitle: "打开 7 套暗色与亮色主题选择器",
            keywords: "theme appearance color palette 主题 外观 配色",
            shortcut: None,
            action: PaletteAction::OpenThemePicker,
        },
        StaticCmd {
            id: "act-shortcuts",
            title: "查看键盘快捷键",
            subtitle: "打开全局与任务工作台快捷键速查表",
            keywords: "shortcuts keymap help cheatsheet 快捷键 帮助 ?",
            shortcut: Some("?"),
            action: PaletteAction::OpenShortcuts,
        },
    ];

    let mut matched_actions: Vec<(u32, PaletteItem)> = Vec::new();
    for cmd in static_actions {
        if let Some(score) = score_text_match(&q_lower, cmd.title, cmd.subtitle, cmd.keywords) {
            matched_actions.push((
                score,
                PaletteItem {
                    id: cmd.id.to_string(),
                    section: PaletteSection::Actions,
                    title: cmd.title.to_string(),
                    subtitle: cmd.subtitle.to_string(),
                    shortcut: cmd.shortcut,
                    badge: Some("操作".to_string()),
                    action: cmd.action,
                },
            ));
        }
    }
    matched_actions.sort_by_key(|(score, _)| *score);
    out.extend(matched_actions.into_iter().map(|(_, item)| item));

    // 2. Views
    let static_views = [
        (
            "view-task",
            "任务工作台",
            "当前任务会话、Diff、验证、上下文与终端",
            "task workspace session diff 任务 工作台",
            None,
            "task",
        ),
        (
            "view-board",
            "任务看板",
            "按状态总览全部任务与待审批门禁",
            "board kanban overview 看板 总览",
            None,
            "board",
        ),
        (
            "view-studio",
            "工作流编排",
            "可视化编辑与发布多节点 DAG 工作流模板",
            "workflow studio dag template 工作流 编排",
            None,
            "workflow_studio",
        ),
        (
            "view-pool",
            "资源与设备",
            "并行目录池槽位、租约与移动模拟器设备",
            "pool device mobile simulator 资源 设备 池",
            None,
            "pool",
        ),
        (
            "view-mr",
            "GitLab MR",
            "浏览与审查项目 Merge Requests",
            "mr merge request gitlab 审查",
            None,
            "mr",
        ),
        (
            "view-code",
            "代码浏览",
            "在工作区内浏览与查看源码文件",
            "code browser files editor 代码 文件",
            None,
            "code",
        ),
        (
            "view-settings",
            "连接与设置",
            "本地 UDS / 远程 WSS、主题、策略规则与诊断",
            "settings preferences config connection 设置 连接",
            Some("⌘,"),
            "settings",
        ),
    ];
    let mut matched_views: Vec<(u32, PaletteItem)> = Vec::new();
    for (id, title, subtitle, keywords, shortcut, tab_id) in static_views {
        if let Some(score) = score_text_match(&q_lower, title, subtitle, keywords) {
            matched_views.push((
                score,
                PaletteItem {
                    id: id.to_string(),
                    section: PaletteSection::Views,
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    shortcut,
                    badge: Some("视图".to_string()),
                    action: PaletteAction::SwitchView(tab_id.to_string()),
                },
            ));
        }
    }
    matched_views.sort_by_key(|(score, _)| *score);
    out.extend(matched_views.into_iter().map(|(_, item)| item));

    // 3. Tasks (local instant matches + deduped remote task hits)
    let mut seen_task_ids = std::collections::HashSet::new();
    let mut matched_tasks: Vec<(u32, i64, PaletteItem)> = Vec::new();
    for m in missions {
        if let Some(score) = score_text_match(&q_lower, &m.title, &m.objective, &m.cwd) {
            seen_task_ids.insert(m.id.clone());
            let sub = if !m.objective.is_empty() && m.objective != m.title {
                crate::timeline::truncate_chars(&m.objective, 80)
            } else {
                crate::timeline::truncate_chars(&m.cwd, 80)
            };
            matched_tasks.push((
                score,
                m.updated_at,
                PaletteItem {
                    id: format!("task-{}", m.id),
                    section: PaletteSection::Tasks,
                    title: if m.title.is_empty() {
                        m.id.clone()
                    } else {
                        m.title.clone()
                    },
                    subtitle: sub,
                    shortcut: None,
                    badge: Some(crate::types::status_label_zh(&m.status).to_string()),
                    action: PaletteAction::SelectTask(m.id.clone()),
                },
            ));
        }
    }
    for rt in remote_tasks {
        if seen_task_ids.insert(rt.task_id.clone()) {
            matched_tasks.push((
                80,
                rt.updated_at,
                PaletteItem {
                    id: format!("task-{}", rt.task_id),
                    section: PaletteSection::Tasks,
                    title: if rt.title.is_empty() {
                        rt.task_id.clone()
                    } else {
                        rt.title.clone()
                    },
                    subtitle: crate::timeline::truncate_chars(&rt.snippet, 80),
                    shortcut: None,
                    badge: Some(crate::types::status_label_zh(&rt.status).to_string()),
                    action: PaletteAction::SelectTask(rt.task_id.clone()),
                },
            ));
        }
    }
    matched_tasks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    let task_limit = if q.is_empty() { 6 } else { 10 };
    out.extend(
        matched_tasks
            .into_iter()
            .take(task_limit)
            .map(|(_, _, item)| item),
    );

    // 4. Transcript Matches (remote FTS5 event hits)
    if !q.is_empty() {
        for ev in remote_events.iter().take(12) {
            let title = if !ev.task_title.is_empty() {
                ev.task_title.clone()
            } else {
                ev.task_id.clone()
            };
            out.push(PaletteItem {
                id: format!("ev-{}-{}", ev.task_id, ev.seq),
                section: PaletteSection::TranscriptMatches,
                title,
                subtitle: crate::timeline::truncate_chars(&ev.snippet, 120),
                shortcut: None,
                badge: Some(format!("{} #{}", ev.kind, ev.seq)),
                action: PaletteAction::JumpToEvent {
                    task_id: ev.task_id.clone(),
                    seq: ev.seq,
                },
            });
        }
    }

    // Always provide a quick-dispatch fallback when a non-empty query has no quick-dispatch action yet.
    if !q.is_empty() && !out.iter().any(|it| it.id == "act-quick-dispatch") {
        out.push(PaletteItem {
            id: "act-quick-dispatch-fallback".to_string(),
            section: PaletteSection::Actions,
            title: format!(
                "快速派发任务：「{}」",
                crate::timeline::truncate_chars(q, 48)
            ),
            subtitle: "切换到快速派发模式并预填当前输入作为任务目标".to_string(),
            shortcut: Some("↵"),
            badge: Some("派发".to_string()),
            action: PaletteAction::QuickDispatch(q.to_string()),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_selection_clamps_and_steps_with_wraparound() {
        assert_eq!(clamp_palette_selection(5, 0), 0);
        assert_eq!(clamp_palette_selection(5, 3), 2);
        assert_eq!(clamp_palette_selection(1, 3), 1);

        assert_eq!(step_palette_selection(0, 1, 0), 0);
        assert_eq!(step_palette_selection(0, 1, 3), 1);
        assert_eq!(step_palette_selection(2, 1, 3), 0);
        assert_eq!(step_palette_selection(0, -1, 3), 2);
        assert_eq!(step_palette_selection(2, -1, 3), 1);
    }

    #[test]
    fn build_palette_items_groups_ranks_dedupes_and_provides_quick_dispatch() {
        use crate::types::{TaskSearchEventHit, TaskSearchTaskHit};
        let missions = vec![
            TaskSummary {
                id: "t_local".to_string(),
                title: "Fix OAuth callback".to_string(),
                objective: "Repair token refresh".to_string(),
                status: "running".to_string(),
                updated_at: 200,
                ..Default::default()
            },
            TaskSummary {
                id: "t_other".to_string(),
                title: "Update README".to_string(),
                objective: "Docs cleanup".to_string(),
                status: "done".to_string(),
                updated_at: 100,
                ..Default::default()
            },
        ];
        let remote_tasks = vec![
            TaskSearchTaskHit {
                task_id: "t_local".to_string(),
                title: "Fix OAuth callback".to_string(),
                status: "running".to_string(),
                updated_at: 200,
                snippet: "duplicate should be deduped".to_string(),
                ..Default::default()
            },
            TaskSearchTaskHit {
                task_id: "t_remote".to_string(),
                title: "Archived OAuth audit".to_string(),
                status: "done".to_string(),
                updated_at: 150,
                snippet: "OAuth audit trail".to_string(),
                ..Default::default()
            },
        ];
        let remote_events = vec![TaskSearchEventHit {
            task_id: "t_local".to_string(),
            task_title: "Fix OAuth callback".to_string(),
            seq: 42,
            kind: "agent_message".to_string(),
            ts: 1700,
            snippet: "OAuth callback returned 401".to_string(),
            ..Default::default()
        }];

        // Empty query returns actions, views, and tasks, but no remote transcript matches.
        let empty = build_palette_items("", &missions, &remote_tasks, &remote_events);
        assert!(empty.iter().any(|it| it.section == PaletteSection::Actions));
        assert!(empty.iter().any(|it| it.section == PaletteSection::Views));
        assert!(empty.iter().any(|it| it.section == PaletteSection::Tasks));
        assert!(
            !empty
                .iter()
                .any(|it| it.section == PaletteSection::TranscriptMatches)
        );

        // Query "oauth" returns deduped tasks, transcript match, and quick-dispatch fallback.
        let items = build_palette_items("oauth", &missions, &remote_tasks, &remote_events);
        let task_ids: Vec<&str> = items
            .iter()
            .filter_map(|it| match &it.action {
                PaletteAction::SelectTask(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(task_ids, vec!["t_local", "t_remote"]);
        assert!(items.iter().any(|it| {
            it.section == PaletteSection::TranscriptMatches
                && it.action
                    == PaletteAction::JumpToEvent {
                        task_id: "t_local".to_string(),
                        seq: 42,
                    }
        }));
        assert!(
            items
                .iter()
                .any(|it| { it.action == PaletteAction::QuickDispatch("oauth".to_string()) })
        );
    }

    #[test]
    fn registered_shell_and_palette_keystrokes_parse_without_panicking() {
        for combo in [
            "mod+k",
            "mod+n",
            "mod+b",
            "mod+,",
            "mod+shift+f",
            "mod+/",
            "shift+/",
            "mod+enter",
            "escape",
            "1",
            "2",
            "3",
            "4",
            "5",
            "up",
            "down",
            "enter",
        ] {
            assert!(
                nsh_core::keymap::Keystroke::parse_with(combo, true).is_ok(),
                "shortcut '{combo}' must be a valid nsh-core keystroke"
            );
        }
    }
}
