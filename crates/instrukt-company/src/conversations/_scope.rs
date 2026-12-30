//! What one bound session serves: a conversation, a whole connector, or one
//! channel with all its threads.
use instrukt_core::config::SessionScope;

/// The `connected_conversations.session_scope` of a binding. A connector is
/// configured with a [`SessionScope`]; a channel's agent comes from its
/// `channel_agents` list instead (`project/instrukt/spec/feature/company/channel-agent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingScope {
    Conversation,
    Company,
    Channel,
}

impl From<SessionScope> for BindingScope {
    fn from(scope: SessionScope) -> Self {
        match scope {
            SessionScope::Conversation => Self::Conversation,
            SessionScope::Company => Self::Company,
        }
    }
}

impl BindingScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => SessionScope::Conversation.as_str(),
            Self::Company => SessionScope::Company.as_str(),
            Self::Channel => "channel",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Conversation, Self::Company, Self::Channel]
            .into_iter()
            .find(|scope| scope.as_str() == text)
    }
}
