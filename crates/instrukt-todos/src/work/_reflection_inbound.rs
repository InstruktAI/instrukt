//! Inbound GitHub issue control ingestion for
//! [`super::_reflection_session::ReflectionSession`]: reading issue metadata
//! and events under `reflection.lock`, applying attributable `on-hold` label
//! actions once each, and flagging drifted output labels.

use instrukt_core::github::Bot;
use instrukt_core::publication::EvalFingerprint;
use jiff::Timestamp;

use super::_error::WorkError;
use super::_reflect;
use super::_reflection_session::{ReflectionSession, Remote};
use super::_store::{IssueRef, ReflectionLock};
use crate::evidence::{Actor, ModelProvenance, TodoStatus};

impl ReflectionSession<'_> {
    /// Reads item `index`'s issue for `on-hold` label controls and output-label
    /// drift (`github-record`, Reading GitHub). GET-only on GitHub.
    pub(super) fn pull_through(
        &mut self,
        _lock: &ReflectionLock,
        index: usize,
    ) -> Result<(), WorkError> {
        let id = self.session.items[index].record.id.clone();
        if self.session.uncommitted(index) {
            return Ok(());
        }
        if let Some(live) = self.session.store.item(&id)? {
            self.session.take_row(index, live);
        }
        let mut read = self.session.items[index].reflection.clone();
        let result = match self.remote.as_ref() {
            Some(Remote::Client { gh, down: None }) => _reflect::read_issue(gh, &mut read),
            _ => return Ok(()),
        };
        let fresh = match result {
            Err(err) => {
                self.note(err);
                return Ok(());
            }
            Ok(Some(fresh)) => fresh,
            Ok(None) => {
                if read.issue.is_none() && self.session.items[index].reflection.issue.is_some() {
                    // The issue is gone: the next flush reflects the item again.
                    let row = self
                        .session
                        .store
                        .amend_reflection(&id, |r| *r = read.clone())?;
                    self.session.learned(row);
                    return Ok(());
                }
                if read.issue.is_some() {
                    // Read, and unchanged since its last read.
                    let now = self.session.now;
                    self.session.amend(index, |r| r.refreshed_at = Some(now))?;
                }
                return Ok(());
            }
        };
        let fresh_etag = read.etag.take();
        // While the todo's withdrawal is open, what the issue asks of it
        // waits: once withdrawal commits, the runner stops reading its issue;
        // if a refusal removes the intent or the todo is later reactivated,
        // the dropped ETag ensures the next reflection read finds anything
        // still outstanding (`state-database`, `withdrawal_intents`).
        if self.session.store.withdrawal_intent(&id)?.is_some() {
            return Ok(());
        }
        let events = self.answer_label_actions(index)?;
        let held = self.session.items[index].reflection.clone();
        let (events_page, events_last, events_outstanding) = match &events {
            Some(events) => {
                let (page, last) = super::_positions::next_events_position(
                    (held.events_page, held.events_last),
                    events,
                );
                (
                    page,
                    last,
                    events.iter().any(|(_, _, outstanding)| *outstanding),
                )
            }
            None => (held.events_page, held.events_last, true),
        };
        let defer_on_hold = events.is_none() || events_outstanding;
        if defer_on_hold {
            self.defer_on_hold.insert(id.clone());
        }
        self.restore_output_labels(index, &fresh.issue, defer_on_hold)?;
        let etag = (!events_outstanding).then_some(fresh_etag).flatten();
        tracing::debug!(
            event = "work_issue_read",
            project = %self.session.project.slug,
            todo = %self.session.items[index].record.slug,
            events = events.as_ref().map_or(0, Vec::len),
            outstanding = events_outstanding,
            "issue label controls read from GitHub"
        );
        let now = self.session.now;
        self.session.amend(index, |r| {
            r.refreshed_at = Some(now);
            r.events_page = events_page;
            r.events_last = events_last;
            r.etag.clone_from(&etag);
        })
    }

    /// Marks item `index` pending when `snapshot`, its issue as just read,
    /// carries other output labels than the record shows. While `defer_on_hold`
    /// is true (inbound `on-hold` actions remain unread or unverified), excludes
    /// `on-hold` from drift detection so an unverified edit is not overwritten.
    fn restore_output_labels(
        &mut self,
        index: usize,
        snapshot: &serde_json::Value,
        defer_on_hold: bool,
    ) -> Result<(), WorkError> {
        let expected = super::_envelope::issue(&self.session.items[index].record).labels;
        if output_labels_drifted(&expected, snapshot, defer_on_hold) {
            self.session
                .amend(index, |reflection| reflection.pending = true)?;
        }
        Ok(())
    }

    /// Applies the attributable `on-hold` label actions read from item
    /// `index`'s issue once each, in their source order.
    fn answer_label_actions(
        &mut self,
        index: usize,
    ) -> Result<Option<Vec<super::_positions::EventRead>>, WorkError> {
        let Some(issue) = self.session.items[index].reflection.issue else {
            return Ok(Some(Vec::new()));
        };
        let bots = match self.session.work.github.configured_bots() {
            Ok(bots) => bots,
            Err(error) => {
                tracing::warn!(
                    event = "github_configured_bots_unreadable",
                    issue = issue.number,
                    error = %error,
                    "failing closed on inbound on-hold actions until configured GitHub App bot identities are readable"
                );
                self.note(super::_github::GitHubError::from(error));
                return Ok(None);
            }
        };
        let result = match self.remote.as_ref() {
            Some(Remote::Client { gh, down: None }) => {
                _reflect::read_events(gh, issue, &self.session.items[index].reflection)
            }
            _ => return Ok(None),
        };
        let events = match result {
            Ok(events) => events,
            Err(error) => {
                tracing::warn!(event="github_label_actions_unreadable",issue=issue.number,error=%error);
                self.note(error);
                return Ok(None);
            }
        };
        let mut read = Vec::with_capacity(events.len());
        let mut blocked = false;
        for (page, action) in events {
            let Some(id) = action["id"].as_u64() else {
                continue;
            };
            if blocked {
                read.push((page, id, true));
                continue;
            }
            let applied = self.answer_label_action(index, issue, id, &action, &bots)?;
            blocked = !applied;
            read.push((page, id, !applied));
        }
        Ok(Some(read))
    }

    /// Applies one event `action` (identity `id`) read from item `index`'s
    /// `issue`; `false` while it stays outstanding.
    fn answer_label_action(
        &mut self,
        index: usize,
        issue: IssueRef,
        id: u64,
        action: &serde_json::Value,
        bots: &[Bot],
    ) -> Result<bool, WorkError> {
        if action["label"]["name"].as_str() != Some("on-hold") {
            return Ok(true);
        }
        let (Some(login), Some(kind), Some(at)) = (
            action["actor"]["login"].as_str(),
            action["event"].as_str(),
            action["created_at"].as_str(),
        ) else {
            tracing::warn!(event = "github_hold_unattributed", issue = issue.number);
            return Ok(true);
        };
        if !matches!(kind, "labeled" | "unlabeled")
            || self.session.items[index]
                .record
                .label_actions
                .iter()
                .any(|a| a.issue == issue.number && a.id == id)
            || self.session.store.label_seen(issue.number, id)?
        {
            return Ok(true);
        }
        if is_configured_bot(bots, &action["actor"]) {
            tracing::debug!(
                event = "github_on_hold_bot_ignored",
                issue = issue.number,
                login,
                kind,
                "ignoring instrukt App bot on-hold label action"
            );
            return self.session.store.ignore_label(
                &self.session.items[index].record,
                issue.number,
                id,
                kind,
                login,
                at,
            );
        }
        let source_at = match at.parse::<Timestamp>() {
            Ok(at) => at,
            Err(error) => {
                tracing::warn!(event="github_hold_invalid_time",error=%error);
                return Ok(true);
            }
        };
        let permission = match self.remote.as_ref() {
            Some(Remote::Client { gh, down: None }) => gh.can_write(login),
            _ => return Ok(false),
        };
        let allowed = match permission {
            Ok(allowed) => allowed,
            Err(error) => {
                tracing::warn!(event="github_hold_actor_unverified",login,error=%error);
                self.note(error);
                return Ok(false);
            }
        };
        let admitted =
            allowed && self.session.items[index].record.status != TodoStatus::StructuralHolder;
        if !admitted {
            return self.session.store.ignore_label(
                &self.session.items[index].record,
                issue.number,
                id,
                kind,
                login,
                at,
            );
        }
        let actor = Actor::GitHub {
            login: login.to_owned(),
        };
        let eval_fingerprint =
            EvalFingerprint::current(self.session.work.home())?.map(|f| f.fingerprint);
        self.session.commit("github on-hold label", |s| {
            let record = &mut s.items[index].record;
            apply_on_hold_transition(record, kind, login, &actor, source_at, eval_fingerprint);
            record.label_actions.push(super::_model::LabelAction {
                issue: issue.number,
                id,
                action: kind.into(),
                login: login.into(),
                at: at.into(),
                outcome: "accepted".into(),
            });
            Ok(())
        })?;
        Ok(true)
    }
}

/// Whether `actor` matches any verified bot identity configured under
/// `github.apps.*` (checking exact numeric `id` and `node_id`).
fn is_configured_bot(bots: &[Bot], actor: &serde_json::Value) -> bool {
    bots.iter().any(|bot| bot.matches(actor))
}

/// Whether the remote `snapshot` output labels diverge from `expected_labels`.
/// When `defer_on_hold` is true, excludes `"on-hold"` from the comparison so
/// an unverified collaborator edit is not overwritten before verification.
fn output_labels_drifted(
    expected_labels: &[String],
    snapshot: &serde_json::Value,
    defer_on_hold: bool,
) -> bool {
    let include = |label: &str| !defer_on_hold || label != "on-hold";
    let expected: std::collections::BTreeSet<&str> = expected_labels
        .iter()
        .map(String::as_str)
        .filter(|l| include(l))
        .collect();
    let actual: std::collections::BTreeSet<&str> = snapshot["labels"]
        .as_array()
        .map(|labels| {
            labels
                .iter()
                .filter_map(|l| l["name"].as_str())
                .filter(|l| super::_reflect::output_label(l) && include(l))
                .collect()
        })
        .unwrap_or_default();
    actual != expected
}

/// Applies an authorized `on-hold` label transition to `record` inside its
/// local commit transaction:
/// - `labeled`: sets a GitHub hold only when `record.hold` is absent
///   (preserving any existing immutable hold reason intact).
/// - `unlabeled`: releases `record.hold` and records `WorkGateReleased` when
///   an unmatched valid `WorkGateHeld` stamp stands.
fn apply_on_hold_transition(
    record: &mut super::_model::TodoRecord,
    kind: &str,
    login: &str,
    actor: &Actor,
    source_at: Timestamp,
    eval_fingerprint: Option<String>,
) {
    if kind == "labeled" {
        if record.hold.is_none() {
            record.hold = Some(crate::evidence::HoldRecord {
                source: crate::evidence::HoldSource::GitHub,
                reason: format!("held from GitHub by {login}"),
                by: actor.clone(),
                at: source_at,
            });
        }
    } else if kind == "unlabeled"
        && let Some(previous) = record.hold.take()
    {
        record.hold_history.push(super::_model::ReleasedHold {
            hold: previous,
            released: source_at,
            by: actor.clone(),
        });
        let meta = super::_ops::WorkGateMeta {
            actor: actor.clone(),
            now: source_at,
            role: None,
            eval_fingerprint,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        };
        super::_ops::record_work_gate_release_if_held(record, &meta);
    }
}

#[cfg(test)]
mod tests {
    use super::{Bot, apply_on_hold_transition, is_configured_bot, output_labels_drifted};
    use crate::evidence::{
        Actor, ContentDigest, HoldRecord, HoldSource, ModelProvenance, StampFact, TodoStatus,
    };
    use crate::work::{_model, _ops};
    use instrukt_core::ids::{ProjectSlug, TodoSlug};
    use instrukt_runner::interfaces::TodoKind;
    use jiff::Timestamp;
    use serde_json::json;

    fn sample_record() -> _model::TodoRecord {
        _model::TodoRecord {
            schema: _model::SCHEMA,
            id: _model::TodoId::parse(&"11".repeat(16)).unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse("item").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Change,
            status: TodoStatus::Active,
            created: Timestamp::UNIX_EPOCH,
            created_by: Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            sequence: 1,
            artifacts: Vec::new(),
            stamps: Vec::new(),
            claim: None,
            bindings: Vec::new(),
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after: Vec::new(),
            group: None,
            schedule: None,
            catch_up: Default::default(),
            agent: None,
            branch: None,
            delivery: None,
            removal: None,
        }
    }

    #[test]
    fn configured_bot_matching_verifies_id_and_node_id_and_rejects_spoofed_login() {
        let bots = vec![Bot {
            id: 42,
            node_id: "BOT_42".into(),
            login: "instruktai[bot]".into(),
        }];
        assert!(is_configured_bot(
            &bots,
            &json!({"id": 42, "node_id": "BOT_42", "login": "instruktai[bot]"})
        ));
        assert!(!is_configured_bot(
            &bots,
            &json!({"id": 999, "node_id": "USER_999", "login": "instruktai[bot]"})
        ));
    }

    #[test]
    fn duplicate_on_hold_labeled_preserves_existing_hold_intact() {
        let mut record = sample_record();
        let original = HoldRecord {
            source: HoldSource::Manual,
            reason: "waiting on vendor".into(),
            by: Actor::Person { name: "dev".into() },
            at: Timestamp::UNIX_EPOCH,
        };
        record.hold = Some(original.clone());
        let actor = Actor::GitHub {
            login: "maintainer".into(),
        };
        apply_on_hold_transition(
            &mut record,
            "labeled",
            "maintainer",
            &actor,
            Timestamp::from_second(100).unwrap(),
            None,
        );
        assert_eq!(record.hold, Some(original));
        assert!(record.hold_history.is_empty());
    }

    #[test]
    fn on_hold_unlabeled_releases_automatic_build_entry_hold_with_work_gate_released() {
        let mut record = sample_record();
        let plan = ContentDigest::of("plan-v1");
        let meta = _ops::WorkGateMeta {
            actor: Actor::Person { name: "dev".into() },
            now: Timestamp::from_second(10).unwrap(),
            role: None,
            eval_fingerprint: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        };
        _ops::place_work_gate_hold(&mut record, Some(plan.clone()), &meta);
        let gh_actor = Actor::GitHub {
            login: "collaborator".into(),
        };
        apply_on_hold_transition(
            &mut record,
            "unlabeled",
            "collaborator",
            &gh_actor,
            Timestamp::from_second(20).unwrap(),
            None,
        );
        assert!(record.hold.is_none());
        assert_eq!(record.hold_history.len(), 1);
        assert!(matches!(
            record.stamps.last().map(|s| (&s.fact, &s.actor)),
            Some((StampFact::WorkGateReleased { plan: Some(p) }, Actor::GitHub { login }))
                if p == &plan && login == "collaborator"
        ));
    }

    #[test]
    fn defer_on_hold_suppresses_premature_on_hold_restoration_while_keeping_other_output_checks() {
        let expected = vec![
            "instrukt".to_owned(),
            "kind:change".to_owned(),
            "status:active".to_owned(),
        ];
        let snapshot_with_unverified_on_hold = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:active"},
                {"name": "on-hold"}
            ]
        });
        assert!(!output_labels_drifted(
            &expected,
            &snapshot_with_unverified_on_hold,
            true
        ));
        assert!(output_labels_drifted(
            &expected,
            &snapshot_with_unverified_on_hold,
            false
        ));

        let snapshot_with_other_output_drift = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:delivered"},
                {"name": "on-hold"}
            ]
        });
        assert!(output_labels_drifted(
            &expected,
            &snapshot_with_other_output_drift,
            true
        ));
    }

    #[test]
    fn matching_structural_holder_labels_do_not_report_drift() {
        let mut holder = sample_record();
        holder.status = TodoStatus::StructuralHolder;
        let expected_holder = super::super::_envelope::issue(&holder).labels;
        let matching_holder_snapshot = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:holder"},
                {"name": "team-owned"}
            ]
        });
        assert!(!output_labels_drifted(
            &expected_holder,
            &matching_holder_snapshot,
            false
        ));
    }

    #[test]
    fn missing_structural_holder_status_label_reports_drift() {
        let mut holder = sample_record();
        holder.status = TodoStatus::StructuralHolder;
        let expected_holder = super::super::_envelope::issue(&holder).labels;
        let holder_missing_status = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "team-owned"}
            ]
        });
        assert!(output_labels_drifted(
            &expected_holder,
            &holder_missing_status,
            false
        ));
    }

    #[test]
    fn stray_structural_holder_status_label_on_active_todo_reports_drift() {
        let active = sample_record();
        let expected_active = super::super::_envelope::issue(&active).labels;
        let active_with_stray_holder = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:active"},
                {"name": "status:holder"}
            ]
        });
        assert!(output_labels_drifted(
            &expected_active,
            &active_with_stray_holder,
            false
        ));
    }
}
