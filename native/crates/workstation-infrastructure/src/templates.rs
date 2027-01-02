use crate::db::Db;
use crate::outbox::now_ms;
use crate::util::{map_repo_anyhow, new_id};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::sync::Arc;
use workstation_application::workflow_policy::{complete_layout, preflight_template_errors};
use workstation_application::{AppError, BoxFuture, TemplateGateway, TemplateRepository};
use workstation_domain::model::truncate_chars;
use workstation_domain::{DomainError, WorkflowSpec, validate_dag};
use workstation_protocol::{TemplateInput, TemplateSeedOwned};

fn clean_tags(tags: &Option<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(list) = tags {
        for t in list {
            let s = truncate_chars(t.trim(), 24);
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
    truncate_chars(c, 32)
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

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn read_versions_meta_conn(
    conn: &Connection,
    template_id: &str,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT version, note, created_at, COALESCE(json_array_length(json_extract(spec_json, '$.nodes')), 0) \
         FROM workflow_template_versions WHERE template_id=?1 ORDER BY version DESC LIMIT ?2 OFFSET ?3",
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
    conn: &Connection,
    id: &str,
) -> anyhow::Result<Option<(Value, Vec<Value>)>> {
    let row: Option<TemplateDetailRow> = conn
        .query_row(
            "SELECT name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at FROM workflow_templates WHERE id=?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                ))
            },
        )
        .optional()?;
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
        "id": id,
        "name": name,
        "description": description,
        "category": category,
        "tags": tags,
        "builtin": builtin != 0,
        "headVersion": head_version,
        "publishedSpec": published_spec,
        "layout": layout,
        "draft": draft,
        "hasDraft": has_draft,
        "archived": archived != 0,
        "useCount": use_count,
        "lastUsedAt": last_used_at,
        "createdAt": created_at,
        "updatedAt": updated_at,
    });
    Ok(Some((template, versions)))
}

pub struct SqliteTemplateRepo {
    pub db: Db,
}

impl SqliteTemplateRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl TemplateGateway for SqliteTemplateRepo {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<Value> {
                let tx = conn.transaction()?;
                let name_raw = input
                    .name
                    .clone()
                    .or_else(|| input.spec.as_ref().and_then(|s| s.name.clone()))
                    .unwrap_or_default();
                let name = truncate_chars(name_raw.trim(), 120);
                if name.is_empty() {
                    return Err(anyhow::anyhow!("INVALID_INPUT:模板名称 name 不能为空"));
                }
                let spec_raw = input
                    .spec
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:模板图定义 spec 不能为空"))?;
                let spec = canonical_template_spec(spec_raw);
                validate_dag(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
                let publish = input.publish.unwrap_or(true);
                if publish {
                    preflight_template_errors(&spec)
                        .map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
                }

                let id = input
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| new_id("wft"));
                if !clean_template_id(&id) {
                    return Err(anyhow::anyhow!(
                        "INVALID_INPUT:模板 id 非法（仅允许 1..=80 位字母、数字与 _.-）: {}",
                        id
                    ));
                }
                if id.starts_with("wft-builtin-") {
                    return Err(anyhow::anyhow!(
                        "INVALID_INPUT:不能使用内置模板 id 前缀 wft-builtin-"
                    ));
                }
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM workflow_templates WHERE id=?1)",
                    params![id],
                    |r| r.get::<_, i64>(0),
                )? != 0;
                if exists {
                    return Err(anyhow::anyhow!(
                        "VERSION_CONFLICT:模板 id 已存在，请更换名称/id 或使用发布新版本: {}",
                        id
                    ));
                }

                let description =
                    truncate_chars(input.description.as_deref().unwrap_or("").trim(), 2000);
                let category = clean_category(input.category.as_deref());
                let tags = clean_tags(&input.tags);
                let tags_js = serde_json::to_string(&tags)?;
                let layout = complete_layout(input.layout.as_ref(), &spec);
                let layout_js = layout.to_string();
                let spec_js = serde_json::to_string(&spec)?;
                let now = now_ms();

                if publish {
                    let note = input
                        .note
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| truncate_chars(s, 300))
                        .unwrap_or_else(|| "初始版本 v1".to_string());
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
                        "spec": spec,
                        "layout": layout,
                        "name": name,
                        "description": description,
                        "category": category,
                        "tags": tags,
                        "baseVersion": 0,
                        "savedAt": now,
                    });
                    tx.execute(
                        "INSERT INTO workflow_templates(id, name, description, category, tags_json, builtin, head_version, published_spec_json, layout_json, draft_json, archived, use_count, last_used_at, created_at, updated_at) \
                         VALUES(?1,?2,?3,?4,?5,0,0,NULL,?6,?7,0,0,0,?8,?8)",
                        params![id, name, description, category, tags_js, layout_js, draft.to_string(), now],
                    )?;
                }
                tx.commit()?;
                let detail = read_template_detail_conn(conn, &id)?
                    .ok_or_else(|| anyhow::anyhow!("INTERNAL:template disappeared after insert"))?;
                Ok(json!({ "template": detail.0, "versions": detail.1 }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        Box::pin(async move {
            let id = input
                .resolved_id()
                .ok_or_else(|| AppError::infra("INVALID_INPUT", "模板 id 不能为空", false))?;
            db.run(move |conn| -> anyhow::Result<Value> {
                let tx = conn.transaction()?;
                let row: Option<TemplateDraftRow> = tx
                    .query_row(
                        "SELECT builtin, head_version, name, description, category, tags_json, draft_json, updated_at FROM workflow_templates WHERE id=?1",
                        params![id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    builtin,
                    head_version,
                    cur_name,
                    cur_desc,
                    cur_cat,
                    cur_tags,
                    cur_draft,
                    cur_updated,
                )) = row
                else {
                    return Err(anyhow::anyhow!("NOT_FOUND:模板不存在: {}", id));
                };
                if builtin != 0 {
                    return Err(anyhow::anyhow!(
                        "INVALID_INPUT:内置模板为只读基准，请使用「另存为我的模板」（workflow.createTemplate）保存修改"
                    ));
                }
                let force = input.force.unwrap_or(false);
                if !force
                    && let Some(exp) = input.expected_updated_at
                    && exp != cur_updated
                {
                    return Err(anyhow::Error::new(DomainError::DraftVersionConflict {
                        expected: exp,
                        actual: cur_updated,
                    }));
                }
                let spec = canonical_template_spec(
                    input
                        .spec
                        .clone()
                        .ok_or_else(|| anyhow::anyhow!("INVALID_INPUT:草稿 spec 不能为空"))?,
                );
                let draft_parsed: Value = cur_draft
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                let name = input
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 120))
                    .unwrap_or(cur_name);
                let description = input
                    .description
                    .as_deref()
                    .map(|s| truncate_chars(s.trim(), 2000))
                    .unwrap_or(cur_desc);
                let category = input
                    .category
                    .as_deref()
                    .map(|c| clean_category(Some(c)))
                    .unwrap_or(cur_cat);
                let tags = input
                    .tags
                    .as_ref()
                    .map(|t| clean_tags(&Some(t.clone())))
                    .unwrap_or_else(|| serde_json::from_str(&cur_tags).unwrap_or_default());
                let layout = complete_layout(
                    input.layout.as_ref().or_else(|| draft_parsed.get("layout")),
                    &spec,
                );
                let now = now_ms().max(cur_updated + 1);
                let draft = json!({
                    "spec": spec,
                    "layout": layout,
                    "name": name,
                    "description": description,
                    "category": category,
                    "tags": tags,
                    "baseVersion": head_version,
                    "savedAt": now,
                });
                let tags_js = serde_json::to_string(&tags)?;
                tx.execute(
                    "UPDATE workflow_templates SET name=?1, description=?2, category=?3, tags_json=?4, draft_json=?5, updated_at=?6 WHERE id=?7",
                    params![name, description, category, tags_js, draft.to_string(), now, id],
                )?;
                tx.commit()?;
                Ok(json!({
                    "id": id,
                    "savedAt": now,
                    "updatedAt": now,
                    "headVersion": head_version,
                    "hasDraft": true,
                    "draft": draft,
                }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        Box::pin(async move {
            let id = input
                .resolved_id()
                .ok_or_else(|| AppError::infra("INVALID_INPUT", "模板 id 不能为空", false))?;
            db.run(move |conn| -> anyhow::Result<Value> {
                let tx = conn.transaction()?;
                let row: Option<TemplatePublishRow> = tx
                    .query_row(
                        "SELECT builtin, head_version, name, description, category, tags_json, layout_json, draft_json, updated_at FROM workflow_templates WHERE id=?1",
                        params![id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    builtin,
                    head_version,
                    cur_name,
                    cur_desc,
                    cur_cat,
                    cur_tags,
                    cur_layout_js,
                    cur_draft,
                    cur_updated,
                )) = row
                else {
                    return Err(anyhow::anyhow!("NOT_FOUND:模板不存在: {}", id));
                };
                if builtin != 0 {
                    return Err(anyhow::anyhow!(
                        "INVALID_INPUT:内置模板为只读基准，不能发布新版本；请使用「另存为我的模板」"
                    ));
                }
                let force = input.force.unwrap_or(false);
                if !force
                    && let Some(exp) = input.expected_head_version
                    && exp != head_version
                {
                    return Err(anyhow::Error::new(DomainError::VersionConflict {
                        expected: exp,
                        actual: head_version,
                    }));
                }
                let draft_v: Value = cur_draft
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                let spec_src = input
                    .spec
                    .clone()
                    .or_else(|| {
                        draft_v
                            .get("spec")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok())
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("INVALID_INPUT:没有可发布的图定义（spec 为空且无草稿）")
                    })?;
                let mut spec = canonical_template_spec(spec_src);
                spec.name = Some(
                    input
                        .name
                        .clone()
                        .map(|n| n.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            draft_v
                                .get("name")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                        })
                        .unwrap_or(spec.name.unwrap_or_else(|| cur_name.clone())),
                );
                validate_dag(&spec).map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;
                let validation = preflight_template_errors(&spec)
                    .map_err(|e| anyhow::anyhow!("INVALID_INPUT:{}", e))?;

                let layout_in = input
                    .layout
                    .clone()
                    .or_else(|| draft_v.get("layout").cloned());
                let cur_layout_val: Value =
                    serde_json::from_str(&cur_layout_js).unwrap_or_else(|_| json!({}));
                let layout = complete_layout(layout_in.as_ref().or(Some(&cur_layout_val)), &spec);
                let layout_js = layout.to_string();
                let spec_js = serde_json::to_string(&spec)?;
                let version = head_version + 1;
                let now = now_ms().max(cur_updated + 1);

                let name = input
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 120))
                    .unwrap_or_else(|| {
                        draft_v
                            .get("name")
                            .and_then(Value::as_str)
                            .map(|s| s.to_string())
                            .unwrap_or(cur_name)
                    });
                let description = input
                    .description
                    .as_deref()
                    .map(|s| truncate_chars(s.trim(), 2000))
                    .unwrap_or_else(|| {
                        draft_v
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|s| s.to_string())
                            .unwrap_or(cur_desc)
                    });
                let category = input
                    .category
                    .as_deref()
                    .map(|c| clean_category(Some(c)))
                    .unwrap_or_else(|| {
                        draft_v
                            .get("category")
                            .and_then(Value::as_str)
                            .map(|s| clean_category(Some(s)))
                            .unwrap_or(cur_cat)
                    });
                let tags = input
                    .tags
                    .as_ref()
                    .map(|t| clean_tags(&Some(t.clone())))
                    .unwrap_or_else(|| {
                        draft_v
                            .get("tags")
                            .cloned()
                            .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                            .unwrap_or_else(|| serde_json::from_str(&cur_tags).unwrap_or_default())
                    });
                let tags_js = serde_json::to_string(&tags)?;
                let note = input
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 300))
                    .unwrap_or_else(|| format!("发布版本 v{}", version));

                tx.execute(
                    "INSERT INTO workflow_template_versions(template_id, version, spec_json, layout_json, note, created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![id, version, spec_js, layout_js, note, now],
                )?;
                tx.execute(
                    "UPDATE workflow_templates SET name=?1, description=?2, category=?3, tags_json=?4, head_version=?5, published_spec_json=?6, layout_json=?7, draft_json=NULL, updated_at=?8 WHERE id=?9",
                    params![
                        name,
                        description,
                        category,
                        tags_js,
                        version,
                        spec_js,
                        layout_js,
                        now,
                        id
                    ],
                )?;
                tx.execute(
                    "DELETE FROM workflow_template_versions WHERE template_id=?1 AND version <= ?2",
                    params![id, version - 50],
                )?;
                tx.commit()?;
                Ok(json!({
                    "id": id,
                    "version": version,
                    "headVersion": version,
                    "spec": spec,
                    "layout": layout,
                    "savedAt": now,
                    "updatedAt": now,
                    "note": note,
                    "validation": validation,
                }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        Box::pin(async move {
            let template_id = input
                .resolved_id()
                .ok_or_else(|| AppError::infra("INVALID_INPUT", "模板 id 不能为空", false))?;
            let version = input.version.ok_or_else(|| {
                AppError::infra("INVALID_INPUT", "回滚目标 version 不能为空", false)
            })?;
            let tid = template_id.clone();
            let row: Option<(String, String)> = db
                .read(move |conn| -> anyhow::Result<Option<(String, String)>> {
                    Ok(conn
                        .query_row(
                            "SELECT spec_json, layout_json FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                            params![tid, version],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?)
                })
                .await
                .map_err(map_repo_anyhow)?;
            let Some((spec_js, layout_js)) = row else {
                return Err(AppError::infra(
                    "NOT_FOUND",
                    format!(
                        "模板 {} 的版本 v{} 不存在或已超出 50 版保留窗口",
                        template_id, version
                    ),
                    false,
                ));
            };
            let spec: WorkflowSpec = serde_json::from_str(&spec_js).map_err(|e| {
                AppError::infra(
                    "INTERNAL_ERROR",
                    format!("stored template version parse failed: {}", e),
                    false,
                )
            })?;
            let layout: Value = serde_json::from_str(&layout_js).unwrap_or_else(|_| json!({}));
            let n = input
                .note
                .map(|s| format!("回滚自 v{}（{}）", version, truncate_chars(&s, 120)))
                .unwrap_or_else(|| format!("回滚自 v{}", version));
            self.publish_template(TemplateInput {
                id: Some(template_id),
                spec: Some(spec),
                layout: Some(layout),
                note: Some(n),
                expected_head_version: input.expected_head_version,
                ..Default::default()
            })
            .await
        })
    }
}

impl TemplateRepository for SqliteTemplateRepo {
    fn seed_builtin_templates(&self, seeds: Vec<TemplateSeedOwned>) -> BoxFuture<'_, usize> {
        let db = self.db.clone();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<usize> {
                let tx = conn.transaction()?;
                let mut inserted = 0usize;
                let base_now = now_ms();
                for (s_idx, s) in seeds.iter().enumerate() {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM workflow_templates WHERE id=?1)",
                        params![s.id],
                        |r| r.get::<_, i64>(0),
                    )? != 0;
                    if exists {
                        continue;
                    }
                    let spec = canonical_template_spec(s.spec.clone());
                    validate_dag(&spec)
                        .map_err(|e| anyhow::anyhow!("内置模板 {} 拓扑非法: {}", s.id, e))?;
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
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_templates(
        &self,
        category: Option<String>,
        query: Option<String>,
        include_archived: bool,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Value> {
                let mut conds: Vec<String> = Vec::new();
                let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
                if !include_archived {
                    conds.push("archived = 0".into());
                }
                if let Some(c) = category
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "all")
                {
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
                    conds.push(format!(
                        "(name LIKE ?{} ESCAPE '\\' OR description LIKE ?{} ESCAPE '\\' OR tags_json LIKE ?{} ESCAPE '\\')",
                        n1, n2, n3
                    ));
                }
                let where_sql = if conds.is_empty() {
                    String::new()
                } else {
                    format!(" WHERE {}", conds.join(" AND "))
                };
                let count_sql = format!("SELECT COUNT(*) FROM workflow_templates{}", where_sql);
                let total: i64 = {
                    let refs: Vec<&dyn rusqlite::ToSql> =
                        binds.iter().map(|b| b.as_ref()).collect();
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
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "description": r.get::<_, String>(2)?,
                        "category": r.get::<_, String>(3)?,
                        "tags": serde_json::from_str::<Vec<String>>(&tj).unwrap_or_default(),
                        "builtin": r.get::<_, i64>(5)? != 0,
                        "headVersion": r.get::<_, i64>(6)?,
                        "nodeCount": r.get::<_, i64>(7)?,
                        "hasDraft": r.get::<_, i64>(8)? != 0,
                        "archived": r.get::<_, i64>(9)? != 0,
                        "useCount": r.get::<_, i64>(10)?,
                        "lastUsedAt": r.get::<_, i64>(11)?,
                        "createdAt": r.get::<_, i64>(12)?,
                        "updatedAt": r.get::<_, i64>(13)?,
                    }))
                })?;
                let mut list = Vec::new();
                for r in rows {
                    list.push(r?);
                }
                Ok(json!({ "templates": list, "total": total }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_template(&self, id: &str) -> BoxFuture<'_, Option<Value>> {
        let db = self.db.clone();
        let id_c = id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<Value>> {
                Ok(read_template_detail_conn(conn, &id_c)?.map(
                    |(template, versions)| json!({ "template": template, "versions": versions }),
                ))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        let tid = template_id.to_string();
        let lim = limit.clamp(1, 50);
        let off = offset.max(0);
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Value> {
                let total: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM workflow_template_versions WHERE template_id=?1",
                    params![tid],
                    |r| r.get(0),
                )?;
                let versions = read_versions_meta_conn(conn, &tid, lim, off)?;
                Ok(json!({ "templateId": tid, "versions": versions, "total": total }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_template_version(
        &self,
        template_id: &str,
        version: i64,
    ) -> BoxFuture<'_, Option<Value>> {
        let db = self.db.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<Value>> {
                let row: Option<(String, String, String, i64)> = conn
                    .query_row(
                        "SELECT spec_json, layout_json, note, created_at FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                        params![tid, version],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                Ok(row.map(|(sj, lj, note, ts)| {
                    json!({
                        "templateId": tid,
                        "version": version,
                        "spec": serde_json::from_str::<Value>(&sj).unwrap_or(Value::Null),
                        "layout": serde_json::from_str::<Value>(&lj).unwrap_or_else(|_| json!({})),
                        "note": note,
                        "createdAt": ts,
                    })
                }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn archive_template(&self, id: &str, archived: bool) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        let id_c = id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<Value> {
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
            .map_err(map_repo_anyhow)
        })
    }

    fn resolve_workflow_template_spec(
        &self,
        template_id: &str,
        version: Option<i64>,
    ) -> BoxFuture<'_, (WorkflowSpec, i64)> {
        let db = self.db.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<(WorkflowSpec, i64)> {
                let row: Option<(i64, Option<String>, Option<String>, String)> = conn
                    .query_row(
                        "SELECT head_version, published_spec_json, draft_json, name FROM workflow_templates WHERE id=?1",
                        params![tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((head_version, pub_spec, _draft, name)) = row else {
                    return Err(anyhow::anyhow!("NOT_FOUND:工作流模板不存在: {}", tid));
                };
                if let Some(v) = version {
                    let spec_js: Option<String> = conn
                        .query_row(
                            "SELECT spec_json FROM workflow_template_versions WHERE template_id=?1 AND version=?2",
                            params![tid, v],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let sj = spec_js.ok_or_else(|| {
                        anyhow::anyhow!("INVALID_INPUT:模板「{}」不存在版本 v{}", name, v)
                    })?;
                    let spec: WorkflowSpec = serde_json::from_str(&sj).map_err(|e| {
                        anyhow::anyhow!("INTERNAL:模板版本 spec 解析失败: {}", e)
                    })?;
                    return Ok((spec, v));
                }
                if head_version > 0
                    && let Some(sj) = pub_spec
                {
                    let spec: WorkflowSpec = serde_json::from_str(&sj).map_err(|e| {
                        anyhow::anyhow!("INTERNAL:模板发布 spec 解析失败: {}", e)
                    })?;
                    return Ok((spec, head_version));
                }
                Err(anyhow::anyhow!(
                    "INVALID_INPUT:模板「{}」尚未发布任何版本，请先发布模板或在请求中显式传入 workflowSpec",
                    name
                ))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn touch_template_used(&self, template_id: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE workflow_templates SET use_count=use_count+1, last_used_at=?1 WHERE id=?2",
                    params![now_ms(), tid],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn record_initial_workflow_graph_version(
        &self,
        task_id: &str,
        spec: WorkflowSpec,
        actor: &str,
        reason: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let actor_s = truncate_chars(actor, 120);
        let reason_s = truncate_chars(reason, 300);
        Box::pin(async move {
            let sj = serde_json::to_string(&spec)
                .map_err(|e| AppError::infra("INTERNAL_ERROR", e.to_string(), false))?;
            db.run(move |conn| -> anyhow::Result<()> {
                let now = now_ms();
                conn.execute(
                    "UPDATE tasks SET workflow_graph_version=1 WHERE id=?1 AND workflow_graph_version < 1",
                    params![tid],
                )?;
                conn.execute(
                    "INSERT INTO workflow_graph_versions(task_id, graph_version, previous_version, spec_json, ops_json, actor, reason, idempotency_key, created_at) VALUES(?1,1,1,?2,'[]',?3,?4,NULL,?5) \
                     ON CONFLICT(task_id, graph_version) DO NOTHING",
                    params![tid, sj, actor_s, reason_s, now],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_workflow_graph_history(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Value> {
                let cur_gv: i64 = conn
                    .query_row(
                        "SELECT workflow_graph_version FROM tasks WHERE id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                let mut stmt = conn.prepare(
                    "SELECT graph_version, previous_version, actor, reason, COALESCE(json_array_length(ops_json), 0), COALESCE(json_array_length(json_extract(spec_json, '$.nodes')), 0), created_at \
                     FROM workflow_graph_versions WHERE task_id=?1 ORDER BY graph_version DESC LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![tid, lim], |r| {
                    Ok(json!({
                        "graphVersion": r.get::<_, i64>(0)?,
                        "previousVersion": r.get::<_, i64>(1)?,
                        "actor": r.get::<_, String>(2)?,
                        "reason": r.get::<_, String>(3)?,
                        "opsCount": r.get::<_, i64>(4)?,
                        "nodeCount": r.get::<_, i64>(5)?,
                        "createdAt": r.get::<_, i64>(6)?,
                        "hasSnapshot": true,
                    }))
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(json!({ "taskId": tid, "currentGraphVersion": cur_gv, "versions": out }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_graph_version_entry(
        &self,
        task_id: &str,
        graph_version: i64,
    ) -> BoxFuture<'_, Option<Value>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<Value>> {
                let row: Option<(i64, String, String, String, i64)> = conn
                    .query_row(
                        "SELECT previous_version, spec_json, actor, reason, created_at FROM workflow_graph_versions WHERE task_id=?1 AND graph_version=?2",
                        params![tid, graph_version],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?;
                Ok(row.map(|(prev, sj, actor, reason, ts)| {
                    json!({
                        "taskId": tid,
                        "graphVersion": graph_version,
                        "previousVersion": prev,
                        "spec": serde_json::from_str::<Value>(&sj).unwrap_or(Value::Null),
                        "actor": actor,
                        "reason": reason,
                        "createdAt": ts,
                    })
                }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}
