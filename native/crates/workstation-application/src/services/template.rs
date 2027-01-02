use crate::error::AppError;
use crate::policy::{ActorContext, GraphMutationPolicy};
use crate::ports::TemplateGateway;
use crate::security_policy::reject_remote_workflow_spec_overrides;
use std::sync::Arc;
use workstation_domain::DomainError;
use workstation_protocol::{
    TemplateDraftSaveResponse, TemplateInput, TemplatePublishResponse,
    WorkflowTemplateDetailResponse,
};

pub struct TemplateAppService {
    pub gateway: Arc<dyn TemplateGateway>,
}

impl TemplateAppService {
    pub fn new(gateway: Arc<dyn TemplateGateway>) -> Self {
        Self { gateway }
    }

    pub async fn create_template(
        &self,
        input: TemplateInput,
    ) -> Result<WorkflowTemplateDetailResponse, AppError> {
        self.gateway.create_template(input).await
    }

    pub async fn save_draft(
        &self,
        input: TemplateInput,
        actor: &ActorContext,
    ) -> Result<TemplateDraftSaveResponse, AppError> {
        if input.force.unwrap_or(false) && !GraphMutationPolicy::for_actor(actor).allow_force_locked
        {
            return Err(DomainError::PolicyDenied {
                rule: "Agent/远程调用方不允许 force=true 强写覆盖他人模板草稿，请携带 expectedUpdatedAt 做 CAS 保存".to_string(),
            }.into());
        }
        if let Some(sp) = input.spec.as_ref() {
            reject_remote_workflow_spec_overrides(actor, sp)?;
        }
        self.gateway.save_draft(input).await
    }

    pub async fn publish_template(
        &self,
        input: TemplateInput,
        actor: &ActorContext,
    ) -> Result<TemplatePublishResponse, AppError> {
        if input.force.unwrap_or(false) && !GraphMutationPolicy::for_actor(actor).allow_force_locked
        {
            return Err(DomainError::PolicyDenied {
                rule: "Agent/远程调用方不允许 force=true 跳过 headVersion CAS 强发新版本"
                    .to_string(),
            }
            .into());
        }
        if let Some(sp) = input.spec.as_ref() {
            reject_remote_workflow_spec_overrides(actor, sp)?;
        }
        self.gateway.publish_template(input).await
    }

    pub async fn rollback_template(
        &self,
        input: TemplateInput,
    ) -> Result<TemplatePublishResponse, AppError> {
        if input.version.is_none() {
            return Err(DomainError::field_invalid("version", "version required").into());
        }
        if input.resolved_id().is_none() {
            return Err(DomainError::field_invalid("templateId", "templateId required").into());
        }
        self.gateway.rollback_template(input).await
    }
}
