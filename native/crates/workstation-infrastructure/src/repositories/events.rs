//! Event 便捷写入：载荷整形后走统一 Outbox 批次。

use super::SqliteRepositories;
use serde_json::json;
use workstation_application::{BoxFuture, OutboxEvent};
use workstation_domain::model::truncate_chars;
use workstation_protocol::EventEnvelope;

impl SqliteRepositories {
    pub fn emit_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: serde_json::Value,
    ) -> BoxFuture<'_, EventEnvelope> {
        let events = self.events.clone();
        let kind = kind.to_owned();
        Box::pin(async move {
            let batch = events
                .append_events_batch(
                    vec![OutboxEvent {
                        task_id,
                        run_id,
                        kind,
                        payload: payload.into(),
                    }],
                    true,
                )
                .await?;
            let [envelope] = batch.try_into().map_err(|_: Vec<EventEnvelope>| {
                workstation_application::AppError::internal("expected exactly one outbox envelope")
            })?;
            Ok(envelope)
        })
    }

    pub fn record_task_event(
        &self,
        task_id: &str,
        run_id: Option<String>,
        kind: &str,
        payload: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        let fut = self.emit_event(Some(task_id.to_string()), run_id, kind, payload);
        Box::pin(async move {
            let _ = fut.await;
            Ok(())
        })
    }

    pub fn record_prompt_sent(
        &self,
        task_id: &str,
        steered: bool,
        text: &str,
        attachments: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_sent",
            json!({
                "steered": steered,
                "preview": truncate_chars(text, 120),
                "attachments": attachments,
            }),
        )
    }

    pub fn record_agent_message(&self, task_id: &str, text: &str) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "agent_message",
            json!({ "text": truncate_chars(text, 4000) }),
        )
    }

    pub fn record_tool_started(
        &self,
        task_id: &str,
        id: &str,
        tool_name: &str,
        args: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "tool_started",
            json!({ "id": id, "toolName": tool_name, "args": args }),
        )
    }

    pub fn record_tool_finished(
        &self,
        task_id: &str,
        id: &str,
        tool_name: &str,
        is_error: bool,
        preview: &str,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "tool_finished",
            json!({ "id": id, "toolName": tool_name, "isError": is_error, "preview": preview }),
        )
    }

    pub fn record_prompt_submitted(
        &self,
        task_id: &str,
        text: &str,
        attachment_summary: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_submitted",
            json!({
                "text": truncate_chars(text, 500),
                "attachments": attachment_summary,
            }),
        )
    }

    pub fn record_prompt_queued(
        &self,
        task_id: &str,
        steer_id: &str,
        mode: &str,
        text: &str,
        attachments: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_queued",
            json!({
                "steerId": steer_id,
                "mode": mode,
                "preview": truncate_chars(text, 120),
                "attachments": attachments,
            }),
        )
    }

    pub fn record_attachment_error(
        &self,
        task_id: &str,
        run_id: &str,
        error: &str,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            Some(run_id.to_string()),
            "attachment_error",
            json!({ "error": error }),
        )
    }

    pub fn record_system_notice(
        &self,
        task_id: &str,
        kind: &str,
        message: &str,
        metadata: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "system_notice",
            json!({ "kind": kind, "message": message, "metadata": metadata }),
        )
    }
}
