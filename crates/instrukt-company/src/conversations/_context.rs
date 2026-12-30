//! Core-owned conversation context selection (`conversations` spec).
//!
//! Connectors stream provider-neutral earlier-message facts newest-first into
//! [`CoreContextSelector`], which owns window boundaries, receiving-session
//! exclusion, limit accounting, oldest-first ordering, and omission detection.
use std::collections::{HashMap, HashSet};

use instrukt_connector::{
    Accompanying, Attachment, Connector, ConnectorError, ContextDecision, ContextScope,
    ContextSelector, ConversationDisplay, EarlierFact, Incoming, OriginEvidence, OriginMalformed,
    RequestContext,
};
use instrukt_core::ids::{ProjectSlug, SessionRef};

use super::_binding::provider_conversation;
use super::_channel::ChannelContext;
use super::_delivery_identity::{answer_address, matches_post_origin, validate_post_origin};
use super::LOG_TARGET;

/// Finished addressed-message capture assembled by the conversation core from a
/// connector's [`instrukt_connector::CapturedSource`] and [`CoreContextSelector`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Captured {
    pub display: Option<ConversationDisplay>,
    pub fallback_label: Option<String>,
    /// The addressed text, mentions written as names.
    pub text: String,
    pub accompanying: Accompanying,
    /// Optional authoritative ordered attachment references from the addressed
    /// record (`None` preserves `Incoming.attachments`; `Some(list)` replaces it).
    pub attachments: Option<Vec<Attachment>>,
    /// What changed in the channel, for the one agent that serves it; it then
    /// takes the place of `accompanying`.
    pub channel: Option<ChannelContext>,
}

/// Effective ordered attachments for an addressed turn: `captured.attachments`
/// when supplied authoritatively (`Some`), otherwise `incoming.attachments`.
pub(super) fn effective_attachments<'a>(
    captured: &'a Captured,
    incoming: &'a Incoming,
) -> &'a [Attachment] {
    captured
        .attachments
        .as_deref()
        .unwrap_or(&incoming.attachments)
}

/// Scope of one capture operation: company, named connector, actual provider
/// conversation, addressed message id, and the session that will receive the turn.
#[derive(Clone, Copy)]
pub(super) struct CaptureScope<'a> {
    pub company: &'a ProjectSlug,
    pub connector: &'a str,
    pub conversation: &'a str,
    pub message: &'a str,
    pub receiving_session: Option<&'a SessionRef>,
}

/// Stateful per-capture context selector driven newest-first by a connector.
pub(super) struct CoreContextSelector<'a> {
    scope: CaptureScope<'a>,
    limit: Option<usize>,
    taken: usize,
    left_out: bool,
    stopped: bool,
    seen_ids: HashSet<String>,
    /// The session waiting for the answer to a taken post, by message id.
    answers: HashMap<String, String>,
    /// Records passed over since the receiving session's own latest post.
    passed_over: Option<usize>,
}

impl<'a> CoreContextSelector<'a> {
    pub(super) fn new(scope: CaptureScope<'a>) -> Self {
        Self {
            scope,
            limit: None,
            taken: 0,
            left_out: false,
            stopped: false,
            seen_ids: HashSet::new(),
            answers: HashMap::new(),
            passed_over: None,
        }
    }

    pub(super) fn limit(&self) -> Option<usize> {
        self.limit
    }

    pub(super) fn left_out(&self) -> bool {
        self.left_out
    }

    /// The session waiting for the answer to this post of the connector's own
    /// account.
    fn waiting_session(&self, fact: &EarlierFact<'_>) -> Option<SessionRef> {
        match fact.origin {
            OriginEvidence::Present(origin) if fact.own => {
                answer_address(origin, self.scope.company.as_str(), self.scope.connector)
            }
            _ => None,
        }
    }

    /// Pass over one record behind the receiving session's own latest post,
    /// looking for a question whose answer another session waits for, and no
    /// further than the delivery limit.
    fn pass_over(&mut self) -> ContextDecision {
        let passed = self.passed_over.map_or(0, |n| n.saturating_add(1));
        self.passed_over = Some(passed);
        if self.limit.is_none_or(|limit| passed < limit) {
            ContextDecision::Skip
        } else {
            self.stopped = true;
            ContextDecision::Stop
        }
    }

    fn log_degraded_origin(&self, item: Option<&str>, cause: OriginMalformed) {
        tracing::warn!(
            target: LOG_TARGET,
            event = "conversation_context_origin_degraded",
            company = %self.scope.company,
            connector = self.scope.connector,
            conversation = self.scope.conversation,
            message = self.scope.message,
            item = item.unwrap_or("unknown"),
            cause = cause.as_str(),
        );
    }

    fn is_from_receiving_session(&self, fact: &EarlierFact<'_>) -> bool {
        // Only consider authorship evidence on records independently identified
        // as the connector's own provider account. Never trust member metadata.
        if !fact.own {
            return false;
        }
        match fact.origin {
            OriginEvidence::Absent => false,
            OriginEvidence::Malformed(cause) => {
                self.log_degraded_origin(fact.id, *cause);
                false
            }
            OriginEvidence::Present(origin) => match self.scope.receiving_session {
                Some(session) => match matches_post_origin(
                    origin,
                    self.scope.company.as_str(),
                    self.scope.connector,
                    session,
                ) {
                    Ok(matched) => matched,
                    Err(cause) => {
                        self.log_degraded_origin(fact.id, cause);
                        false
                    }
                },
                None => {
                    if let Err(cause) = validate_post_origin(origin) {
                        self.log_degraded_origin(fact.id, cause);
                    }
                    false
                }
            },
        }
    }
}

impl ContextSelector for CoreContextSelector<'_> {
    fn set_limit(&mut self, limit: usize) {
        self.limit = Some(limit);
    }

    fn consider(&mut self, fact: &EarlierFact<'_>) -> ContextDecision {
        if self.stopped {
            return ContextDecision::Stop;
        }
        if let Some(id) = fact.id
            && (id == self.scope.message || !self.seen_ids.insert(id.to_owned()))
        {
            return ContextDecision::Skip;
        }
        let from_receiving_session = self.is_from_receiving_session(fact);
        match fact.scope {
            ContextScope::Conversation => {
                if fact.addressed {
                    self.stopped = true;
                    return ContextDecision::Stop;
                }
                if from_receiving_session {
                    return self.pass_over();
                }
            }
            ContextScope::Surrounding => {
                if from_receiving_session {
                    return ContextDecision::Skip;
                }
            }
        }
        let waiting = self.waiting_session(fact);
        if self.passed_over.is_some() && waiting.is_none() {
            return self.pass_over();
        }
        if self.limit.is_none_or(|limit| self.taken < limit) {
            self.taken = self.taken.saturating_add(1);
            if let (Some(id), Some(session)) = (fact.id, waiting) {
                self.answers.insert(id.to_owned(), session.to_string());
            }
            ContextDecision::Take
        } else {
            self.left_out = true;
            self.stopped = true;
            ContextDecision::Stop
        }
    }
}

/// Capture an addressed message through `connector` while applying the core's
/// context-selection contract, reversing selected records once into oldest-first
/// order and assembling the final [`Accompanying`] payload.
pub(super) async fn capture(
    connector: &dyn Connector,
    scope: CaptureScope<'_>,
    text: &str,
    context: RequestContext<'_>,
) -> Result<Captured, ConnectorError> {
    let mut selector = CoreContextSelector::new(scope);
    let mut source = connector
        .capture(
            provider_conversation(scope.conversation),
            scope.message,
            text,
            context,
            &mut selector,
        )
        .await?;
    source.selected_newest_first.reverse();
    for earlier in &mut source.selected_newest_first {
        earlier.answer_to = earlier
            .id
            .as_ref()
            .and_then(|id| selector.answers.remove(id));
    }
    Ok(Captured {
        display: source.display,
        fallback_label: source.fallback_label,
        text: source.text,
        accompanying: Accompanying {
            messages: source.selected_newest_first,
            limit: selector.limit(),
            left_out: selector.left_out(),
        },
        attachments: source.attachments,
        channel: None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use instrukt_connector::{
        Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
        ContextScope, ContextSelector, Earlier, EarlierCandidate, Inbox, Limits, OriginEvidence,
        OriginMalformed, Place, PostOrigin, RequestContext, select_from_candidates,
    };
    use instrukt_core::ids::{ProjectSlug, SessionRef};
    use jiff::Timestamp;
    use tokio::sync::watch;

    use super::{CaptureScope, capture};
    use crate::conversations::_delivery_identity::create_post_origin;

    /// Provider-neutral in-memory connector exercising core selection over
    /// finite candidates with opaque ids and no Slack data or network calls.
    struct MemoryConnector {
        limit: usize,
        candidates_newest_first: Vec<EarlierCandidate>,
        inspected: AtomicUsize,
    }

    impl MemoryConnector {
        fn new(limit: usize, candidates_newest_first: Vec<EarlierCandidate>) -> Self {
            Self {
                limit,
                candidates_newest_first,
                inspected: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl Connector for MemoryConnector {
        fn limits(&self) -> Limits {
            Limits {
                message_chars: 1_000,
                working_refresh: None,
            }
        }
        async fn listen(
            &self,
            _: Arc<dyn Inbox>,
            _: watch::Receiver<bool>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn admit(&self, _: &str) -> Admission {
            Admission::NotOwn
        }
        async fn capture(
            &self,
            _: &str,
            _: &str,
            text: &str,
            _: RequestContext<'_>,
            selector: &mut dyn ContextSelector,
        ) -> Result<CapturedSource, ConnectorError> {
            let candidates = self.candidates_newest_first.iter().cloned().inspect(|_| {
                self.inspected.fetch_add(1, Ordering::SeqCst);
            });
            let selected_newest_first = select_from_candidates(selector, self.limit, candidates);
            Ok(CapturedSource {
                display: None,
                fallback_label: None,
                text: text.to_owned(),
                selected_newest_first,
                attachments: None,
            })
        }
        async fn answer(
            &self,
            _: &str,
            _: &str,
            _: Option<&PostOrigin>,
            _: RequestContext<'_>,
        ) -> Result<AnswerReceipt, AnswerError> {
            Ok(AnswerReceipt::default())
        }
        async fn turn_away(
            &self,
            _: &str,
            _: &str,
            _: RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn unavailable_notice(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        fn place(&self, c: &str, m: &str) -> Place {
            Place(c.into(), m.into())
        }
        async fn status(
            &self,
            _: &Place,
            _: Option<&str>,
            _: RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
    }

    fn t(sec: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000 + sec).unwrap()
    }

    fn candidate(
        id: Option<&str>,
        speaker: &str,
        own: bool,
        origin: OriginEvidence,
        addressed: bool,
        scope: ContextScope,
        sec: i64,
    ) -> EarlierCandidate {
        EarlierCandidate {
            message: Earlier {
                id: id.map(str::to_owned),
                speaker: speaker.to_owned(),
                email: (!own).then(|| format!("{}@example.test", speaker.to_lowercase())),
                own,
                at: Some(t(sec)),
                text: format!("msg-{}", id.unwrap_or("receiptless")),
                answer_to: None,
            },
            origin,
            addressed,
            scope,
        }
    }

    fn ids(captured: &super::Captured) -> Vec<Option<&str>> {
        captured
            .accompanying
            .messages
            .iter()
            .map(|m| m.id.as_deref())
            .collect()
    }

    #[tokio::test]
    async fn stops_at_receiving_session_post_later_than_prior_address_without_false_omission() {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-recv".parse().unwrap();
        let own_origin = create_post_origin("acme", "teams", &receiver).unwrap();
        // Newest-first stream: m5, m4 after receiver's post m3 (after prior addressed m2, m1).
        // Limit is 5 (room to spare): cuts at m3, stops scanning at m2.
        let conn = MemoryConnector::new(
            5,
            vec![
                candidate(
                    Some("m5"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    5,
                ),
                candidate(
                    Some("m4"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    4,
                ),
                candidate(
                    Some("m3"),
                    "office",
                    true,
                    OriginEvidence::Present(own_origin),
                    false,
                    ContextScope::Conversation,
                    3,
                ),
                candidate(
                    Some("m2"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    true,
                    ContextScope::Conversation,
                    2,
                ),
                candidate(
                    Some("m1"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    1,
                ),
            ],
        );
        let captured = capture(
            &conn,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-opaque-1",
                message: "m6",
                receiving_session: Some(&receiver),
            },
            "trigger",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&captured), vec![Some("m4"), Some("m5")]);
        assert!(!captured.accompanying.left_out);
        assert_eq!(captured.accompanying.limit, Some(5));
        assert_eq!(conn.inspected.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_question_stays_visible_behind_the_receivers_own_later_posts() {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-recv".parse().unwrap();
        let asker: SessionRef = "t3:sess-asks".parse().unwrap();
        let post = |id: &'static str, session: &SessionRef, asks: bool, sec| {
            let mut origin = create_post_origin("acme", "slack", session).unwrap();
            origin.answer_to = asks.then(|| session.to_string());
            candidate(
                Some(id),
                "office",
                true,
                OriginEvidence::Present(origin),
                false,
                ContextScope::Conversation,
                sec,
            )
        };
        let said = |id: &'static str, addressed, sec| {
            candidate(
                Some(id),
                "Ada",
                false,
                OriginEvidence::Absent,
                addressed,
                ContextScope::Conversation,
                sec,
            )
        };
        let seen = async |limit, stream| {
            let conn = MemoryConnector::new(limit, stream);
            let captured = capture(
                &conn,
                CaptureScope {
                    company: &company,
                    connector: "slack",
                    conversation: "conv-question",
                    message: "m9",
                    receiving_session: Some(&receiver),
                },
                "trigger",
                RequestContext::default(),
            )
            .await
            .unwrap();
            let messages: Vec<_> = captured
                .accompanying
                .messages
                .iter()
                .map(|m| (m.id.clone().unwrap(), m.answer_to.clone()))
                .collect();
            (messages, conn.inspected.load(Ordering::SeqCst))
        };
        let question = ("m4".to_owned(), Some("t3:sess-asks".to_owned()));
        // m8 discussion; m7 and m5 the receiver's own posts; m6 another
        // session's plain post; m4 the question; m3 the previous addressed
        // message; m2 an older question the receiver has already seen.
        let stream = || {
            vec![
                said("m8", false, 8),
                post("m7", &receiver, false, 7),
                post("m6", &asker, false, 6),
                post("m5", &receiver, false, 5),
                post("m4", &asker, true, 4),
                said("m3", true, 3),
                post("m2", &asker, true, 2),
            ]
        };
        assert_eq!(
            seen(9, stream()).await,
            (vec![question, ("m8".to_owned(), None)], 6)
        );
        // The search ends after as many records as the limit allows.
        assert_eq!(seen(2, stream()).await, (vec![("m8".to_owned(), None)], 4));
    }

    #[tokio::test]
    async fn stops_at_prior_address_when_later_than_receiving_session_post() {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-recv".parse().unwrap();
        let own_origin = create_post_origin("acme", "teams", &receiver).unwrap();
        // Newest-first: m4 (discussion), m3 (addressed), m2 (receiver post), m1 (older).
        let conn = MemoryConnector::new(
            5,
            vec![
                candidate(
                    Some("m4"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    4,
                ),
                candidate(
                    Some("m3"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    true,
                    ContextScope::Conversation,
                    3,
                ),
                candidate(
                    Some("m2"),
                    "office",
                    true,
                    OriginEvidence::Present(own_origin),
                    false,
                    ContextScope::Conversation,
                    2,
                ),
                candidate(
                    Some("m1"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    1,
                ),
            ],
        );
        let captured = capture(
            &conn,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-opaque-2",
                message: "m5",
                receiving_session: Some(&receiver),
            },
            "trigger",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&captured), vec![Some("m4")]);
        assert!(!captured.accompanying.left_out);
        assert_eq!(conn.inspected.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn exact_fit_at_boundary_reports_no_omission() {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-recv".parse().unwrap();
        let own_origin = create_post_origin("acme", "teams", &receiver).unwrap();
        let exact = MemoryConnector::new(
            2,
            vec![
                candidate(
                    Some("m4"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    4,
                ),
                candidate(
                    Some("m3"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    3,
                ),
                candidate(
                    Some("m2"),
                    "office",
                    true,
                    OriginEvidence::Present(own_origin),
                    false,
                    ContextScope::Conversation,
                    2,
                ),
                candidate(
                    Some("m1"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    1,
                ),
            ],
        );
        let captured = capture(
            &exact,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-exact",
                message: "m5",
                receiving_session: Some(&receiver),
            },
            "trigger",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&captured), vec![Some("m3"), Some("m4")]);
        assert!(!captured.accompanying.left_out);
    }

    #[tokio::test]
    async fn overflow_on_initial_discussion_sets_left_out() {
        let company = ProjectSlug::parse("acme").unwrap();
        let overflow = MemoryConnector::new(
            2,
            vec![
                candidate(
                    Some("m3"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    3,
                ),
                candidate(
                    Some("m2"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    2,
                ),
                candidate(
                    Some("m1"),
                    "Clara",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    1,
                ),
            ],
        );
        let captured = capture(
            &overflow,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-overflow",
                message: "m4",
                receiving_session: None,
            },
            "trigger",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&captured), vec![Some("m2"), Some("m3")]);
        assert!(captured.accompanying.left_out);
    }

    #[tokio::test]
    async fn distinguishes_sessions_ignores_member_copied_markers_and_handles_receiptless_and_malformed()
     {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-recv".parse().unwrap();
        let outreach_sender: SessionRef = "t3:sess-other".parse().unwrap();
        let other_origin = create_post_origin("acme", "teams", &outreach_sender).unwrap();
        let copied_receiver_origin = create_post_origin("acme", "teams", &receiver).unwrap();
        let own_receiptless_origin = create_post_origin("acme", "teams", &receiver).unwrap();

        let conn = MemoryConnector::new(
            10,
            vec![
                // Copied valid marker on non-account message MUST NOT stop the window.
                candidate(
                    Some("m5"),
                    "Mallory",
                    false,
                    OriginEvidence::Present(copied_receiver_origin),
                    false,
                    ContextScope::Conversation,
                    5,
                ),
                // Malformed marker on account post keeps the discussion.
                candidate(
                    Some("m4"),
                    "office",
                    true,
                    OriginEvidence::Malformed(OriginMalformed::InvalidDigest),
                    false,
                    ContextScope::Conversation,
                    4,
                ),
                // Another session's outreach post on the same account stays eligible.
                candidate(
                    Some("m3"),
                    "office",
                    true,
                    OriginEvidence::Present(other_origin.clone()),
                    false,
                    ContextScope::Conversation,
                    3,
                ),
                // Unmarked legacy account post stays eligible.
                candidate(
                    Some("m2"),
                    "office",
                    true,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    2,
                ),
                // Receiving session's own post WITHOUT a provider message id still closes the window.
                candidate(
                    None,
                    "office",
                    true,
                    OriginEvidence::Present(own_receiptless_origin),
                    false,
                    ContextScope::Conversation,
                    1,
                ),
                // Older discussion behind the receiptless boundary must not be included.
                candidate(
                    Some("m0"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Conversation,
                    0,
                ),
            ],
        );

        let captured = capture(
            &conn,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-auth",
                message: "m6",
                receiving_session: Some(&receiver),
            },
            "trigger",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            ids(&captured),
            vec![Some("m2"), Some("m3"), Some("m4"), Some("m5")]
        );
        assert!(!captured.accompanying.left_out);
    }

    #[tokio::test]
    async fn new_receiver_never_treats_marked_account_post_as_its_own() {
        let company = ProjectSlug::parse("acme").unwrap();
        let outreach_sender: SessionRef = "t3:sess-other".parse().unwrap();
        let other_origin = create_post_origin("acme", "teams", &outreach_sender).unwrap();
        let fresh = MemoryConnector::new(
            5,
            vec![candidate(
                Some("m1"),
                "office",
                true,
                OriginEvidence::Present(other_origin),
                false,
                ContextScope::Conversation,
                1,
            )],
        );
        let new_session_capture = capture(
            &fresh,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "conv-new",
                message: "m2",
                receiving_session: None,
            },
            "reply",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&new_session_capture), vec![Some("m1")]);
        assert!(!new_session_capture.accompanying.left_out);
    }

    #[tokio::test]
    async fn surrounding_discussion_skips_receiving_session_without_stopping_and_ignores_other_tags()
     {
        let company = ProjectSlug::parse("acme").unwrap();
        let receiver: SessionRef = "t3:sess-shared".parse().unwrap();
        let own_origin = create_post_origin("acme", "teams", &receiver).unwrap();
        let other_origin =
            create_post_origin("acme", "teams", &"t3:sess-other".parse().unwrap()).unwrap();

        let conn = MemoryConnector::new(
            3,
            vec![
                candidate(
                    Some("c5"),
                    "Ada",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Surrounding,
                    5,
                ),
                // Receiving session's own post in surrounding discussion: skipped without closing window.
                candidate(
                    Some("c4"),
                    "office",
                    true,
                    OriginEvidence::Present(own_origin),
                    false,
                    ContextScope::Surrounding,
                    4,
                ),
                // Another thread's tag in surrounding discussion: does NOT close the window.
                candidate(
                    Some("c3"),
                    "Bram",
                    false,
                    OriginEvidence::Absent,
                    true,
                    ContextScope::Surrounding,
                    3,
                ),
                // Another session's account post in surrounding discussion: stays eligible.
                candidate(
                    Some("c2"),
                    "office",
                    true,
                    OriginEvidence::Present(other_origin),
                    false,
                    ContextScope::Surrounding,
                    2,
                ),
                // One more eligible record beyond limit=3 triggers left_out=true.
                candidate(
                    Some("c1"),
                    "Clara",
                    false,
                    OriginEvidence::Absent,
                    false,
                    ContextScope::Surrounding,
                    1,
                ),
            ],
        );

        let captured = capture(
            &conn,
            CaptureScope {
                company: &company,
                connector: "teams",
                conversation: "chan-root-6",
                message: "c6",
                receiving_session: Some(&receiver),
            },
            "new thread",
            RequestContext::default(),
        )
        .await
        .unwrap();
        assert_eq!(ids(&captured), vec![Some("c2"), Some("c3"), Some("c5")]);
        assert!(captured.accompanying.left_out);
    }

    #[test]
    fn effective_attachments_preserves_none_and_replaces_authoritatively_on_some() {
        use super::{Captured, effective_attachments};
        use instrukt_connector::{Attachment, Incoming};

        let notif_att = Attachment {
            id: "n1".into(),
            name: "notif.pdf".into(),
            media_type: "application/pdf".into(),
            size: Some(10),
            locator: None,
        };
        let graph_att = Attachment {
            id: "g1".into(),
            name: "shared.pdf".into(),
            media_type: "application/pdf".into(),
            size: None,
            locator: None,
        };
        let mut incoming = Incoming {
            connector: "teams".into(),
            conversation: "c1".into(),
            message: "m1".into(),
            sender: "u1".into(),
            sender_display: None,
            written_at: t(1),
            text: String::new(),
            is_direct: false,
            thread: None,
            attachments: vec![],
            registration: None,
            reply_reference: None,
            edit: None,
            channel: None,
        };
        // Opening file-only message where notification omitted attachments: Some(vec![graph_att]) supplies it.
        let captured_with_graph = Captured {
            display: None,
            fallback_label: None,
            text: String::new(),
            accompanying: Default::default(),
            attachments: Some(vec![graph_att.clone()]),
            channel: None,
        };
        assert_eq!(
            effective_attachments(&captured_with_graph, &incoming),
            std::slice::from_ref(&graph_att)
        );
        // None preserves notification attachments (Slack).
        incoming.attachments = vec![notif_att.clone()];
        let captured_none = Captured {
            display: None,
            fallback_label: None,
            text: String::new(),
            accompanying: Default::default(),
            attachments: None,
            channel: None,
        };
        assert_eq!(
            effective_attachments(&captured_none, &incoming),
            std::slice::from_ref(&notif_att)
        );
        // Complete empty capture Some(vec![]) replaces notification attachments authoritatively.
        let captured_empty = Captured {
            display: None,
            fallback_label: None,
            text: String::new(),
            accompanying: Default::default(),
            attachments: Some(vec![]),
            channel: None,
        };
        assert!(effective_attachments(&captured_empty, &incoming).is_empty());
    }
}
