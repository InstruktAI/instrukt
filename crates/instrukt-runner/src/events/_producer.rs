//! Construction from typed producers, separated from received opaque facts.

use std::collections::BTreeMap;

use crate::standing::BindingHome;
use instrukt_core::ids::{ProfileName, ProjectSlug, RoleName, SessionRef, SnippetId};
use jiff::Timestamp;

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
            }
            | Self::BranchSubmitted {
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
            Self::DependencyUpdateWaiting {
                project, branch, ..
            } => EventRef::new(
                ReferenceKind::RepositoryRef,
                &format!("{project}/refs/heads/{branch}"),
            )?,
            Self::MainFailing { project, .. } | Self::AttentionMainAdvanced { project, .. } => {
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

/// What a role starts on in one home is no longer what it was: another
/// candidate, order, model, effort or option, whether the configuration was
/// edited or an upgrade shipped other defaults. The event names the role only;
/// a consumer reads what applies now from the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsReconfigured {
    /// The affected role; [`Self::DEFAULT_ROLE`] for every role without an
    /// entry of its own.
    pub role: RoleName,
    /// The company home whose sessions are affected; `None` for the sessions
    /// that run in no company home.
    #[serde(skip)]
    pub company: Option<ProjectSlug>,
}

impl AgentsReconfigured {
    pub const EVENT_TYPE: &'static str = "instrukt.agents.reconfigured";
    /// The configuration entry every role without one of its own takes.
    pub const DEFAULT_ROLE: &'static str = "default";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::State,
            version: 1,
            description: "What a role's sessions start on changed.".into(),
            subject_kind: Some(ReferenceKind::Configuration),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![DataField::of::<RoleName>("role")],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "agents reconfigured facts must be an object".into(),
            ));
        };
        let (entry, home) = match &self.company {
            Some(company) => (
                format!("company/{company}/agents/{}", self.role),
                EventHome::Company(company.clone()),
            ),
            None => (format!("agents/{}", self.role), EventHome::None),
        };
        let subject = EventRef::new(ReferenceKind::Configuration, &entry)?;
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            &context.source,
            &entry,
            &context.time.to_string(),
        ]));
        producer.emit(context, String::new)
    }
}

/// An account a role can start on, or one model of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExhaustedAccount {
    pub profile: ProfileName,
    /// The one model that is out; `None` when no configured model is left.
    pub model: Option<String>,
}

impl ExhaustedAccount {
    fn subject(&self) -> Result<EventRef, EnvelopeError> {
        // A profile's name is free text: a `/` of its own is written encoded.
        let profile = self
            .profile
            .as_str()
            .replace('%', "%25")
            .replace('/', "%2F");
        let identity = match &self.model {
            Some(model) => format!("{profile}/{model}"),
            None => profile,
        };
        EventRef::new(ReferenceKind::Account, &identity)
    }
}

fn account_declaration(
    name: &str,
    description: &str,
    facts: Vec<DataField>,
    related_kinds: Vec<ReferenceKind>,
) -> EventDeclaration {
    let mut data_fields = vec![
        DataField::of::<ProfileName>("profile"),
        DataField::of::<Option<String>>("model"),
    ];
    data_fields.extend(facts);
    EventDeclaration {
        name: name.into(),
        delivery_kind: instrukt_core::event_type::DeliveryKind::State,
        version: 1,
        description: description.into(),
        subject_kind: Some(ReferenceKind::Account),
        home_kinds: Vec::new(),
        data_fields,
        related_kinds,
        state: None,
    }
}

/// An account, or one model of it, is out of quota. A consumer reads what a
/// role starts on instead when it reacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsExhausted {
    #[serde(flatten)]
    pub account: ExhaustedAccount,
    /// When the first of it is available again.
    pub resets_at: Timestamp,
    pub cause: String,
    /// The run that ended on it: such a run is an occurrence of its own, and
    /// concerns its session alone.
    #[serde(skip)]
    pub run: Option<(SessionRef, String)>,
}

impl AgentsExhausted {
    pub const EVENT_TYPE: &'static str = "instrukt.agents.exhausted";

    pub fn declaration() -> EventDeclaration {
        account_declaration(
            Self::EVENT_TYPE,
            "An account, or one model of it, is out of quota; a related session had a run end on it.",
            vec![
                DataField::of::<Timestamp>("resets_at"),
                DataField::of::<String>("cause"),
            ],
            vec![ReferenceKind::Session],
        )
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "agents exhausted facts must be an object".into(),
            ));
        };
        let subject = self.account.subject()?;
        let id = match &self.run {
            Some((session, run)) => occurrence_id(&[
                Self::EVENT_TYPE,
                &context.source,
                self.account.profile.as_str(),
                &session.to_string(),
                run,
            ]),
            None => occurrence_id(&[
                Self::EVENT_TYPE,
                &context.source,
                subject.identity(),
                &context.time.to_string(),
            ]),
        };
        let mut producer = ProducerEvent::new(Self::declaration(), subject, EventHome::None, data);
        if let Some((session, _)) = &self.run {
            producer
                .related
                .push(EventRef::new(ReferenceKind::Session, &session.to_string())?);
        }
        producer.id = Some(id);
        producer.emit(context, String::new)
    }
}

/// An account, or one model of it, has quota again after
/// [`AgentsExhausted`] said it had none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsRestored {
    #[serde(flatten)]
    pub account: ExhaustedAccount,
}

impl AgentsRestored {
    pub const EVENT_TYPE: &'static str = "instrukt.agents.restored";

    pub fn declaration() -> EventDeclaration {
        account_declaration(
            Self::EVENT_TYPE,
            "An account, or one model of it, has quota again.",
            Vec::new(),
            Vec::new(),
        )
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "agents restored facts must be an object".into(),
            ));
        };
        let subject = self.account.subject()?;
        let id = occurrence_id(&[
            Self::EVENT_TYPE,
            &context.source,
            subject.identity(),
            &context.time.to_string(),
        ]);
        let mut producer = ProducerEvent::new(Self::declaration(), subject, EventHome::None, data);
        producer.id = Some(id);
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
    pub home: crate::standing::BindingHome,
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
                DataField::of::<crate::standing::BindingHome>("home"),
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
        let (subject, id) = session_episode(context, &self.session, &self.episode)?;
        let mut producer =
            ProducerEvent::new(Self::declaration(), subject, self.home.event_home(), data);
        producer.id = Some(id);
        producer.emit(context, String::new)
    }
}

/// A deliberate request outside a bound standing responsibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorAttentionRequested {
    pub session: Option<SessionRef>,
    pub role: Option<RoleName>,
    pub home: Option<BindingHome>,
    pub episode: String,
    pub summary: String,
    pub run_id: Option<String>,
    pub deep_link: Option<String>,
}

impl OperatorAttentionRequested {
    pub const EVENT_TYPE: &'static str = "instrukt.operator.attention_requested";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A caller requested operator attention for a session or computer.".into(),
            subject_kind: None,
            home_kinds: vec![super::HomeKind::Project, super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<Option<SessionRef>>("session"),
                DataField::of::<Option<RoleName>>("role"),
                DataField::of::<Option<BindingHome>>("home"),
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
                "operator attention facts must be an object".into(),
            ));
        };
        let (subject, id) = match &self.session {
            Some(session) => session_episode(context, session, &self.episode)?,
            None => (
                EventRef::new(ReferenceKind::Computer, &context.source)?,
                occurrence_id(&[Self::EVENT_TYPE, &context.source, &self.episode]),
            ),
        };
        let home = self
            .home
            .as_ref()
            .map_or(EventHome::None, BindingHome::event_home);
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        producer.id = Some(id);
        producer.emit(context, String::new)
    }
}

/// A scheduled company procedure entry declared in committed `company.yaml`
/// reached a due occurrence in its company timezone
/// (`project/instrukt/spec/feature/runner/task-timing`, Scheduled procedures).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyProcedureDue {
    pub company: ProjectSlug,
    pub entry_key: ProjectSlug,
    pub procedure: SnippetId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RoleName>,
    pub occurrence: Timestamp,
    pub timezone: String,
    pub local_time: String,
    pub catch_up: bool,
}

impl CompanyProcedureDue {
    pub const EVENT_TYPE: &'static str = "runner.company_procedure_due";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::State,
            version: 1,
            description:
                "A company home's configured scheduled procedure reached a due occurrence.".into(),
            subject_kind: Some(ReferenceKind::Job),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<ProjectSlug>("company"),
                DataField::of::<ProjectSlug>("entry_key"),
                DataField::of::<SnippetId>("procedure"),
                DataField::of::<Option<RoleName>>("role"),
                DataField::of::<Timestamp>("occurrence"),
                DataField::of::<String>("timezone"),
                DataField::of::<String>("local_time"),
                DataField::of::<bool>("catch_up"),
            ],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "company_procedure_due facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::Job,
            &format!("{}/{}", self.company, self.entry_key),
        )?;
        let home = EventHome::Company(self.company.clone());
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        let company_home = format!("company:{}", self.company);
        let occ = self.occurrence.to_string();
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            self.entry_key.as_str(),
            self.procedure.as_str(),
            &company_home,
            &occ,
        ]));
        producer.emit(context, String::new)
    }
}

/// Canonical provider-neutral company event emitted when a new message arrives
/// in a designated shared company inbox (`company-mail-arrival-events`).
/// Carries only authenticated inbox and message identifiers — never raw mail,
/// sender/subject/filename metadata, attachments, or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyMailReceived {
    pub company: ProjectSlug,
    pub inbox: ProjectSlug,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_nonce: Option<String>,
}

impl CompanyMailReceived {
    pub const EVENT_TYPE: &'static str = "company.mail.received";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A new message arrived in a designated shared company inbox; carries authenticated inbox and message references only.".into(),
            subject_kind: Some(ReferenceKind::MailMessage),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<ProjectSlug>("inbox"),
                DataField::of::<String>("message"),
            ],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn subject_identity(company: &ProjectSlug, inbox: &ProjectSlug, message: &str) -> String {
        format!(
            "{}/{}/{}",
            company.as_str(),
            inbox.as_str(),
            crate::keyed::encode(message)
        )
    }

    pub fn deterministic_id(company: &ProjectSlug, inbox: &ProjectSlug, message: &str) -> String {
        occurrence_id(&["company-mail", company.as_str(), inbox.as_str(), message])
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let mut data = serde_json::Map::new();
        data.insert(
            "inbox".into(),
            Value::String(self.inbox.as_str().to_owned()),
        );
        data.insert("message".into(), Value::String(self.message.clone()));
        let subject = EventRef::new(
            ReferenceKind::MailMessage,
            &Self::subject_identity(&self.company, &self.inbox, &self.message),
        )?;
        let home = EventHome::Company(self.company.clone());
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        producer.id = Some(match self.retry_nonce.as_deref() {
            Some(nonce) => occurrence_id(&[
                "company-mail-retry",
                self.company.as_str(),
                self.inbox.as_str(),
                &self.message,
                nonce,
            ]),
            None => Self::deterministic_id(&self.company, &self.inbox, &self.message),
        });
        producer.causationid = self.causation_id.clone();
        producer.emit(context, String::new)
    }
}

/// Local company event recorded in the same SQLite transaction as a persisted
/// `website_chat_messages` reply row so `instrukt run` pushes the frame over
/// any live SSE stream or falls back to late-reply transactional email. Carries
/// coordinates only — never reply text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteChatReplyPosted {
    pub company: ProjectSlug,
    pub connector: String,
    pub conversation: String,
    pub seq: i64,
}

impl WebsiteChatReplyPosted {
    pub const EVENT_TYPE: &'static str = "company.website_chat.reply_posted";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A website chat reply or notice was persisted and is ready for live SSE push or late-reply email delivery.".into(),
            subject_kind: Some(ReferenceKind::Conversation),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<ProjectSlug>("company"),
                DataField::of::<String>("connector"),
                DataField::of::<String>("conversation"),
                DataField::of::<i64>("seq"),
            ],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "website_chat_reply_posted facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::Conversation,
            &format!("{}/{}/{}", self.company, self.connector, self.conversation),
        )?;
        let home = EventHome::Company(self.company.clone());
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        let seq = self.seq.to_string();
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            self.company.as_str(),
            &self.connector,
            &self.conversation,
            &seq,
        ]));
        producer.emit(context, String::new)
    }
}

/// Local company event recorded in the same SQLite transaction as the
/// verification-complete transcript notice when a visitor completes email
/// verification on the connector's verify landing endpoint, handing off
/// conversation resumption to `help-desk-flow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteChatVisitorVerified {
    pub company: ProjectSlug,
    pub connector: String,
    pub conversation: String,
    pub seq: i64,
}

impl WebsiteChatVisitorVerified {
    pub const EVENT_TYPE: &'static str = "company.website_chat.visitor_verified";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A website chat visitor completed email verification and the conversation is ready to resume answering.".into(),
            subject_kind: Some(ReferenceKind::Conversation),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<ProjectSlug>("company"),
                DataField::of::<String>("connector"),
                DataField::of::<String>("conversation"),
                DataField::of::<i64>("seq"),
            ],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "website_chat_visitor_verified facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::Conversation,
            &format!("{}/{}/{}", self.company, self.connector, self.conversation),
        )?;
        let home = EventHome::Company(self.company.clone());
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        let seq = self.seq.to_string();
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            self.company.as_str(),
            &self.connector,
            &self.conversation,
            &seq,
        ]));
        producer.emit(context, String::new)
    }
}

/// A person became one of a company's own on one of its connectors. The
/// identity is the person's, so every report of the same joining is one
/// occurrence. It carries the provider's id alone: no name and no address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyMemberJoined {
    pub company: ProjectSlug,
    pub connector: String,
    pub member: String,
}

impl CompanyMemberJoined {
    pub const EVENT_TYPE: &'static str = "company.member_joined";

    pub fn declaration() -> EventDeclaration {
        EventDeclaration {
            name: Self::EVENT_TYPE.into(),
            delivery_kind: instrukt_core::event_type::DeliveryKind::Occurrence,
            version: 1,
            description: "A person joined a company's messaging workspace as one of its own; `member` is their id in `instrukt company members --json`.".into(),
            subject_kind: Some(ReferenceKind::Member),
            home_kinds: vec![super::HomeKind::Company],
            data_fields: vec![
                DataField::of::<ProjectSlug>("company"),
                DataField::of::<String>("connector"),
                DataField::of::<String>("member"),
            ],
            related_kinds: Vec::new(),
            state: None,
        }
    }

    pub fn envelope(&self, context: &EmissionContext) -> Result<EventEnvelope, EnvelopeError> {
        let Value::Object(data) = serde_json::to_value(self)? else {
            return Err(EnvelopeError::Declaration(
                "company_member_joined facts must be an object".into(),
            ));
        };
        let subject = EventRef::new(
            ReferenceKind::Member,
            &format!("{}/{}/{}", self.company, self.connector, self.member),
        )?;
        let home = EventHome::Company(self.company.clone());
        let mut producer = ProducerEvent::new(Self::declaration(), subject, home, data);
        producer.id = Some(occurrence_id(&[
            Self::EVENT_TYPE,
            self.company.as_str(),
            &self.connector,
            &self.member,
        ]));
        producer.emit(context, String::new)
    }
}

/// The same episode remains recorded if the session gains or loses a binding.
fn session_episode(
    context: &EmissionContext,
    session: &SessionRef,
    episode: &str,
) -> Result<(EventRef, String), EnvelopeError> {
    let session = session.to_string();
    Ok((
        EventRef::new(ReferenceKind::Session, &session)?,
        occurrence_id(&[
            OperatorAttentionNeeded::EVENT_TYPE,
            &context.source,
            &session,
            episode,
        ]),
    ))
}

#[cfg(test)]
mod tests {
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use serde_json::json;

    use super::OperatorAttentionNeeded;
    use crate::events::{
        EmissionContext, EventCatalog, EventHome, EventHomeOwner, EventRef, HomeKind, ReferenceKind,
    };
    use crate::standing::BindingHome;

    fn context() -> EmissionContext {
        EmissionContext {
            source: "computer-one".into(),
            time: "2026-11-06T12:00:00Z".parse().unwrap(),
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        }
    }

    fn sample_attention_fact(home: BindingHome, episode: &str) -> OperatorAttentionNeeded {
        OperatorAttentionNeeded {
            session: SessionRef::parse("t3:standing-1").unwrap(),
            role: RoleName::parse("installation-inspector").unwrap(),
            procedure: Some("project/instrukt/procedure/host-upgrade".into()),
            home,
            episode: episode.into(),
            summary: "Host binary upgrade required".into(),
            run_id: Some("run-1".into()),
            deep_link: Some("https://example.test/threads/standing-1".into()),
        }
    }

    #[test]
    fn operator_attention_needed_registers_in_builtin_catalog() {
        let catalog = EventCatalog::builtin().unwrap();
        let decl = catalog.get(OperatorAttentionNeeded::EVENT_TYPE).unwrap();
        assert_eq!(
            decl.delivery_kind,
            instrukt_core::event_type::DeliveryKind::Occurrence
        );
        assert_eq!(decl.version, 1);
        assert_eq!(decl.subject_kind, Some(ReferenceKind::Session));
        assert_eq!(decl.home_kinds, vec![HomeKind::Project, HomeKind::Company]);
        assert_eq!(decl.related_kinds, vec![ReferenceKind::Session]);
    }

    #[test]
    fn operator_attention_needed_maps_platform_home() {
        let decl = EventCatalog::builtin()
            .unwrap()
            .get(OperatorAttentionNeeded::EVENT_TYPE)
            .unwrap()
            .clone();
        let env = sample_attention_fact(BindingHome::Platform, "upgrade:0.2.0")
            .envelope(&context())
            .unwrap();
        decl.validate_producer(&env).unwrap();
        assert_eq!(env.home, EventHome::None);
        assert_eq!(env.data["home"], json!("platform"));
        assert_eq!(
            env.subject,
            EventRef::new(ReferenceKind::Session, "t3:standing-1").unwrap()
        );
    }

    #[test]
    fn operator_attention_needed_maps_project_home() {
        let decl = EventCatalog::builtin()
            .unwrap()
            .get(OperatorAttentionNeeded::EVENT_TYPE)
            .unwrap()
            .clone();
        let demo = ProjectSlug::parse("demo").unwrap();
        let env = sample_attention_fact(BindingHome::Project(demo.clone()), "ep-1")
            .envelope(&context())
            .unwrap();
        decl.validate_producer(&env).unwrap();
        assert_eq!(env.home, EventHome::Project(demo));
        assert_eq!(env.data["home"], json!("project:demo"));
    }

    #[test]
    fn operator_attention_needed_maps_company_home() {
        let decl = EventCatalog::builtin()
            .unwrap()
            .get(OperatorAttentionNeeded::EVENT_TYPE)
            .unwrap()
            .clone();
        let acme = ProjectSlug::parse("acme").unwrap();
        let env = sample_attention_fact(BindingHome::Company(acme.clone()), "ep-1")
            .envelope(&context())
            .unwrap();
        decl.validate_producer(&env).unwrap();
        assert_eq!(env.home, EventHome::Company(acme));
        assert_eq!(env.data["home"], json!("company:acme"));
    }

    #[test]
    fn operator_attention_needed_occurrence_id_depends_on_episode() {
        let ctx = context();
        let first = sample_attention_fact(BindingHome::Platform, "upgrade:0.2.0")
            .envelope(&ctx)
            .unwrap();
        let same = sample_attention_fact(BindingHome::Platform, "upgrade:0.2.0")
            .envelope(&ctx)
            .unwrap();
        let distinct = sample_attention_fact(BindingHome::Platform, "upgrade:0.3.0")
            .envelope(&ctx)
            .unwrap();
        assert_eq!(first.id, same.id);
        assert_ne!(first.id, distinct.id);
    }

    #[test]
    fn binding_home_from_key_rejects_unsupported_prefix() {
        assert!(BindingHome::from_key("person:alice").is_err());
    }
}
