#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorKind {
    LocalUser,
    Rollback,
    System,
    Agent,
    RemoteUser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorContext {
    pub actor_id: String,
    pub kind: ActorKind,
    pub scopes: Vec<String>,
}

impl ActorContext {
    pub fn from_actor_id(actor: &str) -> Self {
        let a = actor.trim();
        let kind = match a {
            "local-user" | "desktop-nsh-studio" | "desktop" | "studio-test" => ActorKind::LocalUser,
            "rollback" => ActorKind::Rollback,
            "system" | "workflow_engine" => ActorKind::System,
            s if s.starts_with("agent") || s.starts_with("acp") || s.starts_with("omp") => {
                ActorKind::Agent
            }
            s if s.starts_with("remote") => ActorKind::RemoteUser,
            _ => ActorKind::LocalUser,
        };
        Self {
            actor_id: a.to_string(),
            kind,
            scopes: Vec::new(),
        }
    }

    pub fn from_transport(
        principal: impl Into<String>,
        is_local_full: bool,
        scopes: Vec<String>,
    ) -> Self {
        Self {
            actor_id: principal.into(),
            kind: if is_local_full {
                ActorKind::LocalUser
            } else {
                ActorKind::RemoteUser
            },
            scopes,
        }
    }

    pub fn with_requested_actor(&self, requested: Option<&str>) -> Self {
        if self.kind == ActorKind::RemoteUser {
            return self.clone();
        }
        match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(req) => {
                let mut ctx = Self::from_actor_id(req);
                ctx.scopes = self.scopes.clone();
                ctx
            }
            None => self.clone(),
        }
    }

    pub fn is_remote(&self) -> bool {
        self.kind == ActorKind::RemoteUser
    }

    pub fn is_local_full(&self) -> bool {
        !self.is_remote()
    }

    pub fn has_scope(&self, required: &str) -> bool {
        if self.is_local_full() {
            return true;
        }
        self.has_explicit_scope(required)
    }

    pub fn has_explicit_scope(&self, required: &str) -> bool {
        self.scopes
            .iter()
            .any(|s| s == required || s == "local:all")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphMutationPolicy {
    pub allow_force_locked: bool,
    pub allow_force_unlocked_override: bool,
}

impl GraphMutationPolicy {
    pub fn for_actor(actor: &ActorContext) -> Self {
        match actor.kind {
            ActorKind::LocalUser | ActorKind::Rollback | ActorKind::System => Self {
                allow_force_locked: true,
                allow_force_unlocked_override: true,
            },
            ActorKind::Agent | ActorKind::RemoteUser => Self {
                allow_force_locked: false,
                allow_force_unlocked_override: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_actor_cannot_force_locked_nodes() {
        let agent = ActorContext::from_actor_id("agent-omp-1");
        let pol = GraphMutationPolicy::for_actor(&agent);
        assert!(!pol.allow_force_locked);
        let local = ActorContext::from_actor_id("desktop-nsh-studio");
        assert!(GraphMutationPolicy::for_actor(&local).allow_force_locked);
    }

    #[test]
    fn from_actor_id_classifies_all_branches_and_trims_whitespace() {
        let cases = [
            ("local-user", "local-user", ActorKind::LocalUser),
            (
                "desktop-nsh-studio",
                "desktop-nsh-studio",
                ActorKind::LocalUser,
            ),
            ("desktop", "desktop", ActorKind::LocalUser),
            ("studio-test", "studio-test", ActorKind::LocalUser),
            ("  rollback \n", "rollback", ActorKind::Rollback),
            ("\tsystem  ", "system", ActorKind::System),
            ("workflow_engine", "workflow_engine", ActorKind::System),
            ("agent", "agent", ActorKind::Agent),
            ("  agent-1  ", "agent-1", ActorKind::Agent),
            ("acp-v1", "acp-v1", ActorKind::Agent),
            ("omp-rpc", "omp-rpc", ActorKind::Agent),
            ("remote", "remote", ActorKind::RemoteUser),
            (
                "  remote-mobile-2 ",
                "remote-mobile-2",
                ActorKind::RemoteUser,
            ),
            ("  unknown-caller  ", "unknown-caller", ActorKind::LocalUser),
            ("   ", "", ActorKind::LocalUser),
        ];

        for (raw, expected_id, expected_kind) in cases {
            let ctx = ActorContext::from_actor_id(raw);
            assert_eq!(ctx.actor_id, expected_id, "actor_id mismatch for {raw:?}");
            assert_eq!(ctx.kind, expected_kind, "kind mismatch for {raw:?}");
            assert!(ctx.scopes.is_empty());
        }
    }

    #[test]
    fn graph_mutation_policy_permissions_match_actor_kind() {
        let privileged = [ActorKind::LocalUser, ActorKind::Rollback, ActorKind::System];
        for kind in privileged {
            let ctx = ActorContext {
                actor_id: "id".into(),
                kind,
                scopes: vec![],
            };
            let policy = GraphMutationPolicy::for_actor(&ctx);
            assert!(
                policy.allow_force_locked,
                "{kind:?} should allow force_locked"
            );
            assert!(
                policy.allow_force_unlocked_override,
                "{kind:?} should allow force_unlocked_override"
            );
        }

        let restricted = [ActorKind::Agent, ActorKind::RemoteUser];
        for kind in restricted {
            let ctx = ActorContext {
                actor_id: "id".into(),
                kind,
                scopes: vec![],
            };
            let policy = GraphMutationPolicy::for_actor(&ctx);
            assert!(
                !policy.allow_force_locked,
                "{kind:?} must not allow force_locked"
            );
            assert!(
                !policy.allow_force_unlocked_override,
                "{kind:?} must not allow force_unlocked_override"
            );
        }
    }
}
