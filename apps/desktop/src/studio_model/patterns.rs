//! Desktop workflow palette starter nodes, reusable pattern builders, and UI copy helpers.

use super::{
    LAYER_GAP_X, StudioNodeSpec, dedup_strings, find_free_pos, node_exists, snap_grid,
    valid_node_kind,
};
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub fn node_kind_label_zh(kind: &str) -> &'static str {
    match kind {
        "agent" => "智能体实现",
        "command" => "命令验证",
        "mobile" => "移动端验收",
        "gate" => "审批门禁",
        _ => "节点",
    }
}

pub fn split_commands_text(text: &str) -> Vec<String> {
    text.split(['\n', ';'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub fn make_starter_node(id: &str, kind: &str) -> StudioNodeSpec {
    let (title, timeout, auto_retry, mobile) = match kind {
        "agent" => ("智能体节点", 2700, 0, None),
        "mobile" => (
            "移动端验收",
            2400,
            1,
            Some(json!({ "platform": "ios", "steps": [] })),
        ),
        "gate" => ("人工审批门禁", 3600, 0, None),
        _ => ("命令验证", 900, 1, None),
    };
    StudioNodeSpec {
        id: id.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        goal: if kind == "gate" {
            Some("请确认前置成果满足放行标准后继续下游".into())
        } else if kind == "agent" {
            Some("{{goal}}".into())
        } else {
            None
        },
        timeout_sec: Some(timeout),
        auto_retry: Some(auto_retry),
        mobile,
        origin: Some("user".into()),
        ..Default::default()
    }
}

pub fn unique_node_id(nodes: &[StudioNodeSpec], kind: &str) -> String {
    let base = match kind {
        "agent" => "agent",
        "mobile" => "mobile",
        "gate" => "approval",
        _ => "cmd",
    };
    let existing: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    if !existing.contains(base) {
        return base.to_string();
    }
    for i in 2..1000 {
        let cand = format!("{}_{}", base, i);
        if !existing.contains(cand.as_str()) {
            return cand;
        }
    }
    format!("{}_{}", base, nodes.len() + 1)
}

pub fn add_palette_node(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    kind: &str,
    anchor_ids: &[String],
    at_xy: (f64, f64),
) -> Result<String, String> {
    if nodes.len() >= 64 {
        return Err("单个工作流最多 64 个节点".into());
    }
    let kind = if valid_node_kind(kind) {
        kind
    } else {
        "command"
    };
    let id = unique_node_id(nodes, kind);
    let mut n = make_starter_node(&id, kind);
    let anchors: Vec<String> = dedup_strings(anchor_ids)
        .into_iter()
        .filter(|a| node_exists(nodes, a) && a != &id)
        .collect();
    n.depends_on = anchors;
    let free = find_free_pos(positions, at_xy);
    nodes.push(n);
    positions.insert(id.clone(), (snap_grid(free.0), snap_grid(free.1)));
    Ok(id)
}

pub fn remove_node_preview_text(nodes: &[StudioNodeSpec], remove_id: &str) -> String {
    let Some(target) = nodes.iter().find(|n| n.id == remove_id) else {
        return "目标节点已不在当前画布中。".into();
    };
    let ups: Vec<String> = target
        .depends_on
        .iter()
        .filter(|u| node_exists(nodes, u) && u.as_str() != remove_id)
        .cloned()
        .collect();
    let mut lines = vec![format!("• 从画布移除「{}」（{}）", target.title, target.id)];
    if target.is_locked_flag() {
        lines.push("• 注意：该节点为 locked 关键锚点，本次将强制移除。".to_string());
    }
    let mut affected = 0;
    for n in nodes {
        if n.id == remove_id || !n.depends_on.iter().any(|d| d == remove_id) {
            continue;
        }
        affected += 1;
        let mut nd: Vec<String> = Vec::new();
        for d in &n.depends_on {
            if d == remove_id {
                for u in &ups {
                    if !nd.contains(u) && u != &n.id {
                        nd.push(u.clone());
                    }
                }
            } else if !nd.contains(d) {
                nd.push(d.clone());
            }
        }
        let dep_txt = if nd.is_empty() {
            "无（转为并行起点）".to_string()
        } else {
            nd.join("、")
        };
        lines.push(format!("• {} 的新依赖将变为：{}", n.title, dep_txt));
    }
    if affected == 0 {
        lines.push("• 当前没有其他节点依赖它，移除不影响其它节点接线。".to_string());
    }
    lines.push("• 画布操作：确认后先在本地画布移除，点击「保存并运行 / 仅保存图」（实例模式）或「发布版本」（模板模式）后生效。".into());
    lines.join("\n")
}

pub fn insert_pattern(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    pattern_id: &str,
    anchor_ids: &[String],
) -> Result<Vec<String>, String> {
    if nodes.len() + 5 > 64 {
        return Err("插入该积木会超过单图 64 节点上限".into());
    }
    let anchors: Vec<String> = dedup_strings(anchor_ids)
        .into_iter()
        .filter(|a| node_exists(nodes, a))
        .collect();
    let anchor_pts: Vec<(f64, f64)> = anchors
        .iter()
        .filter_map(|a| positions.get(a).copied())
        .collect();
    let (base_x, base_y) = if anchor_pts.is_empty() {
        if positions.is_empty() {
            (48.0, 56.0)
        } else {
            let max_x = positions.values().map(|p| p.0).fold(0.0f64, f64::max);
            let min_y = positions
                .values()
                .map(|p| p.1)
                .fold(f64::INFINITY, f64::min);
            (max_x + LAYER_GAP_X, min_y.max(32.0))
        }
    } else {
        let mx = anchor_pts
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let avg_y = anchor_pts.iter().map(|p| p.1).sum::<f64>() / anchor_pts.len() as f64;
        (mx + LAYER_GAP_X, avg_y.max(32.0))
    };

    let mut added_ids: Vec<String> = Vec::new();
    let mut mk = |kind: &str,
                  title: &str,
                  goal: Option<&str>,
                  cmd: Option<&str>,
                  deps: Vec<String>,
                  optional: bool|
     -> String {
        let id = unique_node_id(nodes, kind);
        let mut n = make_starter_node(&id, kind);
        n.title = title.to_string();
        n.goal = goal.map(|s| s.to_string());
        n.command = cmd.map(|s| s.to_string());
        n.depends_on = dedup_strings(&deps);
        n.optional = if optional { Some(true) } else { None };
        nodes.push(n);
        added_ids.push(id.clone());
        id
    };

    match pattern_id {
        "repair" => {
            let a = mk(
                "agent",
                "复现与根因诊断",
                Some("复现并定位以下问题的真实根因，输出证据链：\n{{goal}}"),
                None,
                anchors,
                false,
            );
            let b = mk(
                "agent",
                "根因修复实现",
                Some("基于诊断结论做最小修复并补回归测试（背景：{{goal}}）"),
                None,
                vec![a],
                false,
            );
            let c = mk("command", "独立回归复验", None, None, vec![b], false);
            positions.insert(added_ids[0].clone(), (base_x, base_y));
            positions.insert(added_ids[1].clone(), (base_x + LAYER_GAP_X, base_y));
            positions.insert(added_ids[2].clone(), (base_x + 2.0 * LAYER_GAP_X, base_y));
            let _ = c;
        }
        "fanout" => {
            let a = mk(
                "command",
                "并行单测复验",
                None,
                None,
                anchors.clone(),
                false,
            );
            let b = mk(
                "agent",
                "并行代码审查",
                Some("只读审查本次改动的正确性、边界与并发安全（背景：{{goal}}）"),
                None,
                anchors,
                true,
            );
            let join_deps = vec![a.clone(), b.clone()];
            let c = mk("command", "汇合总验收", None, None, join_deps, false);
            positions.insert(a, (base_x, base_y - 60.0));
            positions.insert(b, (base_x, base_y + 110.0));
            positions.insert(c, (base_x + LAYER_GAP_X, base_y + 25.0));
        }
        "release" => {
            let a = mk(
                "agent",
                "交付摘要与变更说明",
                Some("汇总本次工作流改动、测试结果与风险点，生成可读的交付摘要（背景：{{goal}}）"),
                None,
                anchors,
                false,
            );
            let b = mk(
                "gate",
                "发布前人工确认",
                Some("请审阅上游交付摘要与验收证据，确认是否放行最终交付。"),
                None,
                vec![a],
                false,
            );
            let c = mk("command", "放行后最终复验", None, None, vec![b], false);
            positions.insert(added_ids[0].clone(), (base_x, base_y));
            positions.insert(added_ids[1].clone(), (base_x + LAYER_GAP_X, base_y));
            positions.insert(added_ids[2].clone(), (base_x + 2.0 * LAYER_GAP_X, base_y));
            let _ = c;
        }
        _ => return Err(format!("未知编排积木: {}", pattern_id)),
    }
    Ok(added_ids)
}

pub fn interpolate_preview(text: &str, goal: &str, cwd: &str, id: &str, title: &str) -> String {
    text.replace("{{goal}}", goal)
        .replace("{{task.goal}}", goal)
        .replace("{{task.cwd}}", cwd)
        .replace("{{node.id}}", id)
        .replace("{{node.title}}", title)
}
