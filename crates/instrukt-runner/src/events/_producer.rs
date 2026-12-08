//! Construction from typed producers, separated from received opaque facts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    DataField, EmissionContext, EnvelopeError, Event, EventDeclaration, EventEnvelope, EventHome,
    EventHomeOwner, EventRef, ReferenceKind, occurrence_id,
};

/// Producer-owned facts. The boundary adds computer, time, owner and caller;
/// callers may retain an explicitly supplied occurrence ID and causation.
#[derive(Debug, Clone)]
pub struct ProducerEvent {
    declaration: EventDeclaration,
    pub subject: EventRef,
    pub home: EventHome,
    pub data: Map<String, Value>,
    pub related: Vec<EventRef>,
    pub causationid: Option<String>,
    pub id: Option<String>,
}

impl ProducerEvent {
    pub fn new(
        declaration: EventDeclaration,
        subject: EventRef,
        home: EventHome,
        data: Map<String, Value>,
    ) -> Self {
        Self {
            declaration,
            subject,
            home,
            data,
            related: Vec::new(),
            causationid: None,
            id: None,
        }
    }

    /// `generated_id` is boundary-provided randomness or an occurrence key; it
    /// is consulted only when the producer supplied no ID.
    pub fn emit(
        self,
        context: &EmissionContext,
        generated_id: impl FnOnce() -> String,
    ) -> Result<EventEnvelope, EnvelopeError> {
        let mut envelope = EventEnvelope {
            id: self.id.unwrap_or_else(generated_id),
            event_type: self.declaration.name.clone(),
            source: context.source.clone(),
            subject: self.subject,
            time: context.time.try_into()?,
            data: self.data,
            home: self.home,
            home_owner: EventHomeOwner::None,
            related: self.related,
            causationid: self.causationid,
            extensions: BTreeMap::new(),
        };
        envelope.attach_context(context)?;
        self.declaration.validate_producer(&envelope)?;
        Ok(envelope)
    }
}

impl Event {
    /// Turn acquisition facts into a declaration-valid canonical envelope.
    /// The project slug qualifies local repository commits; an upstream commit
    /// additionally carries its remote identity.
    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        self.envelope_with_id(context, self.occurrence_id())
    }

    /// Like [`Event::envelope`], pinning the envelope's occurrence ID to `id`
    /// when log state scopes an occurrence to a later cycle (for example,
    /// `runner.ci_completed` re-emitted after an intervening `runner.candidate_held`).
    pub(crate) fn envelope_with_id(
        &self,
        context: &EmissionContext,
        id: String,
    ) -> Result<EventEnvelope, EnvelopeError> {
        let subject = match self {
            Self::UpstreamChanged {
                project,
                remote,
                r#ref,
                ..
            } => EventRef::new(
                ReferenceKind::RepositoryRef,
                &format!("{project}/{remote}/{ref}"),
            )?,

            Self::CiCompleted {
                project, candidate, ..
            } => EventRef::new(ReferenceKind::Commit, &format!("{project}/{candidate}"))?,
            Self::DependencyFailing { project, head, .. } => {
                EventRef::new(ReferenceKind::Commit, &format!("{project}/{head}"))?
            }
            Self::MainFailing { project, .. } => {
                EventRef::new(ReferenceKind::RepositoryRef, &format!("{project}/main"))?
            }
            Self::CandidateHeld { project, .. } => EventRef::new(
                ReferenceKind::RepositoryRef,
                &format!("{project}/origin/integrate"),
            )?,
            Self::WorkflowFinalized { todo, .. }
            | Self::AttentionExecutionStalled { todo, .. }
            | Self::AttentionInputWaiting { todo, .. }
            | Self::AttentionHoldPlaced { todo, .. }
            | Self::AttentionHoldReleased { todo, .. }
            | Self::AttentionAttemptsFailing { todo, .. }
            | Self::AttentionFleetQuiet { todo, .. }
            | Self::AttentionRaised { todo, .. } => {
                EventRef::new(ReferenceKind::Todo, todo.as_str())?
            }
            Self::ReviewNeeded {
                project,
                pull_request,
                ..
            } => review_subject(project, *pull_request)?,
            Self::ReviewDecisionNeeded {
                project, commit, ..
            } => EventRef::new(ReferenceKind::Commit, &format!("{project}/{commit}"))?,
            Self::ReviewInputReceived {
                project,
                pull_request,
                ..
            }
            | Self::ReviewSuccessorNeeded {
                project,
                pull_request,
                ..
            } => review_subject(project, Some(*pull_request))?,
            Self::ProposalApproved {
                project,
                pull_request,
                ..
            } => review_subject(project, Some(*pull_request))?,
            Self::WorktreeSubmitted {
                project, branch, ..
            } => EventRef::new(
                ReferenceKind::RepositoryRef,
                &format!("{project}/refs/heads/{branch}"),
            )?,
        };
        let Value::Object(mut data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "acquisition facts must be an object".into(),
            ));
        };
        data.remove("event");
        let mut producer = ProducerEvent::new(
            self.declaration(),
            subject,
            EventHome::Project(self.project().clone()),
            data,
        );
        if let Self::AttentionRaised { related, .. } = self {
            for todo in related {
                producer
                    .related
                    .push(EventRef::new(ReferenceKind::Todo, todo.as_str())?);
            }
        }
        if let Self::WorktreeSubmitted {
            session: Some(session),
            ..
        } = self
        {
            producer
                .related
                .push(EventRef::new(ReferenceKind::Session, &session.to_string())?);
        }
        if let Self::ReviewDecisionNeeded { session, .. } = self {
            producer
                .related
                .push(EventRef::new(ReferenceKind::Session, &session.to_string())?);
        }
        if let Self::ReviewInputReceived {
            target_session: session,
            ..
        }
        | Self::ReviewSuccessorNeeded {
            original_session: session,
            ..
        } = self
        {
            producer
                .related
                .push(EventRef::new(ReferenceKind::Session, &session.to_string())?);
        }
        producer.id = Some(id.clone());
        producer.emit(context, || id)
    }
}

/// A review request's subject: the pull request it is addressed to, or the
/// integration branch for a candidate (`pull-request-review`, "Review
/// requests", "Candidate requests").
fn review_subject(
    project: &instrukt_core::ids::ProjectSlug,
    pull_request: Option<u64>,
) -> Result<EventRef, EnvelopeError> {
    match pull_request {
        Some(number) => EventRef::new(ReferenceKind::PullRequest, &format!("{project}/{number}")),
        None => EventRef::new(
            ReferenceKind::RepositoryRef,
            &format!("{project}/origin/integrate"),
        ),
    }
}

// Each event-platform fact's data fields and its declaration are generated
// from the same typed producer: every field is a string, the attempt count
// intentionally included.
macro_rules! platform_fact {
    ($(#[$doc:meta])* $name:ident, $event:literal, $description:literal, [$($related:ident),*], $($field:ident),+ $(,)?) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Serialize, Deserialize)]
        pub struct $name { $(pub $field: String),+ }

        impl $name {
            pub fn declaration() -> EventDeclaration {
                EventDeclaration {
                    name: $event.into(), delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence, version: 1,
                    description: $description.into(),
                    subject_kind: Some(ReferenceKind::StreamEntry), home_kinds: Vec::new(),
                    data_fields: vec![$(DataField::of::<String>(stringify!($field))),+],
                    related_kinds: vec![$(ReferenceKind::$related),*], state: None,
                }
            }
        }
    };
}
platform_fact! {
    DeadLettered, "instrukt.system.event.dead_lettered",
    "A persistently failing stream entry was parked in a dead letter destination.",
    [Session],
    attempt_count, consumer, consumer_id, dlq_destination, failing_stage, original_entry_id, original_stream
}
platform_fact! {
    /// A stream range a reader could no longer read: the stream discarded
    /// those messages before the reader reached them.
    EventLost, "instrukt.system.event.lost",
    "A reader could no longer read stream messages discarded before it reached them.",
    [],
    consumer, stream, first_lost, last_lost
}

impl DeadLettered {
    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "dead letter facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::StreamEntry,
            &format!("{}/{}", self.original_stream, self.original_entry_id),
        )?;
        let mut producer = ProducerEvent::new(Self::declaration(), subject, EventHome::None, data);
        producer.id = Some(occurrence_id(&[
            &producer.declaration.name,
            &self.consumer,
            &self.consumer_id,
            &self.original_stream,
            &self.original_entry_id,
        ]));
        producer.emit(context, String::new)
    }
}

impl EventLost {
    /// The fact for the range `source`'s stream lost, recorded once per
    /// reader and first lost message.
    pub fn envelope(
        &self,
        source: &str,
        context: &EmissionContext,
    ) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "lost-event facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::StreamEntry,
            &format!(
                "{source}/{}/{}-{}",
                self.stream, self.first_lost, self.last_lost
            ),
        )?;
        let mut producer = ProducerEvent::new(Self::declaration(), subject, EventHome::None, data);
        producer.id = Some(occurrence_id(&[
            &producer.declaration.name,
            source,
            &self.stream,
            &self.consumer,
            &self.first_lost,
        ]));
        producer.emit(context, String::new)
    }
}

impl super::CiResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::NoCi => "no_ci",
        }
    }
}

/// A breaking `stable` release held on this computer pending upgrade by the
/// standing `installation-inspector` agent or an operator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseHeld {
    pub channel: String,
    pub active_release: String,
    pub held_release: String,
    pub held_tag: String,
    pub repository: String,
    pub release_url: Option<String>,
}

impl ReleaseHeld {
    pub const EVENT_TYPE: &'static str = "instrukt.installation.release_held";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::State,
            version: 1,
            description: "A breaking stable release was held on this computer pending upgrade."
                .into(),
            subject_kind: Some(ReferenceKind::Install),
            home_kinds: Vec::new(),
            data_fields: vec![
                DataField::of::<String>("channel"),
                DataField::of::<String>("active_release"),
                DataField::of::<String>("held_release"),
                DataField::of::<String>("held_tag"),
                DataField::of::<String>("repository"),
                DataField::of::<Option<String>>("release_url"),
            ],
            related_kinds: vec![ReferenceKind::Release],
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "release_held facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::Install,
            &format!("{}/instrukt", context.source),
        )?;
        let mut producer = ProducerEvent::new(Self::declaration(), subject, EventHome::None, data);
        producer.related.push(EventRef::new(
            ReferenceKind::Release,
            &format!("{}/{}", self.repository, self.held_tag),
        )?);
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            &context.source,
            &self.active_release,
            &self.held_release,
        ]));
        producer.emit(context, String::new)
    }
}

/// A standing agent explicitly requested operator attention, or the runner
/// observed a bound standing session waiting for operator input (`NeedsInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorAttentionNeeded {
    pub session: instrukt_core::ids::SessionRef,
    pub role: instrukt_core::ids::RoleName,
    pub procedure: Option<String>,
    pub home: String,
    pub episode: String,
    pub summary: String,
    pub run_id: Option<String>,
    pub deep_link: Option<String>,
}

impl OperatorAttentionNeeded {
    pub const EVENT_TYPE: &'static str = "runner.operator_attention_needed";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A standing session requires operator attention.".into(),
            subject_kind: Some(ReferenceKind::Session),
            home_kinds: vec![super::HomeKind::Project, super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<instrukt_core::ids::SessionRef>("session"),
                DataField::of::<instrukt_core::ids::RoleName>("role"),
                DataField::of::<Option<String>>("procedure"),
                DataField::of::<String>("home"),
                DataField::of::<String>("episode"),
                DataField::of::<String>("summary"),
                DataField::of::<Option<String>>("run_id"),
                DataField::of::<Option<String>>("deep_link"),
            ],
            related_kinds: vec![ReferenceKind::Session],
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "operator_attention_needed facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(ReferenceKind::Session, &self.session.to_string())?;
        let event_home = if self.home == "platform" {
            EventHome::None
        } else if let Some(project) = self.home.strip_prefix("project:") {
            EventHome::Project(
                instrukt_core::ids::ProjectSlug::parse(project)
                    .map_err(|error| EnvelopeError::Declaration(error.to_string()))?,
            )
        } else if let Some(company) = self.home.strip_prefix("company:") {
            EventHome::Company(
                instrukt_core::ids::ProjectSlug::parse(company)
                    .map_err(|error| EnvelopeError::Declaration(error.to_string()))?,
            )
        } else {
            return Err(EnvelopeError::Declaration(format!(
                "operator_attention_needed has unsupported home `{}`",
                self.home
            )));
        };
        let mut producer = ProducerEvent::new(Self::declaration(), subject, event_home, data);
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            &context.source,
            &self.session.to_string(),
            &self.episode,
        ]));
        producer.emit(context, String::new)
    }
}
