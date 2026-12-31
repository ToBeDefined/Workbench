mod mutate_tests {
    use super::super::*;
    use crate::{GraphOp, WorkflowNodeSpec};
    use serde_json::json;

    fn node(id: &str, kind: &str, deps: &[&str]) -> WorkflowNodeSpec {
        serde_json::from_value(json!({
            "id": id, "title": format!("标题{}", id), "kind": kind, "dependsOn": deps
        }))
        .unwrap()
    }

    fn spec(nodes: Vec<WorkflowNodeSpec>) -> WorkflowSpec {
        WorkflowSpec {
            name: Some("测试工作流".into()),
            max_parallel: Some(2),
            graph_version: 3,
            nodes,
        }
    }

    fn rows(pairs: &[(&str, &str)]) -> HashMap<String, NodeRuntimeInfo> {
        let mut m = HashMap::new();
        for (id, st) in pairs {
            m.insert(
                id.to_string(),
                NodeRuntimeInfo {
                    status: st.to_string(),
                    attempt: 1,
                    summary: format!("{}-summary", id),
                    child_task_id: Some(format!("task_child_{}", id)),
                },
            );
        }
        m
    }

    #[test]
    fn graph_op_json_tag_uses_camel_case_fields() {
        let op: GraphOp = serde_json::from_value(json!({
            "op": "addNode", "insertAfter": ["impl"], "before": ["verify"],
            "node": { "id": "sec", "title": "安全扫描", "kind": "command", "command": "./scan.sh" }
        }))
        .unwrap();
        match &op {
            GraphOp::AddNode {
                insert_after,
                before,
                node,
            } => {
                assert_eq!(insert_after, &vec!["impl".to_string()]);
                assert_eq!(before, &vec!["verify".to_string()]);
                assert_eq!(node.id, "sec");
            }
            _ => panic!("expected addNode"),
        }
        let rm: GraphOp = serde_json::from_value(
            json!({ "op": "removeNode", "nodeId": "x", "rewire": "bypass" }),
        )
        .unwrap();
        assert!(matches!(rm, GraphOp::RemoveNode { node_id, .. } if node_id == "x"));
        let rt: GraphOp = serde_json::from_value(
            json!({ "op": "retryNode", "nodeId": "x", "includeDownstream": true }),
        )
        .unwrap();
        assert!(matches!(
            rt,
            GraphOp::RetryNode {
                include_downstream: Some(true),
                ..
            }
        ));
        let sp: GraphOp =
            serde_json::from_value(json!({ "op": "setMaxParallel", "maxParallel": 4 })).unwrap();
        assert!(matches!(sp, GraphOp::SetMaxParallel { max_parallel: 4 }));
    }

    #[test]
    fn add_node_tail_bumps_version_and_wakes_parent() {
        let s = spec(vec![
            node("a", "command", &[]),
            node("b", "command", &["a"]),
        ]);
        let r = rows(&[("a", "done"), ("b", "done")]);
        let plan = plan_graph_mutation(
            &s,
            &r,
            &[GraphOp::AddNode {
                node: Box::new(node("c", "command", &[])),
                insert_after: vec!["b".into()],
                before: vec![],
            }],
        )
        .unwrap();
        assert_eq!(plan.next_spec.graph_version, 4);
        assert!(plan.parent_should_run);
        assert_eq!(
            plan.next_spec.nodes.last().unwrap().depends_on,
            vec!["b".to_string()]
        );
        let w = plan.node_writes.iter().find(|w| w.node_id == "c").unwrap();
        assert_eq!(w.status, "pending");
        assert_eq!(w.attempt, Some(0));
        assert_eq!(s.graph_version, 3, "input spec must not be mutated");
    }

    #[test]
    fn add_node_insert_after_and_before_splices_middle_edge() {
        let s = spec(vec![
            node("impl", "agent", &[]),
            node("verify", "command", &["impl"]),
        ]);
        let plan = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::AddNode {
                node: Box::new(node("sec_scan", "command", &[])),
                insert_after: vec!["impl".into()],
                before: vec!["verify".into()],
            }],
        )
        .unwrap();
        let sec = plan
            .next_spec
            .nodes
            .iter()
            .find(|n| n.id == "sec_scan")
            .unwrap();
        let ver = plan
            .next_spec
            .nodes
            .iter()
            .find(|n| n.id == "verify")
            .unwrap();
        assert_eq!(sec.depends_on, vec!["impl".to_string()]);
        assert_eq!(ver.depends_on, vec!["sec_scan".to_string()]);
        assert!(
            plan.rewired_edges
                .iter()
                .any(|e| e.contains("impl → sec_scan → verify"))
        );
        assert!(
            !plan
                .rewired_edges
                .iter()
                .any(|e| e.contains("替代原边 impl → verify") && !e.contains("sec_scan"))
        );
    }

    #[test]
    fn add_node_generates_id_and_rejects_duplicate_or_bad_dep() {
        let s = spec(vec![node("a", "command", &[])]);
        let p = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::AddNode {
                node: Box::new(node("", "command", &[])),
                insert_after: vec![],
                before: vec![],
            }],
        )
        .unwrap();
        assert_eq!(p.next_spec.nodes.len(), 2);
        assert!(p.next_spec.nodes[1].id.starts_with("node_"));

        let dup = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::AddNode {
                node: Box::new(node("a", "command", &[])),
                insert_after: vec![],
                before: vec![],
            }],
        );
        assert!(dup.is_err());
        let bad_dep = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::AddNode {
                node: Box::new(node("b", "command", &["ghost"])),
                insert_after: vec![],
                before: vec![],
            }],
        );
        assert!(bad_dep.is_err());
    }

    #[test]
    fn remove_node_bypass_rewires_and_dedups() {
        let s = spec(vec![
            node("root", "command", &[]),
            node("mid", "command", &["root"]),
            node("other", "command", &["root"]),
            node("tail", "command", &["mid", "root"]),
        ]);
        let p = plan_graph_mutation(
            &s,
            &rows(&[("mid", "done")]),
            &[GraphOp::RemoveNode {
                node_id: "mid".into(),
                rewire: None,
                force: None,
            }],
        )
        .unwrap();
        let tail = p.next_spec.nodes.iter().find(|n| n.id == "tail").unwrap();
        assert_eq!(
            tail.depends_on,
            vec!["root".to_string()],
            "bypass mid must connect root→tail without duplicates: {:?}",
            tail.depends_on
        );
        assert!(plan_is_removed(&p, "mid"));
        assert!(!p.rewired_edges.is_empty());
    }

    #[test]
    fn remove_node_bypass_root_promotes_dependents_to_root() {
        let s = spec(vec![
            node("a", "command", &[]),
            node("b", "command", &["a"]),
            node("c", "command", &["b"]),
        ]);
        let p = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::RemoveNode {
                node_id: "a".into(),
                rewire: Some("bypass".into()),
                force: None,
            }],
        )
        .unwrap();
        assert!(
            p.next_spec
                .nodes
                .iter()
                .find(|n| n.id == "b")
                .unwrap()
                .depends_on
                .is_empty()
        );
        assert_eq!(
            p.next_spec
                .nodes
                .iter()
                .find(|n| n.id == "c")
                .unwrap()
                .depends_on,
            vec!["b".to_string()]
        );
    }

    #[test]
    fn remove_node_detach_error_and_empty_guards() {
        let s = spec(vec![
            node("a", "command", &[]),
            node("b", "command", &["a"]),
        ]);
        let det = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::RemoveNode {
                node_id: "a".into(),
                rewire: Some("detach".into()),
                force: None,
            }],
        )
        .unwrap();
        assert!(det.next_spec.nodes[0].depends_on.is_empty());

        let err_mode = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::RemoveNode {
                node_id: "a".into(),
                rewire: Some("error".into()),
                force: None,
            }],
        );
        assert!(err_mode.is_err());

        let single = spec(vec![node("only", "command", &[])]);
        assert!(
            plan_graph_mutation(
                &single,
                &rows(&[]),
                &[GraphOp::RemoveNode {
                    node_id: "only".into(),
                    rewire: None,
                    force: None,
                }]
            )
            .is_err(),
            "cannot remove last remaining node"
        );
    }

    #[test]
    fn remove_node_locked_and_running_guards_and_waiting_gate_cleanup() {
        let mut locked_node = node("locked", "command", &[]);
        locked_node.locked = Some(true);
        let s = spec(vec![
            locked_node,
            node("run", "agent", &["locked"]),
            node("wg", "command", &[]),
            node("keep", "command", &["wg"]),
        ]);
        let st = rows(&[
            ("locked", "done"),
            ("run", "running"),
            ("wg", "waiting_gate"),
        ]);
        assert!(
            plan_graph_mutation(
                &s,
                &st,
                &[GraphOp::RemoveNode {
                    node_id: "locked".into(),
                    rewire: None,
                    force: None,
                }]
            )
            .is_err(),
            "locked node needs force"
        );
        assert!(
            plan_graph_mutation(
                &s,
                &st,
                &[GraphOp::RemoveNode {
                    node_id: "run".into(),
                    rewire: None,
                    force: None,
                }]
            )
            .is_err(),
            "running node cannot be directly removed"
        );

        let p = plan_graph_mutation(
            &s,
            &st,
            &[
                GraphOp::RemoveNode {
                    node_id: "locked".into(),
                    rewire: None,
                    force: Some(true),
                },
                GraphOp::RemoveNode {
                    node_id: "wg".into(),
                    rewire: Some("bypass".into()),
                    force: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(p.cancel_gate_node_ids, vec!["wg".to_string()]);
        assert_eq!(p.next_spec.nodes.len(), 2);
    }

    #[test]
    fn cancel_node_remove_running_cancels_child_and_removes() {
        let s = spec(vec![node("a", "agent", &[]), node("b", "command", &["a"])]);
        let st = rows(&[("a", "running"), ("b", "pending")]);
        let p = plan_graph_mutation(
            &s,
            &st,
            &[GraphOp::CancelNode {
                node_id: "a".into(),
                remove: Some(true),
            }],
        )
        .unwrap();
        assert_eq!(p.cancel_child_task_ids, vec!["task_child_a".to_string()]);
        assert!(plan_is_removed(&p, "a"));
        assert!(
            p.next_spec
                .nodes
                .iter()
                .find(|n| n.id == "b")
                .unwrap()
                .depends_on
                .is_empty()
        );

        let p2 = plan_graph_mutation(
            &s,
            &st,
            &[GraphOp::CancelNode {
                node_id: "a".into(),
                remove: None,
            }],
        )
        .unwrap();
        assert!(p2.next_spec.nodes.iter().any(|n| n.id == "a"));
        assert_eq!(
            p2.node_writes
                .iter()
                .find(|w| w.node_id == "a")
                .unwrap()
                .status,
            "cancelled"
        );
        assert_eq!(p2.cancel_child_task_ids, vec!["task_child_a".to_string()]);
    }

    #[test]
    fn update_node_state_matrix_and_reset_to_pending_warnings() {
        let s = spec(vec![node("a", "agent", &[]), node("b", "command", &["a"])]);
        let st = rows(&[("a", "done"), ("b", "done")]);
        assert!(
            plan_graph_mutation(
                &s,
                &st,
                &[GraphOp::UpdateNode {
                    node_id: "a".into(),
                    patch: json!({ "command": "echo 2" }),
                    reset_to_pending: None,
                }]
            )
            .is_err(),
            "done node param edit without resetToPending rejected"
        );

        let p = plan_graph_mutation(
            &s,
            &st,
            &[GraphOp::UpdateNode {
                node_id: "a".into(),
                patch: json!({ "command": "echo 2", "title": "新标题" }),
                reset_to_pending: Some(true),
            }],
        )
        .unwrap();
        assert!(p.parent_should_run);
        assert_eq!(p.next_spec.nodes[0].command.as_deref(), Some("echo 2"));
        assert_eq!(p.next_spec.nodes[0].title, "新标题");
        assert!(
            !p.warnings.is_empty(),
            "must warn that downstream done node b is not auto rerun"
        );
        assert_eq!(
            p.node_writes
                .iter()
                .find(|w| w.node_id == "a")
                .unwrap()
                .status,
            "pending"
        );

        let st2 = rows(&[("a", "running")]);
        assert!(
            plan_graph_mutation(
                &s,
                &st2,
                &[GraphOp::UpdateNode {
                    node_id: "a".into(),
                    patch: json!({ "command": "echo 2" }),
                    reset_to_pending: Some(true),
                }]
            )
            .is_err()
        );
        let st3 = rows(&[("a", "waiting_gate")]);
        assert!(
            plan_graph_mutation(
                &s,
                &st3,
                &[GraphOp::UpdateNode {
                    node_id: "a".into(),
                    patch: json!({ "command": "echo 2" }),
                    reset_to_pending: None,
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn update_node_failed_keeps_failed_until_retry_batch() {
        let s = spec(vec![node("a", "command", &[])]);
        let st = rows(&[("a", "failed")]);
        let p = plan_graph_mutation(
            &s,
            &st,
            &[GraphOp::UpdateNode {
                node_id: "a".into(),
                patch: json!({ "command": "echo fixed" }),
                reset_to_pending: None,
            }],
        )
        .unwrap();
        assert!(
            !p.parent_should_run,
            "editing failed node alone does not auto rerun unless resetToPending"
        );
        assert_eq!(p.next_spec.nodes[0].command.as_deref(), Some("echo fixed"));

        let batch = plan_graph_mutation(
            &s,
            &st,
            &[
                GraphOp::UpdateNode {
                    node_id: "a".into(),
                    patch: json!({ "command": "echo fixed" }),
                    reset_to_pending: None,
                },
                GraphOp::RetryNode {
                    node_id: "a".into(),
                    include_downstream: None,
                },
            ],
        )
        .unwrap();
        assert!(batch.parent_should_run);
        assert_eq!(
            batch
                .node_writes
                .iter()
                .find(|w| w.node_id == "a")
                .unwrap()
                .status,
            "pending"
        );
        assert_eq!(
            batch.next_spec.nodes[0].command.as_deref(),
            Some("echo fixed")
        );
    }

    #[test]
    fn set_dependencies_rejects_cycles_and_status_conflicts() {
        let s = spec(vec![
            node("a", "command", &[]),
            node("b", "command", &["a"]),
            node("c", "command", &["b"]),
        ]);
        assert!(
            plan_graph_mutation(
                &s,
                &rows(&[]),
                &[GraphOp::SetDependencies {
                    node_id: "a".into(),
                    depends_on: vec!["c".into()],
                }]
            )
            .is_err(),
            "cycle a->c must be rejected"
        );
        assert!(
            plan_graph_mutation(
                &s,
                &rows(&[]),
                &[GraphOp::SetDependencies {
                    node_id: "a".into(),
                    depends_on: vec!["a".into()],
                }]
            )
            .is_err(),
            "self dependency rejected"
        );
        assert!(
            plan_graph_mutation(
                &s,
                &rows(&[]),
                &[GraphOp::SetDependencies {
                    node_id: "a".into(),
                    depends_on: vec!["missing".into()],
                }]
            )
            .is_err(),
            "missing dep rejected"
        );

        let p = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::SetDependencies {
                node_id: "c".into(),
                depends_on: vec!["a".into(), "a".into()],
            }],
        )
        .unwrap();
        assert_eq!(
            p.next_spec
                .nodes
                .iter()
                .find(|n| n.id == "c")
                .unwrap()
                .depends_on,
            vec!["a".to_string()]
        );

        let st_done = rows(&[("c", "done")]);
        assert!(
            plan_graph_mutation(
                &s,
                &st_done,
                &[GraphOp::SetDependencies {
                    node_id: "c".into(),
                    depends_on: vec!["a".into()],
                }]
            )
            .is_err(),
            "done node setDependencies rejected"
        );
    }

    #[test]
    fn retry_node_include_downstream_resets_transitive_and_cancels_open_gates() {
        let s = spec(vec![
            node("a", "command", &[]),
            node("b", "command", &["a"]),
            node("c", "command", &["b"]),
        ]);
        let st = rows(&[("a", "waiting_gate"), ("b", "done"), ("c", "done")]);
        let p = plan_graph_mutation(
            &s,
            &st,
            &[GraphOp::RetryNode {
                node_id: "a".into(),
                include_downstream: Some(true),
            }],
        )
        .unwrap();
        assert_eq!(p.cancel_gate_node_ids, vec!["a".to_string()]);
        assert_eq!(
            p.node_writes
                .iter()
                .filter(|w| w.status == "pending")
                .count(),
            3
        );
        assert!(p.parent_should_run);

        let st_run = rows(&[("a", "done"), ("b", "running")]);
        assert!(
            plan_graph_mutation(
                &s,
                &st_run,
                &[GraphOp::RetryNode {
                    node_id: "a".into(),
                    include_downstream: Some(true)
                }]
            )
            .is_err(),
            "cannot cascade retry into running downstream"
        );
    }

    #[test]
    fn set_max_parallel_and_multi_op_atomicity() {
        let s = spec(vec![node("a", "command", &[])]);
        assert!(
            plan_graph_mutation(
                &s,
                &rows(&[]),
                &[GraphOp::SetMaxParallel { max_parallel: 0 }]
            )
            .is_err()
        );
        let ok = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[GraphOp::SetMaxParallel { max_parallel: 5 }],
        )
        .unwrap();
        assert_eq!(ok.next_spec.max_parallel, Some(5));

        let fail_batch = plan_graph_mutation(
            &s,
            &rows(&[]),
            &[
                GraphOp::AddNode {
                    node: Box::new(node("b", "command", &[])),
                    insert_after: vec![],
                    before: vec![],
                },
                GraphOp::RemoveNode {
                    node_id: "nonexistent".into(),
                    rewire: None,
                    force: None,
                },
            ],
        );
        assert!(
            fail_batch.is_err(),
            "any failing op rejects the whole plan without partial state"
        );
        assert!(
            plan_graph_mutation(&s, &rows(&[]), &[]).is_err(),
            "empty ops rejected"
        );
    }

    #[test]
    fn retry_after_cancel_in_same_batch_works() {
        let s = spec(vec![node("a", "agent", &[])]);
        let st = rows(&[("a", "running")]);
        let p = plan_graph_mutation(
            &s,
            &st,
            &[
                GraphOp::CancelNode {
                    node_id: "a".into(),
                    remove: None,
                },
                GraphOp::RetryNode {
                    node_id: "a".into(),
                    include_downstream: None,
                },
            ],
        )
        .unwrap();
        assert!(p.parent_should_run);
        assert_eq!(p.cancel_child_task_ids, vec!["task_child_a".to_string()]);
        assert_eq!(p.node_writes.last().unwrap().status, "pending");
    }

    fn plan_is_removed(p: &PlannedMutation, id: &str) -> bool {
        !p.next_spec.nodes.iter().any(|n| n.id == id)
            && p.node_writes
                .iter()
                .any(|w| w.node_id == id && w.mark_removed && w.status == "removed")
    }
}

#[cfg(test)]
mod apply_spec_tests {
    use super::super::*;
    use crate::WorkflowNodeSpec;
    use serde_json::json;

    fn n(id: &str, kind: &str, deps: &[&str]) -> WorkflowNodeSpec {
        let mut v =
            json!({ "id": id, "title": format!("T-{}", id), "kind": kind, "dependsOn": deps });
        if kind == "command" {
            v["command"] = json!(format!("echo {}", id));
        }
        if kind == "agent" {
            v["goal"] = json!(format!("goal {}", id));
        }
        serde_json::from_value(v).unwrap()
    }

    fn spec(nodes: Vec<WorkflowNodeSpec>) -> WorkflowSpec {
        WorkflowSpec {
            name: Some("S".into()),
            max_parallel: Some(3),
            graph_version: 4,
            nodes,
        }
    }

    fn rows(map: &[(&str, &str)]) -> HashMap<String, NodeRuntimeInfo> {
        map.iter()
            .map(|(k, s)| {
                (
                    k.to_string(),
                    NodeRuntimeInfo {
                        status: s.to_string(),
                        attempt: 1,
                        summary: format!("sum-{}", k),
                        child_task_id: Some(format!("child-{}", k)),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn apply_spec_add_update_remove_bypass_in_one_atomic_plan() {
        let cur = spec(vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["b"]),
        ]);
        let mut t_b = n("b_new", "command", &["a"]);
        t_b.command = Some("echo new_b".into());
        let target = spec(vec![n("a", "command", &[]), t_b, n("c", "command", &["b"])]);
        let (p, diff) = plan_apply_spec(
            &cur,
            &rows(&[("a", "done"), ("b", "pending"), ("c", "pending")]),
            &target,
            &ApplySpecOptions::default(),
        )
        .unwrap();
        assert_eq!(p.next_spec.graph_version, 5);
        let c_node = p.next_spec.nodes.iter().find(|x| x.id == "c").unwrap();
        assert_eq!(
            c_node.depends_on,
            vec!["a".to_string()],
            "c still references removed b -> bypass wires c to b's upstream a; unconnected b_new is not force-inserted"
        );
        assert_eq!(
            p.next_spec
                .nodes
                .iter()
                .find(|x| x.id == "b_new")
                .unwrap()
                .depends_on,
            vec!["a".to_string()]
        );
        assert_eq!(diff["summary"]["added"].as_i64().unwrap(), 1);
        assert_eq!(diff["summary"]["removed"].as_i64().unwrap(), 1);
    }

    #[test]
    fn apply_spec_bypasses_chained_removed_nodes_through_removed_only() {
        let cur = spec(vec![
            n("root", "command", &[]),
            n("m1", "command", &["root"]),
            n("m2", "command", &["m1"]),
            n("leaf", "command", &["m2"]),
        ]);
        let mut target = spec(vec![
            n("root", "command", &[]),
            n("leaf", "command", &["m2"]),
        ]);
        // leaf still references removed m2 -> should bypass through m2 -> m1 -> root (stop at retained root).
        target.nodes[1].depends_on = vec!["m2".into()];
        let (p, _) =
            plan_apply_spec(&cur, &rows(&[]), &target, &ApplySpecOptions::default()).unwrap();
        assert_eq!(
            p.next_spec
                .nodes
                .iter()
                .find(|x| x.id == "leaf")
                .unwrap()
                .depends_on,
            vec!["root".to_string()]
        );
        assert!(p.rewired_edges.iter().any(|e| e.contains("m2")));
    }

    #[test]
    fn apply_spec_respects_manual_edge_removal_without_resurrecting() {
        let cur = spec(vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["a", "b"]),
        ]);
        // User removed edge a->c manually AND deleted b: c now depends on nothing.
        let target = spec(vec![n("a", "command", &[]), n("c", "command", &[])]);
        let (p, _) = plan_apply_spec(
            &cur,
            &rows(&[("c", "pending")]),
            &target,
            &ApplySpecOptions::default(),
        )
        .unwrap();
        assert!(
            p.next_spec
                .nodes
                .iter()
                .find(|x| x.id == "c")
                .unwrap()
                .depends_on
                .is_empty(),
            "manual edge removal must not be re-wired"
        );
    }

    #[test]
    fn apply_spec_running_and_locked_and_done_guards() {
        let cur = spec(vec![
            n("run", "command", &[]),
            n("lock", "command", &["run"]),
            n("done", "command", &[]),
        ]);
        let mut lock_nodes: Vec<WorkflowNodeSpec> = Vec::new();
        let lock_target = spec(vec![n("run", "command", &[]), n("done", "command", &[])]);
        lock_target
            .nodes
            .iter()
            .for_each(|x| lock_nodes.push(x.clone()));
        let mut cur_locked = cur.clone();
        cur_locked.nodes[1].locked = Some(true);
        let err = plan_apply_spec(
            &cur_locked,
            &rows(&[("run", "pending"), ("lock", "pending"), ("done", "pending")]),
            &lock_target,
            &ApplySpecOptions::default(),
        );
        assert!(err.is_err(), "locked removal must require forceLocked");

        let remove_run = spec(vec![n("lock", "command", &[]), n("done", "command", &[])]);
        let err2 = plan_apply_spec(
            &cur_locked,
            &rows(&[("run", "running"), ("lock", "pending"), ("done", "pending")]),
            &remove_run,
            &ApplySpecOptions {
                force_locked: true,
                ..Default::default()
            },
        );
        assert!(err2.is_err(), "running removal must require cancelNodeIds");
        let ok2 = plan_apply_spec(
            &cur_locked,
            &rows(&[("run", "running"), ("lock", "pending"), ("done", "pending")]),
            &remove_run,
            &ApplySpecOptions {
                force_locked: true,
                cancel_node_ids: vec!["run".into()],
                ..Default::default()
            },
        );
        assert!(ok2.is_ok());
        assert_eq!(
            ok2.unwrap().0.cancel_child_task_ids,
            vec!["child-run".to_string()]
        );

        // Done node command changed without reset -> warning & done preserved.
        let mut t_done = n("done", "command", &[]);
        t_done.command = Some("echo CHANGED".into());
        let t_done_spec = spec(vec![
            n("run", "command", &[]),
            {
                let mut l = n("lock", "command", &["run"]);
                l.locked = Some(true);
                l
            },
            t_done,
        ]);
        let (p_done, _) = plan_apply_spec(
            &cur_locked,
            &rows(&[("run", "done"), ("lock", "pending"), ("done", "done")]),
            &t_done_spec,
            &ApplySpecOptions::default(),
        )
        .unwrap();
        assert!(p_done.warnings.iter().any(|w| w.contains("保留已完成结果")));
        assert!(
            !p_done
                .node_writes
                .iter()
                .any(|w| w.node_id == "done" && w.status == "pending")
        );

        // Failed node param change auto-resets to pending.
        let mut t_fail = n("done", "command", &[]);
        t_fail.command = Some("echo FIXED".into());
        let t_fail_spec = spec(vec![
            n("run", "command", &[]),
            {
                let mut l = n("lock", "command", &["run"]);
                l.locked = Some(true);
                l
            },
            t_fail,
        ]);
        let (p_fail, _) = plan_apply_spec(
            &cur_locked,
            &rows(&[("run", "pending"), ("lock", "pending"), ("done", "failed")]),
            &t_fail_spec,
            &ApplySpecOptions::default(),
        )
        .unwrap();
        assert!(
            p_fail
                .node_writes
                .iter()
                .any(|w| w.node_id == "done" && w.status == "pending")
        );
        assert!(p_fail.parent_should_run);
    }

    #[test]
    fn diff_specs_reports_fields_and_edges() {
        let base = spec(vec![n("a", "command", &[]), n("b", "command", &["a"])]);
        let mut bn = n("b", "command", &["a"]);
        bn.command = Some("echo b2".into());
        bn.locked = Some(true);
        let target = spec(vec![n("a", "command", &[]), bn, n("c", "gate", &["b"])]);
        let d = diff_workflow_specs(&base, &target);
        assert_eq!(d["addedNodes"], json!(["c"]));
        assert_eq!(d["removedNodes"], json!([]));
        let mods = d["modifiedNodes"].as_array().unwrap();
        assert_eq!(mods.len(), 1);
        assert!(
            mods[0]["fields"]
                .as_array()
                .unwrap()
                .contains(&json!("command"))
        );
        assert!(
            mods[0]["fields"]
                .as_array()
                .unwrap()
                .contains(&json!("locked"))
        );
        assert_eq!(d["addedEdges"], json!(["b->c"]));
    }
}
