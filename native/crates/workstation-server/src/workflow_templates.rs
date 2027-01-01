//! Reusable workflow template blueprints (draft + immutable published versions), builtin seeds,
//! and per-instance graph version snapshots history. All mutating operations run inside a single
//! SQLite transaction on the Store writer thread with optimistic CAS checks.

use crate::store::Store;
use crate::types::{RpcError, RpcResult, new_id, now_ms, truncate_chars};
use crate::workflow::{WorkflowSpec, topo_layers, validate_dag};
use crate::workflow_validate::{ValidateContext, validate_workflow_spec};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct TemplateSeed {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub tags: Vec<&'static str>,
    pub spec: WorkflowSpec,
    pub note: &'static str,
}

fn build_spec(name: &str, max_parallel: usize, nodes: Vec<Value>) -> WorkflowSpec {
    WorkflowSpec {
        name: Some(name.to_string()),
        max_parallel: Some(max_parallel),
        graph_version: 1,
        nodes: nodes
            .into_iter()
            .map(crate::workflow::node_from_json)
            .collect(),
    }
}

pub(crate) fn builtin_template_seeds() -> Vec<TemplateSeed> {
    vec![
        TemplateSeed {
            id: "wft-builtin-delivery",
            name: "标准双阶段交付",
            description: "智能体实现需求 + 独立命令复验锚点（复验命令留空则自动继承父任务验收命令或目录探测命令），失败节点支持配置自动重试。",
            category: "delivery",
            tags: vec!["通用", "独立验收", "开箱即用"],
            spec: build_spec(
                "标准双阶段交付",
                3,
                vec![
                    json!({
                        "id": "impl", "title": "理解与代码实现", "kind": "agent",
                        "goal": "理解仓库结构、现有测试与编码约定，完成以下任务目标的代码实现并自测：\n{{goal}}",
                        "timeoutSec": 2700, "autoRetry": 0, "origin": "builtin"
                    }),
                    json!({
                        "id": "verify", "title": "独立命令复验", "kind": "command",
                        "command": null, "verifyCommands": [], "dependsOn": ["impl"],
                        "timeoutSec": 900, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置标准交付基准 v1",
        },
        TemplateSeed {
            id: "wft-builtin-ios-feature",
            name: "iOS 特性全链路交付",
            description: "Agent 实现 → 并行单元测试与只读代码审查 → iOS 构建安装与 UI 自动化验收。单元测试未填固定命令时继承父级验收命令；移动端可在 Inspector 补充 scheme/bundleId 与断言步骤。",
            category: "ios",
            tags: vec!["iOS", "模拟器", "UI验收"],
            spec: build_spec(
                "iOS 特性全链路交付",
                3,
                vec![
                    json!({
                        "id": "impl", "title": "iOS 特性代码实现", "kind": "agent",
                        "goal": "遵循该 iOS 工程既有架构（UIKit/SwiftUI/模块化）实现以下特性，补充必要单元测试并保证编译通过：\n{{goal}}",
                        "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "unit_test", "title": "单元测试独立复验", "kind": "command",
                        "command": null, "verifyCommands": [], "dependsOn": ["impl"],
                        "timeoutSec": 1800, "autoRetry": 1, "origin": "builtin"
                    }),
                    json!({
                        "id": "code_review", "title": "独立代码审查", "kind": "agent",
                        "goal": "只读审查针对以下需求的代码改动，重点检查内存/引用循环、线程安全、主线程 UI 调用、兼容性与边界条件。输出具体问题清单与修复建议（若无问题明确给出通过结论）。\n需求背景：{{goal}}",
                        "dependsOn": ["impl"], "optional": true, "timeoutSec": 1200, "autoRetry": 0, "origin": "builtin"
                    }),
                    json!({
                        "id": "ios_ui_verify", "title": "iOS 构建安装与 UI 自动化验收", "kind": "mobile",
                        "mobile": { "platform": "ios", "steps": [] },
                        "dependsOn": ["unit_test", "code_review"], "timeoutSec": 2400, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置 iOS 全链路模板 v1",
        },
        TemplateSeed {
            id: "wft-builtin-android-feature",
            name: "Android 特性全链路交付",
            description: "Agent 实现 → Gradle/单元测试独立复验 → Android 构建安装与 UI 自动化验收（默认继承父级验收命令，移动端参数可在 Inspector 调整）。",
            category: "android",
            tags: vec!["Android", "Gradle", "模拟器"],
            spec: build_spec(
                "Android 特性全链路交付",
                3,
                vec![
                    json!({
                        "id": "impl", "title": "Android 特性代码实现", "kind": "agent",
                        "goal": "遵循该 Android 工程既有架构与 Kotlin 编码规范实现以下特性，补充必要单元测试并保证编译通过：\n{{goal}}",
                        "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "unit_test", "title": "Gradle 单元测试复验", "kind": "command",
                        "command": null, "verifyCommands": [], "dependsOn": ["impl"],
                        "timeoutSec": 1800, "autoRetry": 1, "origin": "builtin"
                    }),
                    json!({
                        "id": "android_ui_verify", "title": "Android 模拟器安装与 UI 验收", "kind": "mobile",
                        "mobile": { "platform": "android", "steps": [] },
                        "dependsOn": ["unit_test"], "timeoutSec": 2400, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置 Android 全链路模板 v1",
        },
        TemplateSeed {
            id: "wft-builtin-multi-repo",
            name: "多仓并行改造与集成验收",
            description: "两条独立模块改造与验证分支并行推进，最后汇入跨仓集成契约验收。使用前建议在 Inspector 为并行节点设置各自子仓相对目录（cwd），避免目录互斥串行。",
            category: "fullstack",
            tags: vec!["多仓", "并行分支", "契约验收"],
            spec: build_spec(
                "多仓并行改造与集成验收",
                4,
                vec![
                    json!({
                        "id": "impl_a", "title": "模块 A 并行改造", "kind": "agent",
                        "goal": "负责模块 A 范围内的改造与自测（背景：{{goal}}）。只修改本模块职责相关代码。",
                        "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "impl_b", "title": "模块 B 并行改造", "kind": "agent",
                        "goal": "负责模块 B 范围内的改造与自测（背景：{{goal}}）。只修改本模块职责相关代码。",
                        "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "check_a", "title": "模块 A 独立验证", "kind": "command",
                        "command": null, "dependsOn": ["impl_a"], "timeoutSec": 1200, "autoRetry": 1, "origin": "builtin"
                    }),
                    json!({
                        "id": "check_b", "title": "模块 B 独立验证", "kind": "command",
                        "command": null, "dependsOn": ["impl_b"], "timeoutSec": 1200, "autoRetry": 1, "origin": "builtin"
                    }),
                    json!({
                        "id": "integration_verify", "title": "跨仓集成契约验收", "kind": "command",
                        "command": null, "dependsOn": ["check_a", "check_b"], "timeoutSec": 1800, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置多仓并行模板 v1",
        },
        TemplateSeed {
            id: "wft-builtin-diagnose-fix",
            name: "故障诊断与自愈回归闭环",
            description: "先复现与根因诊断 → 最小修复 → 并行回归命令复验与边界补测 → 交付前人工确认门禁（不需要人工卡点时可删除 gate 节点）。",
            category: "delivery",
            tags: vec!["排障", "根因分析", "人工审批"],
            spec: build_spec(
                "故障诊断与自愈回归闭环",
                3,
                vec![
                    json!({
                        "id": "diagnose", "title": "复现与根因诊断", "kind": "agent",
                        "goal": "针对以下问题现象编写最小复现或收集日志证据，定位真实根因（区分假设与已证实结论），暂不做大范围重构：\n{{goal}}",
                        "timeoutSec": 1800, "origin": "builtin"
                    }),
                    json!({
                        "id": "fix", "title": "根因修复实现", "kind": "agent",
                        "goal": "基于上游根因诊断结论实施最小侵入修复，并补充防回归测试：\n背景问题：{{goal}}",
                        "dependsOn": ["diagnose"], "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "regression_test", "title": "独立回归命令复验", "kind": "command",
                        "command": null, "dependsOn": ["fix"], "timeoutSec": 1200, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                    json!({
                        "id": "edge_probe", "title": "边界条件与回归补测", "kind": "agent",
                        "goal": "围绕本次修复点设计并执行边界条件/异常路径测试，发现新问题直接修复并自测（背景：{{goal}}）。",
                        "dependsOn": ["fix"], "optional": true, "timeoutSec": 1500, "origin": "builtin"
                    }),
                    json!({
                        "id": "release_gate", "title": "交付前人工确认", "kind": "gate",
                        "goal": "请确认根因修复、回归测试与边界补测结果满足预期，是否批准放行本次交付？",
                        "dependsOn": ["regression_test", "edge_probe"], "timeoutSec": 3600, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置故障自愈闭环模板 v1",
        },
        TemplateSeed {
            id: "wft-builtin-security-review",
            name: "安全审计与加固复验",
            description: "威胁建模 → 并行依赖/命令安全检查与深度代码安全审查 → 漏洞修复加固 → 锁定安全回归验收锚点。",
            category: "review",
            tags: vec!["安全", "审计", "加固"],
            spec: build_spec(
                "安全审计与加固复验",
                3,
                vec![
                    json!({
                        "id": "threat_model", "title": "攻击面梳理与威胁建模", "kind": "agent",
                        "goal": "围绕以下范围梳理攻击面与信任边界（鉴权、输入校验、密钥/令牌存储、依赖漏洞、网络安全、反序列化）：\n{{goal}}",
                        "timeoutSec": 1800, "origin": "builtin"
                    }),
                    json!({
                        "id": "sec_scan", "title": "命令级安全检查", "kind": "command",
                        "command": null, "dependsOn": ["threat_model"], "timeoutSec": 1200, "autoRetry": 1, "origin": "builtin"
                    }),
                    json!({
                        "id": "sec_audit", "title": "深度代码安全审查", "kind": "agent",
                        "goal": "只读深入审查代码中的可利用安全缺陷，给出文件位置、触发路径与修复方案，不要修改代码（范围：{{goal}}）。",
                        "dependsOn": ["threat_model"], "optional": true, "timeoutSec": 1500, "origin": "builtin"
                    }),
                    json!({
                        "id": "remediate", "title": "漏洞修复与加固", "kind": "agent",
                        "goal": "根据上游安全扫描与审查结论实施加固修复，补充安全回归测试（背景：{{goal}}）。",
                        "dependsOn": ["sec_scan", "sec_audit"], "timeoutSec": 2700, "origin": "builtin"
                    }),
                    json!({
                        "id": "sec_recheck", "title": "安全加固独立复验", "kind": "command",
                        "command": null, "dependsOn": ["remediate"], "timeoutSec": 1200, "autoRetry": 1, "locked": true, "origin": "builtin"
                    }),
                ],
            ),
            note: "内置安全审计模板 v1",
        },
    ]
}

fn finite_num(v: Option<&Value>, default: f64, min: f64, max: f64) -> f64 {
    v.and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .map(|f| f.clamp(min, max))
        .unwrap_or(default)
}

/// Build a complete layout JSON: keeps existing coordinates for surviving nodes, fills sensible
/// layer-based coordinates for nodes without saved positions, and drops stale node keys.
pub fn complete_layout(layout: Option<&Value>, spec: &WorkflowSpec) -> Value {
    let layers = topo_layers(spec);
    let mut nodes_obj = serde_json::Map::new();
    let empty_nodes = Value::Object(serde_json::Map::new());
    let saved_nodes = layout.and_then(|l| l.get("nodes")).unwrap_or(&empty_nodes);

    for (li, layer_ids) in layers.iter().enumerate() {
        for (ii, id) in layer_ids.iter().enumerate() {
            let default_x = 40.0 + (li as f64) * 276.0;
            let default_y = 48.0 + (ii as f64) * 150.0;
            let pos = saved_nodes.get(id);
            let x = finite_num(pos.and_then(|p| p.get("x")), default_x, -20000.0, 20000.0);
            let y = finite_num(pos.and_then(|p| p.get("y")), default_y, -20000.0, 20000.0);
            nodes_obj.insert(id.clone(), json!({ "x": x, "y": y }));
        }
    }

    let pan_x = finite_num(
        layout.and_then(|l| l.get("panX")),
        24.0,
        -1_000_000.0,
        1_000_000.0,
    );
    let pan_y = finite_num(
        layout.and_then(|l| l.get("panY")),
        24.0,
        -1_000_000.0,
        1_000_000.0,
    );
    let zoom = finite_num(layout.and_then(|l| l.get("zoom")), 1.0, 0.5, 2.0);
    json!({ "nodes": nodes_obj, "panX": pan_x, "panY": pan_y, "zoom": zoom })
}

pub use workstation_protocol::dto::TemplateInput;

fn clean_tags(tags: &Option<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(list) = tags {
        for t in list {
            let s = truncate_chars(t.trim(), 24).to_string();
            if !s.is_empty() && !out.contains(&s) && out.len() < 12 {
                out.push(s);
            }
        }
    }
    out
}

fn clean_category(cat: Option<&str>) -> String {
    let c = cat.unwrap_or("custom").trim();
    let c = if c.is_empty() { "custom" } else { c };
    truncate_chars(c, 32).to_string()
}

fn clean_template_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn canonical_template_spec(mut spec: WorkflowSpec) -> WorkflowSpec {
    spec.graph_version = 1;
    if spec.max_parallel.is_none() {
        spec.max_parallel = Some(3);
    }
    spec
}

fn preflight_template_errors(
    spec: &WorkflowSpec,
) -> Result<crate::workflow_validate::WorkflowValidation, String> {
    let v = validate_workflow_spec(
        spec,
        &ValidateContext {
            mode: "template".into(),
            base_cwd: None,
            verify_commands: Vec::new(),
            detected_commands: Vec::new(),
            has_parent_mobile: spec
                .nodes
                .iter()
                .any(|n| n.kind == "mobile" && n.mobile.is_some()),
        },
    );
    if !v.ok {
        let msgs: Vec<String> = v.errors.iter().take(4).map(|e| e.message.clone()).collect();
        return Err(format!(
            "模板预检存在 {} 个错误：{}",
            v.errors.len(),
            msgs.join("；")
        ));
    }
    Ok(v)
}

fn read_versions_meta_conn(
    conn: &rusqlite::Connection,
    template_id: &str,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT version, note, created_at, COALESCE(json_array_length(json_extract(spec_json, '$.nodes')), 0) \
         FROM workflow_template_versions WHERE template_id=?1 ORDER BY version DESC LIMIT ?2 OFFSET ?3"
    )?;
    let rows = stmt.query_map(params![template_id, limit, offset], |r| {
        Ok(json!({
            "version": r.get::<_, i64>(0)?,
            "note": r.get::<_, String>(1)?,
            "createdAt": r.get::<_, i64>(2)?,
            "nodeCount": r.get::<_, i64>(3)?,
        }))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

type TemplateDetailRow = (
    String,
    String,
    String,
    String,
    i64,
    i64,
    Option<String>,
    String,
    Option<String>,
    i64,
    i64,
    i64,
    i64,
    i64,
);
type TemplateDraftRow = (
    i64,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
);
type TemplatePublishRow = (
    i64,
    i64,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
);

fn read_template_detail_conn(
    conn: &rusqlite::Connection,
    id: &str,
) -> anyhow::Result<Option<(Value, Vec<Value>)>> {
    let row: Option<TemplateDetailRow> = conn.query_row(
        "SELECT name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at FROM workflow_templates WHERE id=?1",
        params![id],
        |r| Ok((
            r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?,
        )),
    ).optional()?;
    let Some((
        name,
        description,
        category,
        tags_json,
        builtin,
        head_version,
        pub_spec,
        layout_js,
        draft_js,
        archived,
        use_count,
        last_used_at,
        created_at,
        updated_at,
    )) = row
    else {
        return Ok(None);
    };
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    let published_spec: Value = pub_spec
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let layout: Value = serde_json::from_str(&layout_js).unwrap_or_else(|_| json!({}));
    let draft: Value = draft_js
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let has_draft = !draft.is_null();
    let versions = read_versions_meta_conn(conn, id, 20, 0)?;
    let template = json!({
        "id": id, "name": name, "description": description, "category": category, "tags": tags,
        "builtin": builtin != 0, "headVersion": head_version,
        "publishedSpec": published_spec, "layout": layout, "draft": draft, "hasDraft": has_draft,
        "archived": archived != 0, "useCount": use_count, "lastUsedAt": last_used_at,
        "createdAt": created_at, "updatedAt": updated_at,
    });
    Ok(Some((template, versions)))
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl Store {
    pub(crate) async fn seed_builtin_templates(&self) -> RpcResult<usize> {
        let seeds = builtin_template_seeds();
        self.tx(move |conn, _hub| -> anyhow::Result<usize> {
            let tx = conn.transaction()?;
            let mut inserted = 0usize;
            let base_now = now_ms();
            for (s_idx, s) in seeds.iter().enumerate() {
                let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM workflow_templates WHERE id=?1)", params![s.id], |r| r.get::<_, i64>(0))? != 0;
                if exists { continue; }
                let spec = canonical_template_spec(s.spec.clone());
                validate_dag(&spec).map_err(|e| anyhow::anyhow!("内置模板 {} 拓扑非法: {}", s.id, e))?;
                let spec_js = serde_json::to_string(&spec)?;
                let layout = complete_layout(None, &spec);
                let layout_js = layout.to_string();
                let tags_js = serde_json::to_string(&s.tags)?;
                let now = base_now + (seeds.len() as i64 - s_idx as i64);
                tx.execute(
                    "INSERT INTO workflow_templates(id, name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at) \
                     VALUES(?1,?2,?3,?4,?5,1,1,?6,?7,NULL,0,0,0,?8,?8)",
                    params![s.id, s.name, s.description, s.category, tags_js, spec_js, layout_js, now],
                )?;
                tx.execute(
                    "INSERT INTO workflow_template_versions(template_id, version, spec_json, layout_json, note, created_at) VALUES(?1,1,?2,?3,?4,?5)",
                    params![s.id, spec_js, layout_js, s.note, now],
                )?;
                inserted += 1;
            }
            tx.commit()?;
            Ok(inserted)
        }).await
    }

    pub(crate) async fn list_templates(
        &self,
        category: Option<String>,
        query: Option<String>,
        include_archived: bool,
        limit: i64,
        offset: i64,
    ) -> RpcResult<Value> {
        self.db.read(move |conn| -> anyhow::Result<Value> {
            let mut conds: Vec<String> = Vec::new();
            let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            if !include_archived {
                conds.push("archived = 0".into());
            }
            if let Some(c) = category.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
                binds.push(Box::new(c.to_string()));
                conds.push(format!("category = ?{}", binds.len()));
            }
            if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let pat = format!("%{}%", escape_like(&truncate_chars(q, 120)));
                let n1 = binds.len() + 1;
                let n2 = n1 + 1;
                let n3 = n1 + 2;
                binds.push(Box::new(pat.clone()));
                binds.push(Box::new(pat.clone()));
                binds.push(Box::new(pat));
                conds.push(format!("(name LIKE ?{} ESCAPE '\\' OR description LIKE ?{} ESCAPE '\\' OR tags_json LIKE ?{} ESCAPE '\\')", n1, n2, n3));
            }
            let where_sql = if conds.is_empty() { String::new() } else { format!(" WHERE {}", conds.join(" AND ")) };
            let count_sql = format!("SELECT COUNT(*) FROM workflow_templates{}", where_sql);
            let total: i64 = {
                let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
                conn.query_row(&count_sql, refs.as_slice(), |r| r.get(0))?
            };
            let lim = limit.clamp(1, 200);
            let off = offset.max(0);
            binds.push(Box::new(lim));
            let lim_idx = binds.len();
            binds.push(Box::new(off));
            let off_idx = binds.len();
            let sql = format!(
                "SELECT id, name, description, category, tags_json, builtin, head_version, \
                 COALESCE(json_array_length(json_extract(published_spec_json, '$.nodes')), COALESCE(json_array_length(json_extract(draft_json, '$.spec.nodes')), 0)), \
                 (draft_json IS NOT NULL), archived, use_count, last_used_at, created_at, updated_at \
                 FROM workflow_templates{} ORDER BY updated_at DESC, id DESC LIMIT ?{} OFFSET ?{}",
                where_sql, lim_idx, off_idx
            );
            let mut stmt = conn.prepare(&sql)?;
            let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
            let rows = stmt.query_map(refs.as_slice(), |r| {
                let tj: String = r.get(4)?;
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "description": r.get::<_, String>(2)?,
                    "category": r.get::<_, String>(3)?, "tags": serde_json::from_str::<Vec<String>>(&tj).unwrap_or_default(),
                    "builtin": r.get::<_, i64>(5)? != 0, "headVersion": r.get::<_, i64>(6)?, "nodeCount": r.get::<_, i64>(7)?,
                    "hasDraft": r.get::<_, i64>(8)? != 0, "archived": r.get::<_, i64>(9)? != 0, "useCount": r.get::<_, i64>(10)?,
                    "lastUsedAt": r.get::<_, i64>(11)?, "createdAt": r.get::<_, i64>(12)?, "updatedAt": r.get::<_, i64>(13)?,
                }))
            })?;
            let mut list = Vec::new();
            for r in rows { list.push(r?); }
            Ok(json!({ "templates": list, "total": total }))
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn get_template(&self, id: &str) -> RpcResult<Option<Value>> {
        let id_c = id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Option<Value>> {
                Ok(read_template_detail_conn(conn, &id_c)?.map(
                    |(template, versions)| json!({ "template": template, "versions": versions }),
                ))
            })
            .await
            .map_err(RpcError::internal)
    }

    pub(crate) async fn create_template(&self, input: TemplateInput) -> RpcResult<Value> {
        self.tx(move |conn, _hub| -> anyhow::Result<Value> {
            let tx = conn.transaction()?;
            let name_raw = input.name.clone().or_else(|| input.spec.as_ref().and_then(|s| s.name.clone())).unwrap_or_default();
            let name = truncate_chars(name_raw.trim(), 120).to_string();
            if name.is_empty() {
                return Err(anyhow::anyhow!("INVALID_INPUT:模板名称 name 不能为空"));
            }
            let spec_raw = input.spec.clone().ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:模板图定义 spec 不能为空"))?;
            let spec = canonical_template_spec(spec_raw);
            validate_dag(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
            let publish = input.publish.unwrap_or(true);
            if publish {
                preflight_template_errors(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
            }

            let id = input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or_else(|| new_id("wft"));
            if !clean_template_id(&id) {
                return Err(anyhow::anyhow!("INVALID_INPUT:模板 id 非法（仅允许 1..=80 位字母、数字与 _.-）: {}", id));
            }
            if id.starts_with("wft-builtin-") {
                return Err(anyhow::anyhow!("INVALID_INPUT:不能使用内置模板 id 前缀 wft-builtin-"));
            }
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM workflow_templates WHERE id=?1)", params![id], |r| r.get::<_, i64>(0))? != 0;
            if exists {
                return Err(anyhow::anyhow!("VERSION_CONFLICT:模板 id 已存在，请更换名称/id 或使用发布新版本: {}", id));
            }

            let description = truncate_chars(input.description.as_deref().unwrap_or("").trim(), 2000).to_string();
            let category = clean_category(input.category.as_deref());
            let tags = clean_tags(&input.tags);
            let tags_js = serde_json::to_string(&tags)?;
            let layout = complete_layout(input.layout.as_ref(), &spec);
            let layout_js = layout.to_string();
            let spec_js = serde_json::to_string(&spec)?;
            let now = now_ms();

            if publish {
                let note = input.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_chars(s, 300).to_string()).unwrap_or_else(|| "初始版本 v1".to_string());
                tx.execute(
                    "INSERT INTO workflow_templates(id, name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at) \
                     VALUES(?1,?2,?3,?4,?5,0,1,?6,?7,NULL,0,0,0,?8,?8)",
                    params![id, name, description, category, tags_js, spec_js, layout_js, now],
                )?;
                tx.execute(
                    "INSERT INTO workflow_template_versions(template_id, version, spec_json, layout_json, note, created_at) VALUES(?1,1,?2,?3,?4,?5)",
                    params![id, spec_js, layout_js, note, now],
                )?;
            } else {
                let draft = json!({
                    "spec": spec, "layout": layout, "name": name, "description": description, "category": category, "tags": tags,
                    "baseVersion": 0, "savedAt": now,
                });
                tx.execute(
                    "INSERT INTO workflow_templates(id, name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at) \
                     VALUES(?1,?2,?3,?4,?5,0,0,NULL,?6,?7,0,0,0,?8,?8)",
                    params![id, name, description, category, tags_js, layout_js, draft.to_string(), now],
                )?;
            }
            tx.commit()?;
            let detail = read_template_detail_conn(conn, &id)?.ok_or_else(|| anyhow::anyhow!("INTERNAL:template disappeared after insert"))?;
            Ok(json!({ "template": detail.0, "versions": detail.1 }))
        }).await
    }

    pub(crate) async fn save_template_draft(&self, input: TemplateInput) -> RpcResult<Value> {
        let id = input
            .resolved_id()
            .ok_or_else(|| RpcError::invalid("模板 id 不能为空"))?;
        self.tx(move |conn, _hub| -> anyhow::Result<Value> {
            let tx = conn.transaction()?;
            let row: Option<TemplateDraftRow> = tx.query_row(
                "SELECT builtin, head_version, name, description, category, tags_json, draft_json, updated_at FROM workflow_templates WHERE id=?1",
                params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            ).optional()?;
            let Some((builtin, head_version, cur_name, cur_desc, cur_cat, cur_tags, cur_draft, cur_updated)) = row else {
                return Err(anyhow::anyhow!("NOT_FOUND:模板不存在: {}", id));
            };
            if builtin != 0 {
                return Err(anyhow::anyhow!("INVALID_INPUT:内置模板为只读基准，请使用「另存为我的模板」（workflow.createTemplate）保存修改"));
            }
            let force = input.force.unwrap_or(false);
            if !force
                && let Some(exp) = input.expected_updated_at
                    && exp != cur_updated {
                        return Err(anyhow::Error::new(workstation_domain::DomainError::DraftVersionConflict { expected: exp, actual: cur_updated }));
                    }
            let spec = canonical_template_spec(input.spec.clone().ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:草稿 spec 不能为空"))?);
            let draft_parsed: Value = cur_draft.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
            let name = input.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_chars(s, 120).to_string())
                .unwrap_or(cur_name);
            let description = input.description.as_deref().map(|s| truncate_chars(s.trim(), 2000).to_string()).unwrap_or(cur_desc);
            let category = input.category.as_deref().map(|c| clean_category(Some(c))).unwrap_or(cur_cat);
            let tags = input.tags.as_ref().map(|t| clean_tags(&Some(t.clone()))).unwrap_or_else(|| serde_json::from_str(&cur_tags).unwrap_or_default());
            let layout = complete_layout(input.layout.as_ref().or_else(|| draft_parsed.get("layout")), &spec);
            let now = now_ms().max(cur_updated + 1);
            let draft = json!({
                "spec": spec, "layout": layout, "name": name, "description": description, "category": category, "tags": tags,
                "baseVersion": head_version, "savedAt": now,
            });
            let tags_js = serde_json::to_string(&tags)?;
            tx.execute(
                "UPDATE workflow_templates SET name=?1, description=?2, category=?3, tags_json=?4, draft_json=?5, updated_at=?6 WHERE id=?7",
                params![name, description, category, tags_js, draft.to_string(), now, id],
            )?;
            tx.commit()?;
            Ok(json!({
                "id": id, "savedAt": now, "updatedAt": now, "headVersion": head_version, "hasDraft": true,
                "draft": draft,
            }))
        }).await
    }

    pub(crate) async fn publish_template(&self, input: TemplateInput) -> RpcResult<Value> {
        let id = input
            .resolved_id()
            .ok_or_else(|| RpcError::invalid("模板 id 不能为空"))?;
        self.tx(move |conn, _hub| -> anyhow::Result<Value> {
            let tx = conn.transaction()?;
            let row: Option<TemplatePublishRow> = tx.query_row(
                "SELECT builtin, head_version, name, description, category, tags_json, layout_json, draft_json, updated_at FROM workflow_templates WHERE id=?1",
                params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            ).optional()?;
            let Some((builtin, head_version, cur_name, cur_desc, cur_cat, cur_tags, cur_layout_js, cur_draft, cur_updated)) = row else {
                return Err(anyhow::anyhow!("NOT_FOUND:模板不存在: {}", id));
            };
            if builtin != 0 {
                return Err(anyhow::anyhow!("INVALID_INPUT:内置模板为只读基准，不能发布新版本；请使用「另存为我的模板」"));
            }
            let force = input.force.unwrap_or(false);
            if !force
                && let Some(exp) = input.expected_head_version
                    && exp != head_version {
                        return Err(anyhow::Error::new(workstation_domain::DomainError::VersionConflict { expected: exp, actual: head_version }));
                    }
            let draft_v: Value = cur_draft.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
            let spec_src = input.spec.clone()
                .or_else(|| draft_v.get("spec").cloned().and_then(|v| serde_json::from_value(v).ok()))
                .ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:没有可发布的图定义（spec 为空且无草稿）"))?;
            let mut spec = canonical_template_spec(spec_src);
            spec.name = Some(input.name.clone().map(|n| n.trim().to_string()).filter(|s| !s.is_empty())
                .or_else(|| draft_v.get("name").and_then(Value::as_str).map(|s| s.to_string()))
                .unwrap_or(spec.name.unwrap_or_else(|| cur_name.clone())));
            validate_dag(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
            let validation = preflight_template_errors(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;

            let layout_in = input.layout.clone().or_else(|| draft_v.get("layout").cloned());
            let cur_layout_val: Value = serde_json::from_str(&cur_layout_js).unwrap_or_else(|_| json!({}));
            let layout = complete_layout(layout_in.as_ref().or(Some(&cur_layout_val)), &spec);
            let layout_js = layout.to_string();
            let spec_js = serde_json::to_string(&spec)?;
            let version = head_version + 1;
            let now = now_ms().max(cur_updated + 1);

            let name = input.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_chars(s, 120).to_string())
                .unwrap_or_else(|| draft_v.get("name").and_then(Value::as_str).map(|s| s.to_string()).unwrap_or(cur_name));
            let description = input.description.as_deref().map(|s| truncate_chars(s.trim(), 2000).to_string())
                .unwrap_or_else(|| draft_v.get("description").and_then(Value::as_str).map(|s| s.to_string()).unwrap_or(cur_desc));
            let category = input.category.as_deref().map(|c| clean_category(Some(c)))
                .unwrap_or_else(|| draft_v.get("category").and_then(Value::as_str).map(|s| clean_category(Some(s))).unwrap_or(cur_cat));
            let tags = input.tags.as_ref().map(|t| clean_tags(&Some(t.clone())))
                .unwrap_or_else(|| draft_v.get("tags").cloned().and_then(|v| serde_json::from_value::<Vec<String>>(v).ok()).unwrap_or_else(|| serde_json::from_str(&cur_tags).unwrap_or_default()));
            let tags_js = serde_json::to_string(&tags)?;
            let note = input.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate_chars(s, 300).to_string()).unwrap_or_else(|| format!("发布版本 v{}", version));

            tx.execute(
                "INSERT INTO workflow_template_versions(template_id, version, spec_json, layout_json, note, created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![id, version, spec_js, layout_js, note, now],
            )?;
            tx.execute(
                "UPDATE workflow_templates SET name=?1, description=?2, category=?3, tags_json=?4, head_version=?5, published_spec_json=?6, layout_json=?7, draft_json=NULL, updated_at=?8 WHERE id=?9",
                params![name, description, category, tags_js, version, spec_js, layout_js, now, id],
            )?;
            tx.execute(
                "DELETE FROM workflow_template_versions WHERE template_id=?1 AND version <= ?2",
                params![id, version - 50],
            )?;
            tx.commit()?;
            Ok(json!({
                "id": id, "version": version, "headVersion": version, "spec": spec, "layout": layout,
                "savedAt": now, "updatedAt": now, "note": note, "validation": validation,
            }))
        }).await
    }

    pub(crate) async fn rollback_template(
        &self,
        template_id: &str,
        version: i64,
        note: Option<String>,
        expected_head_version: Option<i64>,
    ) -> RpcResult<Value> {
        let row: Option<(String, String)> = self.db.read({
            let tid = template_id.to_string();
            move |conn| -> anyhow::Result<Option<(String, String)>> {
                Ok(conn.query_row(
                    "SELECT spec_json, layout_json FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                    params![tid, version], |r| Ok((r.get(0)?, r.get(1)?)),
                ).optional()?)
            }
        }).await.map_err(RpcError::internal)?;
        let Some((spec_js, layout_js)) = row else {
            return Err(RpcError::not_found(format!(
                "模板 {} 的版本 v{} 不存在或已超出 50 版保留窗口",
                template_id, version
            )));
        };
        let spec: WorkflowSpec = serde_json::from_str(&spec_js).map_err(|e| {
            RpcError::internal(format!("stored template version parse failed: {}", e))
        })?;
        let layout: Value = serde_json::from_str(&layout_js).unwrap_or_else(|_| json!({}));
        let n = note
            .map(|s| format!("回滚自 v{}（{}）", version, truncate_chars(&s, 120)))
            .unwrap_or_else(|| format!("回滚自 v{}", version));
        self.publish_template(TemplateInput {
            id: Some(template_id.to_string()),
            spec: Some(spec),
            layout: Some(layout),
            note: Some(n),
            expected_head_version,
            ..Default::default()
        })
        .await
    }

    pub(crate) async fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> RpcResult<Value> {
        let tid = template_id.to_string();
        let lim = limit.clamp(1, 50);
        let off = offset.max(0);
        self.db
            .read(move |conn| -> anyhow::Result<Value> {
                let total: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM workflow_template_versions WHERE template_id=?1",
                    params![tid],
                    |r| r.get(0),
                )?;
                let versions = read_versions_meta_conn(conn, &tid, lim, off)?;
                Ok(json!({ "templateId": tid, "versions": versions, "total": total }))
            })
            .await
            .map_err(RpcError::internal)
    }

    pub(crate) async fn get_template_version(
        &self,
        template_id: &str,
        version: i64,
    ) -> RpcResult<Option<Value>> {
        let tid = template_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<Value>> {
            let row: Option<(String, String, String, i64)> = conn.query_row(
                "SELECT spec_json, layout_json, note, created_at FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                params![tid, version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            ).optional()?;
            Ok(row.map(|(sj, lj, note, ts)| json!({
                "templateId": tid, "version": version,
                "spec": serde_json::from_str::<Value>(&sj).unwrap_or(Value::Null),
                "layout": serde_json::from_str::<Value>(&lj).unwrap_or_else(|_| json!({})),
                "note": note, "createdAt": ts,
            })))
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn archive_template(&self, id: &str, archived: bool) -> RpcResult<Value> {
        let id_c = id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Value> {
                let builtin: Option<i64> = conn
                    .query_row(
                        "SELECT builtin FROM workflow_templates WHERE id=?1",
                        params![id_c],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(b) = builtin else {
                    return Err(anyhow::anyhow!("NOT_FOUND:模板不存在: {}", id_c));
                };
                if b != 0 {
                    return Err(anyhow::anyhow!("INVALID_INPUT:内置模板不可归档"));
                }
                let now = now_ms();
                conn.execute(
                    "UPDATE workflow_templates SET archived=?1, updated_at=?2 WHERE id=?3",
                    params![if archived { 1 } else { 0 }, now, id_c],
                )?;
                Ok(json!({ "id": id_c, "archived": archived }))
            })
            .await
            .map_err(crate::store::map_anyhow_err)
    }

    pub(crate) async fn duplicate_template(
        &self,
        id: &str,
        name: Option<String>,
        version: Option<i64>,
    ) -> RpcResult<Value> {
        let id_c = id.to_string();
        let src = self
            .get_template(&id_c)
            .await?
            .ok_or_else(|| RpcError::not_found(format!("源模板不存在: {}", id_c)))?;
        let t = src.get("template").cloned().unwrap_or(Value::Null);
        let src_name = t
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("工作流模板");
        let mut spec_val = t.get("publishedSpec").cloned().unwrap_or(Value::Null);
        let mut layout_val = t.get("layout").cloned().unwrap_or(Value::Null);

        if let Some(v) = version {
            let vv = self
                .get_template_version(&id_c, v)
                .await?
                .ok_or_else(|| RpcError::not_found(format!("模板版本 v{} 不存在", v)))?;
            spec_val = vv.get("spec").cloned().unwrap_or(Value::Null);
            layout_val = vv.get("layout").cloned().unwrap_or(Value::Null);
        } else if spec_val.is_null()
            && let Some(d) = t.get("draft").filter(|d| !d.is_null())
        {
            spec_val = d.get("spec").cloned().unwrap_or(Value::Null);
            layout_val = d.get("layout").cloned().unwrap_or(Value::Null);
        }
        let spec: WorkflowSpec = serde_json::from_value(spec_val)
            .map_err(|e| RpcError::internal(format!("源模板 spec 解析失败: {}", e)))?;
        let layout: Value = layout_val;
        let new_name = name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{} 副本", src_name));
        let tags: Vec<String> = t
            .get("tags")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        self.create_template(TemplateInput {
            name: Some(new_name),
            description: t
                .get("description")
                .and_then(Value::as_str)
                .map(|s| format!("{}（另存自 {}）", s, id_c))
                .map(|s| truncate_chars(&s, 1900).to_string()),
            category: t
                .get("category")
                .and_then(Value::as_str)
                .map(|s| s.to_string()),
            tags: Some(tags),
            spec: Some(spec),
            layout: Some(layout),
            publish: Some(true),
            note: Some(format!("另存自模板 {}", id_c)),
            ..Default::default()
        })
        .await
    }

    pub(crate) async fn resolve_workflow_template_spec(
        &self,
        template_id: &str,
        version: Option<i64>,
    ) -> RpcResult<(WorkflowSpec, i64)> {
        let tid = template_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<(WorkflowSpec, i64)> {
            let row: Option<(i64, Option<String>, Option<String>, String)> = conn.query_row(
                "SELECT head_version, published_spec_json, draft_json, name FROM workflow_templates WHERE id=?1",
                params![tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            ).optional()?;
            let Some((head_version, pub_spec, _draft, name)) = row else {
                return Err(anyhow::anyhow!("NOT_FOUND:工作流模板不存在: {}", tid));
            };
            if let Some(v) = version {
                let spec_js: Option<String> = conn.query_row(
                    "SELECT spec_json FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                    params![tid, v], |r| r.get(0),
                ).optional()?;
                let sj = spec_js.ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:模板「{}」不存在版本 v{}", name, v))?;
                let spec: WorkflowSpec = serde_json::from_str(&sj).map_err(|e| anyhow::anyhow!("INTERNAL:模板版本 spec 解析失败: {}", e))?;
                return Ok((spec, v));
            }
            if head_version > 0
                && let Some(sj) = pub_spec {
                    let spec: WorkflowSpec = serde_json::from_str(&sj).map_err(|e| anyhow::anyhow!("INTERNAL:模板发布 spec 解析失败: {}", e))?;
                    return Ok((spec, head_version));
                }
            Err(anyhow::anyhow!("INVALID_INPUT:模板「{}」尚未发布任何版本，请先发布模板或在请求中显式传入 workflowSpec", name))
        }).await.map_err(crate::store::map_anyhow_err)
    }

    pub(crate) async fn touch_template_used(&self, template_id: &str) {
        let tid = template_id.to_string();
        let _ = self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("UPDATE workflow_templates SET use_count=use_count+1, last_used_at=?1 WHERE id=?2", params![now_ms(), tid])?;
            Ok(())
        }).await;
    }

    pub async fn record_initial_workflow_graph_version(
        &self,
        task_id: &str,
        spec: &WorkflowSpec,
        actor: &str,
        reason: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let sj = serde_json::to_string(spec).map_err(RpcError::internal)?;
        let actor_s = truncate_chars(actor, 120).to_string();
        let reason_s = truncate_chars(reason, 300).to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            let now = now_ms();
            conn.execute("UPDATE tasks SET workflow_graph_version=1 WHERE id=?1 AND workflow_graph_version < 1", params![tid])?;
            conn.execute(
                "INSERT INTO workflow_graph_versions(task_id, graph_version, previous_version, spec_json, ops_json, actor, reason, idempotency_key, created_at) VALUES(?1,1,1,?2,'[]',?3,?4,NULL,?5) \
                 ON CONFLICT(task_id, graph_version) DO NOTHING",
                params![tid, sj, actor_s, reason_s, now],
            )?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_workflow_graph_history(&self, task_id: &str, limit: i64) -> RpcResult<Value> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        self.db.read(move |conn| -> anyhow::Result<Value> {
            let cur_gv: i64 = conn.query_row("SELECT workflow_graph_version FROM tasks WHERE id=?1", params![tid], |r| r.get(0)).unwrap_or(1);
            let mut stmt = conn.prepare(
                "SELECT graph_version, previous_version, actor, reason, COALESCE(json_array_length(ops_json), 0), COALESCE(json_array_length(json_extract(spec_json, '$.nodes')), 0), created_at \
                 FROM workflow_graph_versions WHERE task_id=?1 ORDER BY graph_version DESC LIMIT ?2"
            )?;
            let rows = stmt.query_map(params![tid, lim], |r| {
                Ok(json!({
                    "graphVersion": r.get::<_, i64>(0)?, "previousVersion": r.get::<_, i64>(1)?,
                    "actor": r.get::<_, String>(2)?, "reason": r.get::<_, String>(3)?,
                    "opsCount": r.get::<_, i64>(4)?, "nodeCount": r.get::<_, i64>(5)?,
                    "createdAt": r.get::<_, i64>(6)?, "hasSnapshot": true,
                }))
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(json!({ "taskId": tid, "currentGraphVersion": cur_gv, "versions": out }))
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn get_workflow_graph_version_entry(
        &self,
        task_id: &str,
        graph_version: i64,
    ) -> RpcResult<Option<Value>> {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<Value>> {
            let row: Option<(i64, String, String, String, i64)> = conn.query_row(
                "SELECT previous_version, spec_json, actor, reason, created_at FROM workflow_graph_versions WHERE task_id=?1 AND graph_version=?2",
                params![tid, graph_version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            ).optional()?;
            Ok(row.map(|(prev, sj, actor, reason, ts)| json!({
                "taskId": tid, "graphVersion": graph_version, "previousVersion": prev,
                "spec": serde_json::from_str::<Value>(&sj).unwrap_or(Value::Null),
                "actor": actor, "reason": reason, "createdAt": ts,
            })))
        }).await.map_err(RpcError::internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_seeds_are_valid_and_error_free() {
        let seeds = builtin_template_seeds();
        assert_eq!(seeds.len(), 6);
        let mut ids = std::collections::HashSet::new();
        for s in &seeds {
            assert!(ids.insert(s.id), "unique seed id {}", s.id);
            assert!(validate_dag(&s.spec).is_ok(), "seed {} dag invalid", s.id);
            let pre = preflight_template_errors(&s.spec);
            assert!(
                pre.is_ok(),
                "seed {} preflight failed: {:?}",
                s.id,
                pre.err()
            );
        }
    }

    #[test]
    fn complete_layout_preserves_user_pos_fills_missing_and_drops_stale() {
        let spec = build_spec(
            "T",
            2,
            vec![
                json!({ "id": "a", "title": "A", "kind": "command", "command": "true" }),
                json!({ "id": "b", "title": "B", "kind": "command", "command": "true", "dependsOn": ["a"] }),
                json!({ "id": "c", "title": "C", "kind": "command", "command": "true", "dependsOn": ["b"] }),
            ],
        );
        let input = json!({ "nodes": { "a": { "x": 500.0, "y": 600.0 }, "stale": { "x": 1, "y": 2 } }, "zoom": 99.0 });
        let out = complete_layout(Some(&input), &spec);
        assert_eq!(out["nodes"]["a"]["x"], 500.0);
        assert_eq!(out["nodes"]["a"]["y"], 600.0);
        assert!(
            out["nodes"].get("stale").is_none(),
            "stale node layout key must be dropped"
        );
        assert!(out["nodes"].get("b").is_some() && out["nodes"].get("c").is_some());
        assert_eq!(out["zoom"], 2.0, "zoom clamped to upper bound 2.0");
    }
}
