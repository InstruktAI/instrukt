//! One retained local consumer delivers both operator attention occurrences.

use std::sync::Arc;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::anomaly::{DeliveryOutcome, OperatorAlert};
use crate::events::{
    EventEnvelope, OperatorAttentionNeeded, OperatorAttentionRequested, ReferenceKind, TypePattern,
};
use crate::interfaces::CompanyPorts;
use crate::transport::EventScope;

pub(crate) const OPERATOR_ALERT_CONSUMER: &str = "operator-alert";

#[derive(Clone)]
pub(crate) struct OperatorAlertDelivery {
    pub env: Env,
    pub company: Option<Arc<dyn CompanyPorts>>,
}

pub(crate) fn consumer(
    home: &Home,
    delivery: Option<OperatorAlertDelivery>,
) -> Result<Consumer, crate::events::TypePatternError> {
    let home = home.clone();
    Ok(Consumer {
        name: OPERATOR_ALERT_CONSUMER.into(),
        interest: Interest {
            patterns: vec![
                TypePattern::parse(OperatorAttentionNeeded::EVENT_TYPE)?,
                TypePattern::parse(OperatorAttentionRequested::EVENT_TYPE)?,
            ],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Session, ReferenceKind::Computer],
            home_kinds: Vec::new(),
        },
        scopes: vec![EventScope::Local],
        reaction: Arc::new(move |event, now| react(&home, delivery.as_ref(), event, now)),
    })
}

fn react(
    home: &Home,
    delivery: Option<&OperatorAlertDelivery>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    let invalid = |error: serde_json::Error| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: format!("invalid {} payload: {error}", event.event_type),
    };
    let data = Value::Object(event.data.clone());
    let alert = match event.event_type.as_str() {
        OperatorAttentionNeeded::EVENT_TYPE => {
            let fact: OperatorAttentionNeeded = serde_json::from_value(data).map_err(invalid)?;
            OperatorAlert::StandingWait {
                session: fact.session,
                role: fact.role,
                home: fact.home,
                summary: fact.summary,
                deep_link: fact.deep_link,
            }
        }
        OperatorAttentionRequested::EVENT_TYPE => {
            let fact: OperatorAttentionRequested = serde_json::from_value(data).map_err(invalid)?;
            let (reference, deep_link) = match fact.session {
                Some(session) => (session.to_string(), fact.deep_link),
                None => (
                    format!("{}:{}", ReferenceKind::Computer.as_str(), event.source),
                    None,
                ),
            };
            OperatorAlert::Explicit {
                reference,
                role: fact.role,
                home: fact.home,
                summary: fact.summary,
                deep_link,
            }
        }
        _ => return Ok(json!({ "ignored": event.event_type })),
    };
    let delivery = delivery.ok_or_else(|| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: "operator-alert delivery context is unavailable".into(),
    })?;
    let served = instrukt_core::config::served(home);
    let loaded;
    let config = match served.as_deref() {
        Some(admitted) => admitted.global(),
        None => {
            loaded = Configuration::load_global(home).map_err(|error| ReactionError {
                stage: OPERATOR_ALERT_CONSUMER.into(),
                detail: error.to_string(),
            })?;
            &loaded
        }
    };
    match crate::anomaly::deliver(
        home,
        config,
        &delivery.env,
        delivery.company.as_deref(),
        &alert,
        now,
    ) {
        Ok(DeliveryOutcome::Delivered) => Ok(json!({ "delivered": true })),
        Ok(DeliveryOutcome::Unconfigured) => Ok(json!({ "delivered": false })),
        Err(error) => Err(ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: error.0,
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use instrukt_core::config::{Admitted, ConnectorNotify, Env, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use instrukt_core::ids::{RoleName, SessionRef};
    use jiff::Timestamp;
    use serde_json::{Value, json};

    use super::{OPERATOR_ALERT_CONSUMER, OperatorAlertDelivery, consumer};
    use crate::events::{EmissionContext, EventEnvelope, EventHomeOwner, OperatorAttentionNeeded};
    use crate::interfaces::{
        CompanyError, CompanyPorts, CompanyStart, CompanySupervision, ConversationConsumerContext,
        ProposalSource, ProposalStoreCondition, UnestablishedProposal,
    };

    struct StubCompany {
        sent: Mutex<Vec<String>>,
        fail: Option<String>,
    }

    impl CompanyPorts for StubCompany {
        fn demand(&self, _: &Admitted) -> bool {
            false
        }
        fn start(&self, _: CompanyStart<'_>) -> Result<Box<dyn CompanySupervision>, CompanyError> {
            Err(CompanyError("unused".into()))
        }
        fn conversation_handler(
            &self,
            _: ConversationConsumerContext,
        ) -> Result<Arc<dyn crate::consumers::KeyedHandler>, CompanyError> {
            Err(CompanyError("unused".into()))
        }
        fn status(&self, _: &Home, _: Timestamp) -> Result<Value, CompanyError> {
            Ok(json!({}))
        }
        fn admitted_proposal(
            &self,
            _: &Home,
            _: &Path,
            _: &instrukt_core::ids::CommitSha,
            _: ProposalSource,
        ) -> Result<bool, CompanyError> {
            Ok(false)
        }
        fn unestablished_proposals(
            &self,
            _: &Home,
            _: &Path,
        ) -> Result<Vec<UnestablishedProposal>, CompanyError> {
            Ok(Vec::new())
        }
        fn proposal_store(
            &self,
            _: &Home,
            _: &Path,
        ) -> Result<ProposalStoreCondition, CompanyError> {
            Ok(ProposalStoreCondition::Usable)
        }
        fn send_operator_alert(
            &self,
            _: &Home,
            _: &Env,
            _: &ConnectorNotify,
            text: &str,
            _: Timestamp,
        ) -> Result<(), CompanyError> {
            if let Some(err) = &self.fail {
                return Err(CompanyError(err.clone()));
            }
            self.sent.lock().unwrap().push(text.to_owned());
            Ok(())
        }
    }

    fn sample_envelope(now: Timestamp) -> EventEnvelope {
        let fact = OperatorAttentionNeeded {
            session: SessionRef::parse("t3:s1").unwrap(),
            role: RoleName::parse("installation-inspector").unwrap(),
            procedure: Some("project/instrukt/procedure/host-upgrade".into()),
            home: crate::standing::BindingHome::Platform,
            episode: "host-upgrade:0.2.0".into(),
            summary: "Host binary upgrade required".into(),
            run_id: Some("run-1".into()),
            deep_link: Some("https://example.test/threads/s1".into()),
        };
        fact.envelope(&EmissionContext {
            source: "computer-1".into(),
            time: now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: Some("t3:s1".into()),
        })
        .unwrap()
    }

    fn home_with_config(body: &str) -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        fsx::atomic_write(
            &home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{body}").as_bytes(),
        )
        .unwrap();
        (dir, home)
    }

    #[test]
    fn interest_matches_own_computer_operator_attention_event() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config("runner:\n  notify: 'off'\n");
        let built = consumer(&home, None).unwrap();
        assert!(
            built
                .interest
                .matches(&sample_envelope(now), "computer-1", None)
        );
    }

    #[test]
    fn interest_ignores_other_computer_operator_attention_event() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config("runner:\n  notify: 'off'\n");
        let built = consumer(&home, None).unwrap();
        assert!(
            !built
                .interest
                .matches(&sample_envelope(now), "other-computer", None)
        );
    }

    #[test]
    fn reaction_acks_unconfigured_notify_as_not_delivered() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config("runner:\n  notify: 'off'\n");
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: None,
            }),
        )
        .unwrap();
        assert_eq!(
            (built.reaction)(&sample_envelope(now), now).unwrap(),
            json!({ "delivered": false })
        );
    }

    #[test]
    fn reaction_delivers_alert_through_configured_company_connector() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(StubCompany {
            sent: Mutex::new(Vec::new()),
            fail: None,
        });
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company.clone()),
            }),
        )
        .unwrap();
        assert_eq!(
            (built.reaction)(&sample_envelope(now), now).unwrap(),
            json!({ "delivered": true })
        );
        assert_eq!(company.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn reaction_returns_error_for_retry_when_connector_fails() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(StubCompany {
            sent: Mutex::new(Vec::new()),
            fail: Some("slack outage".into()),
        });
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company),
            }),
        )
        .unwrap();
        let err = (built.reaction)(&sample_envelope(now), now).unwrap_err();
        assert_eq!(err.stage, OPERATOR_ALERT_CONSUMER);
        assert!(!err.detail.is_empty());
    }
}
