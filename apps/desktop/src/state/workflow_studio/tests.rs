use super::*;
use serde_json::json;

#[test]
fn tags_parsing_dedups_and_supports_chinese_comma() {
    assert_eq!(
        parse_tags_text(" iOS, 测试，iOS\n交付 "),
        vec!["iOS", "测试", "交付"]
    );
}

#[test]
fn spec_value_parsing_handles_missing_fields() {
    let spec = Some(
        json!({ "name": "X", "maxParallel": 4, "nodes": [{ "id": "a", "title": "A", "kind": "command" }] }),
    );
    let nodes = spec_nodes_from_value(&spec);
    assert_eq!(nodes.len(), 1);
    assert_eq!(spec_name_from_value(&spec, "fb"), "X");
    assert_eq!(spec_max_parallel_str(&spec, "3"), "4");
    let empty = spec_nodes_from_value(&None);
    assert!(empty.is_empty());
}
