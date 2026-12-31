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
}
