//! One retained consumer delivers local operator attention occurrences and
//! disk-pressure stalls, plus cluster-routed operator alerts originating on
//! designated build computers (`project/instrukt/spec/feature/runner/anomaly-notification`).

use std::sync::Arc;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::machine::MachineId;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::anomaly::{DeliveryOutcome, OperatorAlert, OriginComputer};
use crate::event_log::{self, LastStanding};
use crate::events::{
    EventEnvelope, EventHome, EventRef, OperatorAnomalyReported, OperatorAttentionNeeded,
    OperatorAttentionRequested, ReferenceKind, TypePattern,
};
use crate::interfaces::CompanyPorts;
use crate::maintenance::{UpkeepArea, validate_disk_headroom_stalled};
use crate::state::RunnerState;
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
                TypePattern::parse(OperatorAnomalyReported::EVENT_TYPE)?,
                TypePattern::parse(UpkeepArea::DiskHeadroom.stalled_type())?,
            ],
            own_computer_only: false,
            external_on_reacting: false,
            subject_kinds: vec![
                ReferenceKind::Session,
                ReferenceKind::Computer,
                ReferenceKind::Install,
            ],
            home_kinds: Vec::new(),
        },
        scopes: vec![EventScope::Local, EventScope::Cluster],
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
    let local_id =
        instrukt_core::machine::existing_machine_id(home).map_err(|error| ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: format!("cannot read local machine identity: {error}"),
        })?;
    let is_local = local_id
        .as_ref()
        .is_some_and(|id| id.as_str() == event.source);
    if !is_local
        && (MachineId::parse(&event.source).is_none()
            || !crate::anomaly::can_deliver_remote_alerts(home, config))
    {
        return Ok(json!({ "ignored": event.event_type }));
    }
    let mut outside_pr_target: Option<(String, u64, String)> = None;
    let (alert, origin) = match event.event_type.as_str() {
        OperatorAttentionNeeded::EVENT_TYPE => {
            if event.subject.kind() != ReferenceKind::Session.as_str() {
                return Ok(json!({ "ignored": event.event_type }));
            }
            let data = Value::Object(event.data.clone());
            let fact: OperatorAttentionNeeded = serde_json::from_value(data).map_err(invalid)?;
            let origin = (!is_local)
                .then(|| OriginComputer::new(&event.source, fact.computer_name.as_deref()));
            (
                OperatorAlert::StandingWait {
                    session: fact.session,
                    role: fact.role,
                    home: fact.home,
                    summary: fact.summary,
                    deep_link: fact.deep_link,
                },
                origin,
            )
        }
        OperatorAttentionRequested::EVENT_TYPE => {
            if event.subject.kind() != ReferenceKind::Session.as_str()
                && event.subject.kind() != ReferenceKind::Computer.as_str()
            {
                return Ok(json!({ "ignored": event.event_type }));
            }
            let data = Value::Object(event.data.clone());
            let fact: OperatorAttentionRequested = serde_json::from_value(data).map_err(invalid)?;
            let parsed_outside = if fact.session.is_none() {
                parse_outside_pr_episode(&fact.episode)
            } else {
                None
            };
            if parsed_outside.is_some() && !is_local {
                return Ok(json!({ "ignored": event.event_type }));
            }
            if let Some((ref project, pr_number, ref head_sha)) = parsed_outside
                && !outside_pr_still_pending_notification(home, project, pr_number, head_sha)
            {
                return Ok(json!({ "delivered": false, "stale": true }));
            }
            let (reference, deep_link) = match fact.session {
                Some(session) => (session.to_string(), fact.deep_link),
                None if parsed_outside.is_some() => (fact.episode.clone(), fact.deep_link),
                None => (
                    format!("{}:{}", ReferenceKind::Computer.as_str(), event.source),
                    None,
                ),
            };
            outside_pr_target = parsed_outside;
            let origin = (!is_local)
                .then(|| OriginComputer::new(&event.source, fact.computer_name.as_deref()));
            (
                OperatorAlert::Explicit {
                    reference,
                    role: fact.role,
                    home: fact.home,
                    summary: fact.summary,
                    deep_link,
                },
                origin,
            )
        }
        OperatorAnomalyReported::EVENT_TYPE => {
            let expected_subject =
                EventRef::new(ReferenceKind::Computer, &event.source).map_err(|_| {
                    ReactionError {
                        stage: OPERATOR_ALERT_CONSUMER.into(),
                        detail: "cannot form anomaly computer subject".into(),
                    }
                })?;
            if event.home != EventHome::None || event.subject != expected_subject {
                return Ok(json!({ "ignored": event.event_type }));
            }
            let data = Value::Object(event.data.clone());
            let fact: OperatorAnomalyReported = serde_json::from_value(data).map_err(invalid)?;
            let valid_ref =
                crate::anomaly::validate_anomaly_reference(&fact.reference).map_err(|reason| {
                    ReactionError {
                        stage: OPERATOR_ALERT_CONSUMER.into(),
                        detail: reason.into(),
                    }
                })?;
            let reference = if !is_local && !valid_ref.contains(&event.source) {
                format!("computer:{} {valid_ref}", event.source)
            } else {
                valid_ref
            };
            let origin = (!is_local)
                .then(|| OriginComputer::new(&event.source, fact.computer_name.as_deref()));
            (
                OperatorAlert::Anomaly {
                    reference,
                    deep_link: fact.deep_link,
                },
                origin,
            )
        }
        event_type if event_type == UpkeepArea::DiskHeadroom.stalled_type() => {
            let decision = if is_local {
                prepare_disk_headroom_alert(home, event)?
            } else {
                prepare_remote_disk_headroom_alert(event)?
            };
            match decision {
                DiskAlertDecision::Deliver(alert) => {
                    let origin = (!is_local).then(|| OriginComputer::new(&event.source, None));
                    (alert, origin)
                }
                DiskAlertDecision::Ignored => return Ok(json!({ "ignored": event.event_type })),
                DiskAlertDecision::Stale => {
                    return Ok(json!({ "delivered": false, "stale": true }));
                }
            }
        }
        _ => return Ok(json!({ "ignored": event.event_type })),
    };
    let delivery = delivery.ok_or_else(|| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: "operator-alert delivery context is unavailable".into(),
    })?;
    match crate::anomaly::deliver_with_origin(
        home,
        config,
        &delivery.env,
        delivery.company.as_deref(),
        &alert,
        origin.as_ref(),
        now,
    ) {
        Ok(DeliveryOutcome::Delivered) => {
            if let Some((project, pr_number, head_sha)) = outside_pr_target {
                mark_outside_pr_notified(home, &project, pr_number, &head_sha, now)?;
            }
            Ok(json!({ "delivered": true }))
        }
        Ok(DeliveryOutcome::Unconfigured) => Ok(json!({ "delivered": false })),
        Err(error) => Err(ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: error.0,
        }),
    }
}

fn parse_outside_pr_episode(episode: &str) -> Option<(String, u64, String)> {
    let rest = episode.strip_prefix("outside-pr:")?;
    let mut parts = rest.split(':');
    let proj_pr = parts.next()?;
    let head_sha = parts.next()?;
    let (project, pr_str) = proj_pr.rsplit_once('/')?;
    let pr_number: u64 = pr_str.parse().ok()?;
    if project.is_empty()
        || head_sha.len() != 40
        || !head_sha.chars().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some((project.to_owned(), pr_number, head_sha.to_owned()))
}

fn outside_pr_still_pending_notification(
    home: &Home,
    project: &str,
    pr_number: u64,
    head_sha: &str,
) -> bool {
    let Ok(Some(db)) = instrukt_core::state_db::StateRead::open(home) else {
        return true;
    };
    let row: Option<(Option<String>, Option<String>, Option<String>)> = db
        .conn()
        .query_row(
            "SELECT o.decision, o.notified_at, o.assessment_json
             FROM outside_pull_requests o
             WHERE o.project = ?1 AND o.pr_number = ?2 AND o.head_sha = ?3
               AND NOT EXISTS (
                   SELECT 1 FROM outside_pull_requests d
                   WHERE d.project = o.project AND d.pr_number = o.pr_number
                     AND d.decision IS NOT NULL
               )",
            instrukt_core::state_db::rusqlite::params![project, pr_number as i64, head_sha],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    match row {
        Some((None, None, Some(_))) => {}
        _ => return false,
    }
    if let Ok(slug) = instrukt_core::ids::ProjectSlug::parse(project) {
        let state = RunnerState::new(home);
        if let Ok(pulls) = crate::review::load_cached_open_pulls(&state, &slug) {
            return pulls.iter().any(|pull| {
                pull["number"].as_u64() == Some(pr_number)
                    && pull["head"]["sha"].as_str() == Some(head_sha)
            });
        }
    }
    true
}

fn mark_outside_pr_notified(
    home: &Home,
    project: &str,
    pr_number: u64,
    head_sha: &str,
    now: Timestamp,
) -> Result<(), ReactionError> {
    let state = RunnerState::new(home);
    let db_path = home.state_db_file();
    let now_str = now.to_string();
    state
        .write::<_, crate::state::StateError>(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET notified_at = ?4, updated_at = ?4
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3
                   AND notified_at IS NULL",
                instrukt_core::state_db::rusqlite::params![
                    project,
                    pr_number as i64,
                    head_sha,
                    now_str,
                ],
            )
            .map_err(instrukt_core::state_db::StateDbError::sqlite(&db_path))?;
            Ok(())
        })
        .map_err(|error| ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: format!("cannot record outside PR notification delivery: {error}"),
        })
}

enum DiskAlertDecision {
    Deliver(OperatorAlert),
    Ignored,
    Stale,
}

fn prepare_disk_headroom_alert(
    home: &Home,
    event: &EventEnvelope,
) -> Result<DiskAlertDecision, ReactionError> {
    let local_id = instrukt_core::machine::existing_machine_id(home)
        .map_err(|error| ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: format!("cannot read local machine identity: {error}"),
        })?
        .ok_or_else(|| ReactionError {
            stage: OPERATOR_ALERT_CONSUMER.into(),
            detail: "local machine identity is absent".into(),
        })?;
    let expected_subject = EventRef::new(
        ReferenceKind::Install,
        &format!("{}/instrukt", local_id.as_str()),
    )
    .map_err(|_| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: "cannot form local install subject".into(),
    })?;
    if event.source != local_id.as_str()
        || event.home != EventHome::None
        || event.subject != expected_subject
    {
        return Ok(DiskAlertDecision::Ignored);
    }

    let payload = validate_disk_headroom_stalled(&event.data).map_err(|reason| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: reason.into(),
    })?;

    let state = RunnerState::new(home);
    let standing = event_log::latest_upkeep_standing(
        &state,
        UpkeepArea::DiskHeadroom.stalled_type(),
        UpkeepArea::DiskHeadroom.recovered_type(),
        None,
        local_id.as_str(),
        &expected_subject,
    )
    .map_err(|error| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: format!("cannot read disk headroom standing: {error}"),
    })?;

    match standing {
        LastStanding::Stuck { stalled_id, .. } if stalled_id == event.id => {}
        LastStanding::Stuck { .. } | LastStanding::NotStuck { .. } => {
            return Ok(DiskAlertDecision::Stale);
        }
    }

    let reference =
        crate::host_resources::format_alert_reference(&event.id, &payload).map_err(|reason| {
            ReactionError {
                stage: OPERATOR_ALERT_CONSUMER.into(),
                detail: reason.into(),
            }
        })?;
    Ok(DiskAlertDecision::Deliver(OperatorAlert::Anomaly {
        reference,
        deep_link: None,
    }))
}

fn prepare_remote_disk_headroom_alert(
    event: &EventEnvelope,
) -> Result<DiskAlertDecision, ReactionError> {
    let expected_subject = EventRef::new(
        ReferenceKind::Install,
        &format!("{}/instrukt", event.source),
    )
    .map_err(|_| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: "cannot form remote install subject".into(),
    })?;
    if event.home != EventHome::None || event.subject != expected_subject {
        return Ok(DiskAlertDecision::Ignored);
    }
    let payload = validate_disk_headroom_stalled(&event.data).map_err(|reason| ReactionError {
        stage: OPERATOR_ALERT_CONSUMER.into(),
        detail: reason.into(),
    })?;
    let reference =
        crate::host_resources::format_remote_alert_reference(&event.id, &event.source, &payload)
            .map_err(|reason| ReactionError {
                stage: OPERATOR_ALERT_CONSUMER.into(),
                detail: reason.into(),
            })?;
    Ok(DiskAlertDecision::Deliver(OperatorAlert::Anomaly {
        reference,
        deep_link: None,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use instrukt_core::config::{Env, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use instrukt_core::ids::{RoleName, SessionRef};
    use jiff::Timestamp;
    use serde_json::json;

    use super::{OPERATOR_ALERT_CONSUMER, OperatorAlertDelivery, consumer};
    use crate::events::{EmissionContext, EventEnvelope, EventHomeOwner, OperatorAttentionNeeded};
    use crate::test_doubles::FakeCompanyPorts;

    const LOCAL_COMPUTER: &str = "11111111111111111111111111111111";
    const BUILD_COMPUTER: &str = "22222222222222222222222222222222";

    fn sample_envelope(now: Timestamp) -> EventEnvelope {
        sample_envelope_from(LOCAL_COMPUTER, None, now)
    }

    fn sample_envelope_from(
        source: &str,
        computer_name: Option<&str>,
        now: Timestamp,
    ) -> EventEnvelope {
        let fact = OperatorAttentionNeeded {
            session: SessionRef::parse("t3:s1").unwrap(),
            role: RoleName::parse("installation-inspector").unwrap(),
            procedure: Some("project/instrukt/procedure/host-upgrade".into()),
            home: crate::standing::BindingHome::Platform,
            episode: "host-upgrade:0.2.0".into(),
            summary: "Host binary upgrade required".into(),
            run_id: Some("run-1".into()),
            deep_link: Some("https://example.test/threads/s1".into()),
            computer_name: computer_name.map(str::to_owned),
        };
        fact.envelope(&EmissionContext {
            source: source.into(),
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
        fsx::atomic_write(
            &home.machine_id_file(),
            format!("{LOCAL_COMPUTER}\n").as_bytes(),
        )
        .unwrap();
        (dir, home)
    }

    #[test]
    fn interest_matches_local_and_remote_operator_attention_events() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config("runner:\n  notify: 'off'\n");
        let built = consumer(&home, None).unwrap();
        assert!(
            built
                .interest
                .matches(&sample_envelope(now), LOCAL_COMPUTER, None)
        );
        assert!(built.interest.matches(
            &sample_envelope_from(BUILD_COMPUTER, None, now),
            LOCAL_COMPUTER,
            None
        ));
    }

    #[test]
    fn remote_operator_attention_delivers_on_cluster_home_with_computer_attribution() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(FakeCompanyPorts::new());
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company.clone()),
            }),
        )
        .unwrap();
        let remote = sample_envelope_from(BUILD_COMPUTER, Some("BuilderOne"), now);
        assert_eq!(
            (built.reaction)(&remote, now).unwrap(),
            json!({ "delivered": true })
        );
        let messages = company.sent_alerts();
        assert_eq!(messages.len(), 1);
        insta::assert_snapshot!(messages[0].1, @"
        Instrukt operator attention needed (installation-inspector · platform)
        Host binary upgrade required
        Computer: BuilderOne (22222222222222222222222222222222)
        Ref: t3:s1
        Link: https://example.test/threads/s1
        ");
    }

    #[test]
    fn remote_operator_attention_is_ignored_on_build_computer_or_guest_or_without_cluster() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let remote = sample_envelope_from(BUILD_COMPUTER, Some("BuilderOne"), now);
        for yaml in [
            // Build computer never delivers remote alerts even if notify is set.
            "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  build_computer: true\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
            // Guest environment never delivers remote alerts.
            "installation:\n  guest: true\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
            // Without nats.cluster.url configured, foreign events are ignored.
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        ] {
            let (_dir, home) = home_with_config(yaml);
            let company = Arc::new(FakeCompanyPorts::new());
            let built = consumer(
                &home,
                Some(OperatorAlertDelivery {
                    env: Env::default(),
                    company: Some(company.clone()),
                }),
            )
            .unwrap();
            assert_eq!(
                (built.reaction)(&remote, now).unwrap(),
                json!({ "ignored": crate::events::OperatorAttentionNeeded::EVENT_TYPE })
            );
            assert!(company.sent_alerts().is_empty());
        }
    }

    #[test]
    fn remote_outside_pr_episode_is_ignored_so_home_db_is_untouched() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(FakeCompanyPorts::new());
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company.clone()),
            }),
        )
        .unwrap();
        let envelope = crate::events::OperatorAttentionRequested {
            session: None,
            role: None,
            home: Some(crate::standing::BindingHome::Project(
                instrukt_core::ids::ProjectSlug::parse("demo").unwrap(),
            )),
            episode: format!("outside-pr:demo/42:{}:12345678", "a".repeat(40)),
            summary: "Outside PR ready".into(),
            run_id: None,
            deep_link: Some("https://github.com/example/demo/pull/42".into()),
            computer_name: None,
        }
        .envelope(&EmissionContext {
            source: BUILD_COMPUTER.into(),
            time: now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        })
        .unwrap();
        assert_eq!(
            (built.reaction)(&envelope, now).unwrap(),
            json!({ "ignored": crate::events::OperatorAttentionRequested::EVENT_TYPE })
        );
        assert!(company.sent_alerts().is_empty());
    }

    #[test]
    fn remote_anomaly_and_disk_headroom_deliver_with_origin_computer_attribution() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(FakeCompanyPorts::new());
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company.clone()),
            }),
        )
        .unwrap();
        let anomaly_env = crate::events::OperatorAnomalyReported {
            reference: "self-update:failed:install:0.2.0".into(),
            deep_link: None,
            computer_name: Some("BuilderOne".into()),
        }
        .envelope(&EmissionContext {
            source: BUILD_COMPUTER.into(),
            time: now,
            project_owner: EventHomeOwner::None,
            caller_session: None,
        })
        .unwrap();
        assert_eq!(
            (built.reaction)(&anomaly_env, now).unwrap(),
            json!({ "delivered": true })
        );
        let disk_env = disk_stall_envelope(BUILD_COMPUTER, &"1".repeat(64), now).unwrap();
        assert_eq!(
            (built.reaction)(&disk_env, now).unwrap(),
            json!({ "delivered": true })
        );
        let messages = company.sent_alerts();
        assert_eq!(messages.len(), 2);
        insta::assert_snapshot!(messages[0].1, @"
        Instrukt anomaly alert
        Computer: BuilderOne (22222222222222222222222222222222)
        Ref: computer:22222222222222222222222222222222 self-update:failed:install:0.2.0
        ");
        insta::assert_snapshot!(messages[1].1.replace(&"1".repeat(64), "[OCCURRENCE_ID]"), @"
        Instrukt anomaly alert
        Computer: 22222222222222222222222222222222
        Ref: disk-headroom computer=22222222222222222222222222222222 occ=[OCCURRENCE_ID] dev=16777234 root=home avail=12.0GiB floor=30.0GiB top=home:state:5.0GiB,project:0123456789abcdef:3.0GiB partial=false inspect=instrukt events status
        ");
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
        let company = Arc::new(FakeCompanyPorts::new());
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
        assert_eq!(company.sent_alerts().len(), 1);
    }

    #[test]
    fn reaction_returns_error_for_retry_when_connector_fails() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home) = home_with_config(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = Arc::new(FakeCompanyPorts::new().with_failing_alert("slack outage"));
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

    fn disk_stall_payload() -> crate::maintenance::DiskHeadroomStalled {
        crate::maintenance::DiskHeadroomStalled {
            stuck_state: "a".repeat(64),
            floor_bytes: 30 * instrukt_core::config::BYTES_PER_GIB,
            available_bytes: 12 * instrukt_core::config::BYTES_PER_GIB,
            volume: crate::maintenance::DiskVolumeRef {
                device: 16777234,
                root: "home".into(),
            },
            directories: vec![
                crate::maintenance::DiskDirectoryEstimate {
                    label: "home:state".into(),
                    size_bytes: 5 * instrukt_core::config::BYTES_PER_GIB,
                },
                crate::maintenance::DiskDirectoryEstimate {
                    label: "project:0123456789abcdef".into(),
                    size_bytes: 3 * instrukt_core::config::BYTES_PER_GIB,
                },
            ],
            partial: false,
        }
    }

    fn disk_stall_envelope(
        source: &str,
        occurrence_id: &str,
        now: Timestamp,
    ) -> Result<EventEnvelope, Box<dyn std::error::Error>> {
        let fact = crate::maintenance::UpkeepFact::DiskHeadroomStalled(disk_stall_payload());
        Ok(fact.envelope(
            &EmissionContext {
                source: source.to_owned(),
                time: now,
                project_owner: EventHomeOwner::None,
                caller_session: None,
            },
            occurrence_id.to_owned(),
        )?)
    }

    #[test]
    fn disk_headroom_interest_matches_stalled_only_and_rejects_recovered()
    -> Result<(), Box<dyn std::error::Error>> {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse()?;
        let (_dir, home) = home_with_config("runner:\n  notify: 'off'\n");
        let built = consumer(&home, None)?;
        let stalled = disk_stall_envelope(LOCAL_COMPUTER, &"1".repeat(64), now)?;
        assert!(built.interest.matches(&stalled, LOCAL_COMPUTER, None));
        assert!(built.interest.matches(&stalled, BUILD_COMPUTER, None));

        let recovered = crate::maintenance::UpkeepFact::InstallRecovered {
            area: crate::maintenance::UpkeepArea::DiskHeadroom,
            payload: crate::maintenance::InstallUpkeepRecovered {
                stuck_state: "a".repeat(64),
            },
        }
        .envelope(
            &EmissionContext {
                source: LOCAL_COMPUTER.into(),
                time: now,
                project_owner: EventHomeOwner::None,
                caller_session: None,
            },
            "2".repeat(64),
        )?;
        assert!(!built.interest.matches(&recovered, LOCAL_COMPUTER, None));
        Ok(())
    }

    struct DiskAlertFixture {
        _dir: tempfile::TempDir,
        home: Home,
        local_id: String,
        state: crate::state::RunnerState,
        company: Arc<FakeCompanyPorts>,
        built: crate::consumers::Consumer,
        now: Timestamp,
    }

    fn disk_alert_fixture() -> Result<DiskAlertFixture, Box<dyn std::error::Error>> {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse()?;
        let (dir, home) = home_with_config(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let local_id = instrukt_core::machine::machine_id(&home)?.to_string();
        let state = crate::state::RunnerState::new(&home);
        let company = Arc::new(FakeCompanyPorts::new());
        let built = consumer(
            &home,
            Some(OperatorAlertDelivery {
                env: Env::default(),
                company: Some(company.clone()),
            }),
        )?;
        Ok(DiskAlertFixture {
            _dir: dir,
            home,
            local_id,
            state,
            company,
            built,
            now,
        })
    }

    fn commit_open_disk_stall(fx: &DiskAlertFixture) -> Result<String, Box<dyn std::error::Error>> {
        let initial = crate::maintenance::read_local_standing(
            &fx.home,
            &fx.state,
            crate::maintenance::UpkeepArea::DiskHeadroom,
            None,
        )?;
        let crate::maintenance::ObserveOutcome::Committed { occurrence_id } = initial
            .commit_observation(
                &fx.home,
                &fx.state,
                fx.now,
                crate::maintenance::AnnouncePolicy::DeferToWake,
                crate::maintenance::UpkeepObservation::stuck(
                    "a".repeat(64),
                    crate::maintenance::UpkeepFact::DiskHeadroomStalled(disk_stall_payload()),
                ),
            )?
        else {
            return Err("expected committed disk headroom stall".into());
        };
        Ok(occurrence_id)
    }

    #[test]
    fn disk_headroom_reaction_ignores_project_home_envelope()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let mut wrong_home = disk_stall_envelope(&fx.local_id, &"1".repeat(64), fx.now)?;
        wrong_home.home =
            crate::events::EventHome::Project(instrukt_core::ids::ProjectSlug::parse("demo")?);
        assert_eq!(
            (fx.built.reaction)(&wrong_home, fx.now)?,
            json!({ "ignored": crate::maintenance::UpkeepArea::DiskHeadroom.stalled_type() })
        );
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_ignores_foreign_computer_envelope()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let foreign = disk_stall_envelope("foreign-computer", &"1".repeat(64), fx.now)?;
        assert_eq!(
            (fx.built.reaction)(&foreign, fx.now)?,
            json!({ "ignored": crate::maintenance::UpkeepArea::DiskHeadroom.stalled_type() })
        );
        Ok(())
    }

    #[test]
    fn operator_attention_reaction_ignores_install_subject()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let mut bad_attention_subject = sample_envelope(fx.now);
        bad_attention_subject.subject = crate::events::EventRef::new(
            crate::events::ReferenceKind::Install,
            &format!("{}/instrukt", fx.local_id),
        )?;
        assert_eq!(
            (fx.built.reaction)(&bad_attention_subject, fx.now)?,
            json!({ "ignored": crate::events::OperatorAttentionNeeded::EVENT_TYPE })
        );
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_rejects_invalid_label_without_echoing_untrusted_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let secret_marker = "TOP_SECRET_CUSTOMER_PATH_XYZ";
        let mut bad_label = disk_stall_envelope(&fx.local_id, &"1".repeat(64), fx.now)?;
        bad_label.data["volume"]["root"] = json!(secret_marker);
        let err = match (fx.built.reaction)(&bad_label, fx.now) {
            Err(err) => err,
            Ok(val) => return Err(format!("expected bad label error, got {val}").into()),
        };
        assert!(!err.detail.contains(secret_marker));
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_rejects_unknown_field_without_echoing_untrusted_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let secret_marker = "TOP_SECRET_CUSTOMER_PATH_XYZ";
        let mut extra_field = disk_stall_envelope(&fx.local_id, &"1".repeat(64), fx.now)?;
        extra_field
            .data
            .insert("injected".into(), json!(secret_marker));
        let err = match (fx.built.reaction)(&extra_field, fx.now) {
            Err(err) => err,
            Ok(val) => return Err(format!("expected unknown field error, got {val}").into()),
        };
        assert!(!err.detail.contains(secret_marker));
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_rejects_non_shortfall_payload()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let mut not_below = disk_stall_envelope(&fx.local_id, &"1".repeat(64), fx.now)?;
        not_below.data["available_bytes"] = not_below.data["floor_bytes"].clone();
        assert!((fx.built.reaction)(&not_below, fx.now).is_err());
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_skips_stale_occurrence_without_open_stall()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let stale_env = disk_stall_envelope(&fx.local_id, &"1".repeat(64), fx.now)?;
        assert_eq!(
            (fx.built.reaction)(&stale_env, fx.now)?,
            json!({ "delivered": false, "stale": true })
        );
        assert!(fx.company.sent_alerts().is_empty());
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_delivers_open_stall_once_with_bounded_reference()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let occurrence_id = commit_open_disk_stall(&fx)?;
        let matching_env = disk_stall_envelope(&fx.local_id, &occurrence_id, fx.now)?;
        assert_eq!(
            (fx.built.reaction)(&matching_env, fx.now)?,
            json!({ "delivered": true })
        );
        let messages = fx.company.sent_alerts();
        assert_eq!(messages.len(), 1);
        let normalized = messages[0].1.replace(&occurrence_id, "[OCCURRENCE_ID]");
        insta::assert_snapshot!(normalized, @r"
        Instrukt anomaly alert
        Ref: disk-headroom occ=[OCCURRENCE_ID] dev=16777234 root=home avail=12.0GiB floor=30.0GiB top=home:state:5.0GiB,project:0123456789abcdef:3.0GiB partial=false inspect=instrukt events status
        ");
        Ok(())
    }

    #[test]
    fn disk_headroom_reaction_skips_closed_occurrence_after_recovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let fx = disk_alert_fixture()?;
        let occurrence_id = commit_open_disk_stall(&fx)?;
        let while_open = crate::maintenance::read_local_standing(
            &fx.home,
            &fx.state,
            crate::maintenance::UpkeepArea::DiskHeadroom,
            None,
        )?;
        let _ = while_open.commit_observation(
            &fx.home,
            &fx.state,
            fx.now,
            crate::maintenance::AnnouncePolicy::DeferToWake,
            crate::maintenance::UpkeepObservation::Clear,
        )?;
        let closed_env = disk_stall_envelope(&fx.local_id, &occurrence_id, fx.now)?;
        assert_eq!(
            (fx.built.reaction)(&closed_env, fx.now)?,
            json!({ "delivered": false, "stale": true })
        );
        assert!(fx.company.sent_alerts().is_empty());
        Ok(())
    }
}
