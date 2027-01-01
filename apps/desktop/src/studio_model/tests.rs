use super::layout::rects_overlap;
use super::*;
use serde_json::{Value, json};
use std::collections::HashMap;

fn n(id: &str, kind: &str, deps: &[&str]) -> StudioNodeSpec {
    let mut s = make_starter_node(id, kind);
    s.title = format!("节点{}", id);
    s.depends_on = deps.iter().map(|s| s.to_string()).collect();
    if kind == "command" {
        s.command = Some(format!("echo {}", id));
    }
    s
}

fn bare_cmd() -> StudioNodeSpec {
    StudioNodeSpec {
        id: "c".into(),
        title: "复验".into(),
        kind: "command".into(),
        ..Default::default()
    }
}

#[test]
fn connect_rejects_self_dup_and_cycle_allows_dag_branch() {
    let mut nodes = vec![
        n("a", "command", &[]),
        n("b", "command", &["a"]),
        n("c", "command", &["b"]),
    ];
    assert!(
        connect_nodes(&mut nodes, "c", "a").is_err(),
        "c->a cycle rejected"
    );
    assert!(
        connect_nodes(&mut nodes, "a", "a").is_err(),
        "self loop rejected"
    );
    assert!(
        connect_nodes(&mut nodes, "a", "b").is_err(),
        "duplicate edge rejected"
    );
    assert!(
        connect_nodes(&mut nodes, "a", "c").is_ok(),
        "transitive shortcut a->c is acyclic and allowed"
    );
    assert_eq!(nodes[2].depends_on, vec!["b".to_string(), "a".to_string()]);
    assert!(disconnect_nodes(&mut nodes, "a", "c"));
    assert!(
        !disconnect_nodes(&mut nodes, "a", "c"),
        "second remove no-op"
    );
}

#[test]
fn remove_bypass_and_manual_disconnect_preserved() {
    let mut nodes = vec![
        n("a", "command", &[]),
        n("b", "command", &["a"]),
        n("c", "command", &["b"]),
    ];
    let mut pos = HashMap::from([
        ("a".into(), (0.0, 0.0)),
        ("b".into(), (200.0, 0.0)),
        ("c".into(), (400.0, 0.0)),
    ]);
    let preview = remove_node_preview_text(&nodes, "b");
    assert!(
        preview.contains("c 的新依赖将变为：a"),
        "preview: {}",
        preview
    );
    remove_node_bypass(&mut nodes, &mut pos, "b", false).unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(
        nodes.iter().find(|x| x.id == "c").unwrap().depends_on,
        vec!["a".to_string()]
    );
    assert!(!pos.contains_key("b"));

    let mut locked = n("lk", "command", &[]);
    locked.locked = Some(true);
    let mut nl = vec![n("a", "command", &[]), locked];
    assert!(remove_node_bypass(&mut nl, &mut pos, "lk", false).is_err());
    assert!(remove_node_bypass(&mut nl, &mut pos, "lk", true).is_ok());
}

#[test]
fn rename_syncs_all_dependents_and_checks_collisions() {
    let mut nodes = vec![
        n("a", "command", &[]),
        n("b", "command", &["a"]),
        n("c", "command", &["a", "b"]),
    ];
    assert!(rename_node(&mut nodes, "a", "b").is_err());
    assert!(rename_node(&mut nodes, "a", "bad id").is_err());
    rename_node(&mut nodes, "a", "core").unwrap();
    assert_eq!(nodes[1].depends_on, vec!["core".to_string()]);
    assert_eq!(
        nodes[2].depends_on,
        vec!["core".to_string(), "b".to_string()]
    );
}

#[test]
fn auto_layout_layers_and_barycenter_reduces_crossings() {
    let nodes = vec![
        n("x", "command", &[]),
        n("y", "command", &[]),
        n("m1", "command", &["x", "y"]),
        n("m2", "command", &["y"]),
        n("z", "command", &["m1", "m2"]),
    ];
    let lay = auto_layout(&nodes);
    assert_eq!(lay.len(), 5);
    let x0 = lay["x"].0;
    let x1 = lay["m1"].0;
    let x2 = lay["z"].0;
    assert!(x0 < x1 && x1 < x2, "layers strictly left to right");
    assert_eq!(
        lay["m1"].1,
        lay["m2"].1 - ROW_GAP_Y,
        "same layer vertical spacing ROW_GAP_Y"
    );
}

#[test]
fn layout_positions_complete_and_drops_stale() {
    let nodes = vec![n("a", "command", &[]), n("b", "command", &["a"])];
    let v = json!({ "nodes": { "a": {"x": 333, "y": 444}, "dead": {"x": 1, "y": 2} }, "panX": 10, "panY": 20, "zoom": 0.8 });
    let pos = positions_from_layout(&nodes, &v);
    assert_eq!(pos["a"], (333.0, 444.0));
    assert!(!pos.contains_key("dead"));
    assert!(pos.contains_key("b"));
    let (px, py, z) = pan_zoom_from_layout(&v);
    assert_eq!((px, py, z), (10.0, 20.0, 0.8));
    let lv = layout_value(&pos, &nodes, px, py, z);
    assert_eq!(lv["nodes"]["a"]["x"], 333.0);
}

#[test]
fn patterns_insert_acyclic_and_wire_after_anchors() {
    let mut nodes = vec![n("impl", "agent", &[])];
    let mut pos = HashMap::from([("impl".into(), (40.0, 60.0))]);
    let added = insert_pattern(&mut nodes, &mut pos, "fanout", &["impl".into()]).unwrap();
    assert_eq!(added.len(), 3);
    let v = local_validate(
        &nodes,
        3,
        "/tmp",
        &["cargo test".into()],
        &[],
        false,
        "instance",
    );
    assert!(v.ok, "pattern graph must validate: {:?}", v.errors);
    let c = nodes
        .iter()
        .find(|x| x.id == *added.last().unwrap())
        .unwrap();
    assert_eq!(c.depends_on.len(), 2);
    assert!(pos[&c.id].0 > 40.0);
    assert!(insert_pattern(&mut nodes, &mut pos, "repair", &[]).is_ok());
    assert!(insert_pattern(&mut nodes, &mut pos, "release", &[]).is_ok());
}

#[test]
fn local_validate_matches_server_rule_shapes() {
    let bare = StudioNodeSpec {
        id: "c".into(),
        title: "复验".into(),
        kind: "command".into(),
        ..Default::default()
    };
    let v_tpl = local_validate(
        std::slice::from_ref(&bare),
        3,
        "/tmp",
        &[],
        &[],
        false,
        "template",
    );
    assert!(
        v_tpl.ok,
        "template missing command is hint not error: {:?}",
        v_tpl.errors
    );
    assert!(
        v_tpl
            .hints
            .iter()
            .any(|h| h.code == "command_inherits_verify")
    );
    assert!(
        v_tpl.warnings.is_empty(),
        "non-optional command node IS an independent verify anchor: {:?}",
        v_tpl.warnings
    );

    let v_inst = local_validate(&[bare], 3, "/tmp", &[], &[], false, "instance");
    assert!(
        !v_inst.ok
            && v_inst
                .errors
                .iter()
                .any(|e| e.code == "command_missing_command")
    );
    let v_inst_parent = local_validate(
        &[bare_cmd()],
        3,
        "/tmp",
        &["cargo test".into()],
        &[],
        false,
        "instance",
    );
    assert!(v_inst_parent.ok);

    let agent_only = vec![n("a", "agent", &[])];
    let v_ag = local_validate(
        &agent_only,
        3,
        "/tmp",
        &["cargo test".into()],
        &[],
        false,
        "instance",
    );
    assert!(
        v_ag.ok
            && v_ag
                .warnings
                .iter()
                .any(|w| w.code == "no_independent_verify")
    );
}

#[test]
fn local_validate_enforces_all_six_server_parity_rules() {
    // 1. invalid_title (>300 chars)
    let mut long_title = n("a", "command", &[]);
    long_title.title = "标".repeat(301);
    let v_title = local_validate(&[long_title], 3, "/tmp", &[], &[], false, "instance");
    assert!(!v_title.ok);
    assert!(v_title.errors.iter().any(|e| e.code == "invalid_title"));

    // 2. duplicate_dependency hint
    let dup_dep = vec![n("a", "command", &[]), n("b", "command", &["a", "a"])];
    let v_dup = local_validate(&dup_dep, 3, "/tmp", &[], &[], false, "instance");
    assert!(v_dup.ok);
    assert_eq!(v_dup.stats.edge_count, 1);
    assert!(
        v_dup
            .hints
            .iter()
            .any(|h| h.code == "duplicate_dependency" && h.node_id.as_deref() == Some("b"))
    );

    // 3. single-reported self_dependency (without dangling_dependency or cycle_dependency)
    let self_dep = vec![n("a", "command", &["a"])];
    let v_self = local_validate(&self_dep, 3, "/tmp", &[], &[], false, "instance");
    assert!(!v_self.ok);
    assert_eq!(
        v_self
            .errors
            .iter()
            .filter(|e| e.code == "self_dependency")
            .count(),
        1
    );
    assert!(
        !v_self
            .errors
            .iter()
            .any(|e| e.code == "dangling_dependency")
    );
    assert!(!v_self.errors.iter().any(|e| e.code == "cycle_dependency"));

    // 4. mobile_default_platform forwards parent_has_mobile
    let mut mob = n("m", "mobile", &[]);
    mob.mobile = None;
    mob.timeout_sec = None;
    let v_mob_no_parent = local_validate(
        std::slice::from_ref(&mob),
        3,
        "/tmp",
        &[],
        &[],
        false,
        "instance",
    );
    assert!(v_mob_no_parent.ok);
    assert!(
        v_mob_no_parent
            .hints
            .iter()
            .any(|h| h.code == "mobile_default_platform")
    );
    assert!(
        !v_mob_no_parent
            .hints
            .iter()
            .any(|h| h.code == "mobile_no_steps")
    );

    let v_mob_with_parent = local_validate(&[mob], 3, "/tmp", &[], &[], true, "instance");
    assert!(v_mob_with_parent.ok);
    assert!(
        !v_mob_with_parent
            .hints
            .iter()
            .any(|h| h.code == "mobile_default_platform")
    );

    // 5. a.id == b.id contention guard for duplicate node IDs
    let dup_ids = vec![n("same", "command", &[]), n("same", "command", &[])];
    let v_dup_ids = local_validate(&dup_ids, 3, "/tmp", &[], &[], false, "instance");
    assert!(!v_dup_ids.ok);
    assert!(
        v_dup_ids
            .errors
            .iter()
            .any(|e| e.code == "duplicate_node_id")
    );
    assert!(
        !v_dup_ids
            .warnings
            .iter()
            .any(|w| w.code == "parallel_cwd_contention")
    );

    // 6. unified 2700s default timeout for non-agent and agent nodes
    let mut cmd = n("c", "command", &[]);
    cmd.timeout_sec = None;
    let mut ag = n("a", "agent", &["c"]);
    ag.timeout_sec = None;
    let v_timeout = local_validate(&[cmd, ag], 3, "/tmp", &[], &[], false, "instance");
    assert!(v_timeout.ok);
    assert_eq!(
        v_timeout.stats.estimated_timeout_sec,
        workstation_domain::DEFAULT_NODE_TIMEOUT_SEC * 2
    );
}

#[test]
fn diff_and_exec_changed_semantics() {
    let a = n("a", "command", &[]);
    let mut b = a.clone();
    b.locked = Some(true);
    assert!(changed_fields(&a, &b).contains(&"locked".to_string()));
    assert!(
        !exec_params_changed(&a, &b),
        "locked toggle alone must not require rerun"
    );
    let mut c = a.clone();
    c.command = Some("cargo test".into());
    assert!(exec_params_changed(&a, &c));
    let d = compute_local_diff(&[a], &[c]);
    assert_eq!(d.modified.len(), 1);
    assert!(d.detail_lines()[0].contains("执行命令"));
}

#[test]
fn diff_preserves_raw_mobile_json_custom_fields() {
    let mut a = n("m", "mobile", &[]);
    a.mobile = Some(json!({"platform": "ios", "steps": [{"action": "custom", "foo": 1}]}));
    let mut b = a.clone();
    b.mobile = Some(json!({"platform": "ios", "steps": [{"action": "custom", "foo": 2}]}));
    assert!(changed_fields(&a, &b).contains(&"mobile".to_string()));
    assert!(exec_params_changed(&a, &b));
    let d = compute_local_diff(&[a], &[b]);
    assert_eq!(d.modified.len(), 1);
    assert!(d.modified[0].fields.contains(&"mobile".to_string()));
}

#[test]
fn mobile_steps_roundtrip_lossless_for_supported_forms() {
    let steps = vec![
        json!({"action": "tap_text", "text": "登录"}),
        json!({"action": "assert_text", "text": "欢迎", "timeoutMs": 8000}),
        json!({"action": "wait", "ms": 1500}),
        json!({"action": "screenshot", "label": "home"}),
        json!({"action": "custom_action", "foo": 1}),
    ];
    let m = Some(json!({ "platform": "ios", "steps": steps }));
    let text = mobile_steps_to_text(&m);
    let parsed = mobile_steps_from_text(&text);
    assert_eq!(
        Value::Array(steps),
        Value::Array(parsed),
        "round trip text: {}",
        text
    );
    let m2 = mobile_with_str(&None, "scheme", "MyApp");
    assert_eq!(mobile_str(&Some(m2), "scheme"), "MyApp");
}

#[test]
fn geometry_hit_test_zoom_fit_and_focus_math() {
    let positions = HashMap::from([("a".into(), (0.0, 0.0)), ("b".into(), (400.0, 0.0))]);
    let nodes = vec![n("a", "command", &[]), n("b", "command", &["a"])];
    let hit = hit_test_edge(&positions, &nodes, 260.0, 56.0 + 2.0, 8.0);
    assert_eq!(hit, Some(("a".to_string(), "b".to_string())));
    assert_eq!(
        hit_test_edge(&positions, &nodes, 260.0, 56.0 + 80.0, 8.0),
        None
    );

    let (px, py, z) = zoom_at(100.0, 50.0, 1.0, 1.25, 300.0, 200.0);
    assert!(((300.0 - px) / z - 200.0).abs() < 1e-9);
    assert!(((200.0 - py) / z - 150.0).abs() < 1e-9);
    assert!((z - 1.25).abs() < 1e-9);

    let (fpx, fpy) = focus_pan(0.0, 0.0, 800.0, 600.0, 1.0);
    assert!(((0.0 + NODE_W / 2.0) * 1.0 + fpx - 400.0).abs() < 1e-9);
    assert!(((0.0 + NODE_H / 2.0) * 1.0 + fpy - 300.0).abs() < 1e-9);

    let one = HashMap::from([("only".into(), (500.0, 500.0))]);
    let (ox, oy, oz) = fit_viewport(&one, 800.0, 600.0);
    assert!(
        ((500.0 + NODE_W / 2.0) * oz + ox - 400.0).abs() < 1e-6,
        "fit centers node horizontally"
    );
    assert!(
        ((500.0 + NODE_H / 2.0) * oz + oy - 300.0).abs() < 1e-6,
        "fit centers node vertically"
    );
}

#[test]
fn cycle_unreachable_and_leaf_ids() {
    let nodes = vec![
        n("a", "command", &[]),
        n("b", "command", &["a"]),
        n("c", "command", &["a"]),
        n("d", "command", &["b", "c"]),
    ];
    assert_eq!(leaf_ids(&nodes), vec!["d".to_string()]);
    assert!(reachable_upstream_from(&nodes, "d", "a"));
    assert!(!reachable_upstream_from(&nodes, "a", "d"));
    assert_eq!(downstream_closure_local(&nodes, "a").len(), 3);
}

#[test]
fn skip_layer_edge_arches_into_inter_row_channel() {
    let port_y = 56.0 + NODE_H * 0.5;
    let (c1, c2) = bezier_controls(276.0, port_y, 616.0, port_y);
    let mid = cubic_point((276.0, port_y), c1, c2, (616.0, port_y), 0.5);
    assert!(
        (mid.1 - 37.0).abs() < 1.5,
        "arch peak must sit in channel midpoint y=37 (channel 18..56), got {}",
        mid.1
    );
    let (ac1, _) = bezier_controls(276.0, port_y, 332.0, port_y);
    assert_eq!(
        ac1.1, port_y,
        "adjacent layer port-to-port span 56 stays straight S-curve without arch"
    );
    let hit = hit_test_edge(
        &HashMap::from([
            ("a".into(), (48.0, 56.0)),
            ("c".into(), (616.0, 56.0)),
            ("b".into(), (332.0, 56.0)),
        ]),
        &[
            n("a", "command", &[]),
            n("c", "command", &["a"]),
            n("b", "command", &["a"]),
        ],
        mid.0,
        mid.1,
        8.0,
    );
    assert!(hit.is_some(), "arch curve point is clickable for its edge");
}

#[test]
fn find_free_pos_never_stacks_new_nodes_on_existing_children() {
    let mut pos = HashMap::from([
        ("impl".into(), (48.0, 56.0)),
        ("verify".into(), (332.0, 56.0)),
    ]);
    let f1 = find_free_pos(&pos, (332.0, 56.0));
    assert_ne!(f1, (332.0, 56.0), "colliding desired position must move");
    assert!(!rects_overlap(f1, (332.0, 56.0), 18.0));
    assert!(
        (f1.0 - 336.0).abs() < 0.01,
        "stays in same parallel column snapped to 12px grid: {}",
        f1.0
    );
    pos.insert("new".into(), f1);
    let f2 = find_free_pos(&pos, (332.0, 56.0));
    assert!(
        !rects_overlap(f2, f1, 18.0) && !rects_overlap(f2, (332.0, 56.0), 18.0),
        "multiple adds all find distinct free slots"
    );
}

#[test]
fn interpolate_matches_placeholders() {
    assert_eq!(
        interpolate_preview("{{goal}}@{{task.cwd}}", "G", "/c", "i", "t"),
        "G@/c"
    );
}
