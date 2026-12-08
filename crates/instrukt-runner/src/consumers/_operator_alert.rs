//! Retained local NATS consumer delivering `runner.operator_attention_needed`
//! events through global `runner.notify` (command or company connector).

use std::sync::Arc;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::anomaly::{DeliveryOutcome, OperatorAlert};
use crate::events::{EventEnvelope, OperatorAttentionNeeded, ReferenceKind, TypePattern};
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
            patterns: vec![TypePattern::parse(OperatorAttentionNeeded::EVENT_TYPE)?],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Session],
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
    if event.event_type != OperatorAttentionNeeded::EVENT_TYPE {
        return Ok(json!({ "ignored": event.event_type }));
    }
    let fact: OperatorAttentionNeeded = serde_json::from_value(Value::Object(event.data.clone()))
        .map_err(|error| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: format!("invalid {} payload: {error}", event.event_type),
    })?;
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
    let alert = OperatorAlert {
        reference: fact.session.to_string(),
        summary: Some(fact.summary),
        role: Some(fact.role.to_string()),
        home: Some(fact.home.key()),
        deep_link: fact.deep_link,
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

    #[test]
    fn consumer_delivers_acks_unconfigured_and_errors_for_retry_on_failure() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let envelope = sample_envelope(now);

        // Unconfigured ('off') returns Ok({"delivered": false}).
        let dir_off = tempfile::tempdir().unwrap();
        let home_off = Home::at_user_home(dir_off.path().to_path_buf());
        fsx::atomic_write(
            &home_off.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify: 'off'\n")
                .as_bytes(),
        )
        .unwrap();
        let off_consumer = consumer(
            &home_off,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: None,
            }),
        )
        .unwrap();
        assert!(off_consumer.interest.matches(&envelope, "computer-1", None));
        assert!(
            !off_consumer
                .interest
                .matches(&envelope, "other-computer", None)
        );
        assert_eq!(
            (off_consumer.reaction)(&envelope, now).unwrap(),
            json!({ "delivered": false })
        );

        // Connector configured: succeeds and returns Ok({"delivered": true}).
        let dir_ok = tempfile::tempdir().unwrap();
        let home_ok = Home::at_user_home(dir_ok.path().to_path_buf());
        fsx::atomic_write(
            &home_ok.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n"
            )
            .as_bytes(),
        )
        .unwrap();
        let company_ok = Arc::new(StubCompany {
            sent: Mutex::new(Vec::new()),
            fail: None,
        });
        let ok_consumer = consumer(
            &home_ok,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company_ok.clone()),
            }),
        )
        .unwrap();
        assert_eq!(
            (ok_consumer.reaction)(&envelope, now).unwrap(),
            json!({ "delivered": true })
        );
        assert_eq!(company_ok.sent.lock().unwrap().len(), 1);

        // Connector failure returns Err(ReactionError) so NATS retries / DLQs.
        let company_fail = Arc::new(StubCompany {
            sent: Mutex::new(Vec::new()),
            fail: Some("slack outage".into()),
        });
        let fail_consumer = consumer(
            &home_ok,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company_fail),
            }),
        )
        .unwrap();
        let err = (fail_consumer.reaction)(&envelope, now).unwrap_err();
        assert_eq!(err.stage, OPERATOR_ALERT_CONSUMER);
        assert_eq!(err.detail, "slack outage");
    }
}
