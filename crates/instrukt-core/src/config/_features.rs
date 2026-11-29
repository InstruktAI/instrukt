//! Runtime capability requirements at module admission.
use super::RuntimeDeclaration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    StandingAgents,
    HistoryExtraction,
    TodoDispatch,
    RecurringTasks,
    AnomalyNotification,
    SessionStatus,
    LinkedSessionInput,
    WorktreeAttachment,
    /// Conversations through company connectors: a company home's declared
    /// connector gives them.
    Conversations,
    /// Guarded purge of long-quiet finished threads: a global retention window
    /// gives it.
    ThreadRetention,
}
impl Feature {
    pub fn name(self) -> &'static str {
        match self {
            Self::StandingAgents => "standing agents",
            Self::HistoryExtraction => "history extraction",
            Self::TodoDispatch => "todo dispatch",
            Self::RecurringTasks => "recurring tasks",
            Self::AnomalyNotification => "anomaly notification",
            Self::SessionStatus => "session status",
            Self::LinkedSessionInput => "linked-session input",
            Self::WorktreeAttachment => "worktree attachment",
            Self::Conversations => "conversations",
            Self::ThreadRetention => "thread retention",
        }
    }
    pub(crate) fn switched_on_by(module: &str) -> &'static [Self] {
        match module {
            "events" => &[Self::StandingAgents],
            "todos" => &[Self::TodoDispatch, Self::RecurringTasks],
            _ => &[],
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    MissingCapabilities {
        runtime: String,
        capabilities: Vec<&'static str>,
    },
}
impl Unavailable {
    pub fn describe(&self, features: &[Feature]) -> String {
        let names = features
            .iter()
            .map(|f| f.name())
            .collect::<Vec<_>>()
            .join(" and ");
        match self {
            Self::MissingCapabilities {
                runtime,
                capabilities,
            } => format!(
                "runtime `{runtime}` lacks {} required for {names}",
                capabilities.join(", ")
            ),
        }
    }
}
pub fn availability(runtime: &RuntimeDeclaration, features: &[Feature]) -> Option<Unavailable> {
    if features.is_empty() {
        return None;
    }
    let mut capabilities = Vec::new();
    for feature in features {
        let missing = match feature {
            Feature::StandingAgents => None,
            Feature::HistoryExtraction if !runtime.cold_text_source => Some("cold text source"),
            Feature::AnomalyNotification if !runtime.notify => Some("notification"),
            Feature::LinkedSessionInput if !runtime.link => Some("link"),
            Feature::WorktreeAttachment
                if !super::WorkflowCapability::WorktreeAttach.supported_by(runtime) =>
            {
                Some("worktree attachment")
            }
            Feature::ThreadRetention if !runtime.purges_threads => Some("guarded thread purge"),
            _ => None,
        };
        if let Some(missing) = missing
            && !capabilities.contains(&missing)
        {
            capabilities.push(missing);
        }
    }
    (!capabilities.is_empty()).then(|| Unavailable::MissingCapabilities {
        runtime: runtime.name().into(),
        capabilities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_requires_guarded_purge_without_inheriting_archive_permission() {
        crate::config::_runtime::install_fixture();
        let archive = crate::config::_runtime::runtime_declaration("t3").unwrap();
        assert_eq!(
            availability(archive, &[Feature::ThreadRetention]),
            Some(Unavailable::MissingCapabilities {
                runtime: "t3".into(),
                capabilities: vec!["guarded thread purge"]
            })
        );
        let purge = RuntimeDeclaration {
            archives_threads: false,
            purges_threads: true,
            ..*archive
        };
        assert_eq!(availability(&purge, &[Feature::ThreadRetention]), None);
    }
}
