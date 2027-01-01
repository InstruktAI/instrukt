//! Inbound GitHub issue control ingestion for
//! [`super::_reflection_session::ReflectionSession`]: reading issue metadata
//! and events under `reflection.lock`, applying attributable `on-hold` and
//! `needs-sign-off` label actions once each, and flagging drifted output labels.

use instrukt_core::github::Bot;
use instrukt_core::publication::EvalFingerprint;
use instrukt_runner::state::RunnerState;
use instrukt_runner::validators::{RequestValidators, surface_mention_key};
use jiff::Timestamp;

use super::_error::WorkError;
use super::_github_surfaces::{same_answer, validator_of};
use super::_mentions_db::map_runner_state_error;
use super::_reflect;
use super::_reflection_session::{ReflectionSession, Remote};
use super::_store::{IssueRef, ReflectionLock};
use crate::evidence::{
    Actor, ApprovalGate, ApprovedBy, GitHubActionSource, ModelProvenance, PREPARATION_ARTIFACTS,
    StampFact, StampRecord, TodoStatus,
};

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
        let project = self.session.project.slug.clone();
        let validators = RequestValidators::for_home(self.session.home());
        let key = surface_mention_key(id.as_str(), "issue", fresh.number);
        let found = fresh_etag.map(|etag| validator_of(etag, &fresh.issue));
        let kept = validators
            .get(&project, &key)
            .map_err(map_runner_state_error)?;
        if let Some(found) = found
            .as_ref()
            .filter(|found| same_answer(kept.as_ref(), found))
        {
            // The issue as it was last settled, under a renewed credential.
            let now = self.session.now;
            return self.session.amend(index, |r| {
                r.refreshed_at = Some(now);
                r.etag = Some(found.etag.clone());
            });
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
        let defer_bidirectional_labels = events.is_none() || events_outstanding;
        if defer_bidirectional_labels {
            self.defer_bidirectional_labels.insert(id.clone());
        }
        if let Some(issue) = self.session.items[index].reflection.issue {
            let kind = self.session.items[index].record.kind;
            let mut native = self.session.items[index].reflection.native_issue.clone();
            super::_native_issue::observe_remote_type(
                &mut native,
                &self.repository,
                issue,
                kind,
                &fresh.issue,
            );
            if native != self.session.items[index].reflection.native_issue {
                self.session.amend(index, |r| {
                    r.native_issue = native.clone();
                })?;
            }
        }
        self.restore_output_labels(index, &fresh.issue, defer_bidirectional_labels)?;
        let settled = found.filter(|_| !events_outstanding);
        let etag = settled.as_ref().map(|found| found.etag.clone());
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
        })?;
        // After the position: what is kept here says the events are read.
        RunnerState::new(self.session.home())
            .write(|tx| match &settled {
                Some(found) => RequestValidators::put_in_tx(tx, &project, &key, found),
                None => RequestValidators::delete_in_tx(tx, &project, &key),
            })
            .map_err(map_runner_state_error)
    }

    /// Marks item `index` pending when `snapshot`, its issue as just read,
    /// carries other output labels than the record shows. While
    /// `defer_bidirectional_labels` is true (inbound `on-hold` or
    /// `needs-sign-off` actions remain unread or unverified), excludes both
    /// bidirectional labels from drift detection so an unverified edit is not
    /// overwritten.
    fn restore_output_labels(
        &mut self,
        index: usize,
        snapshot: &serde_json::Value,
        defer_bidirectional_labels: bool,
    ) -> Result<(), WorkError> {
        let irreversible_sign_off = self.session.config.workflow_irreversible_sign_off()?;
        let item = &self.session.items[index];
        let kind_choice = super::_native_issue::settled_kind_label_choice(
            &item.reflection.native_issue,
            item.record.kind,
        );
        let expected = super::_envelope::expected_output_labels(
            &item.record,
            irreversible_sign_off,
            kind_choice.unwrap_or(false),
        );
        if output_labels_drifted(
            &expected,
            snapshot,
            defer_bidirectional_labels,
            kind_choice.is_none(),
        ) {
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
        match action["label"]["name"].as_str() {
            Some("on-hold") => self.answer_on_hold_action(index, issue, id, action, bots),
            Some(_reflect::NEEDS_SIGN_OFF_LABEL) => {
                self.answer_needs_sign_off_action(index, issue, id, action, bots)
            }
            _ => Ok(true),
        }
    }

    fn answer_on_hold_action(
        &mut self,
        index: usize,
        issue: IssueRef,
        id: u64,
        action: &serde_json::Value,
        bots: &[Bot],
    ) -> Result<bool, WorkError> {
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

    fn answer_needs_sign_off_action(
        &mut self,
        index: usize,
        issue: IssueRef,
        id: u64,
        action: &serde_json::Value,
        bots: &[Bot],
    ) -> Result<bool, WorkError> {
        let (Some(login), Some(kind), Some(at)) = (
            action["actor"]["login"].as_str(),
            action["event"].as_str(),
            action["created_at"].as_str(),
        ) else {
            tracing::warn!(event = "github_sign_off_unattributed", issue = issue.number);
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
        let action_key = format!("{}:{kind}", _reflect::NEEDS_SIGN_OFF_LABEL);
        if is_configured_bot(bots, &action["actor"]) {
            tracing::debug!(
                event = "github_needs_sign_off_bot_ignored",
                issue = issue.number,
                login,
                kind,
                "ignoring instrukt App bot needs-sign-off label action"
            );
            return self.session.store.ignore_label(
                &self.session.items[index].record,
                issue.number,
                id,
                &action_key,
                login,
                at,
            );
        }
        if kind == "labeled" {
            tracing::debug!(
                event = "github_needs_sign_off_labeled_ignored",
                issue = issue.number,
                login,
                "ignoring manual needs-sign-off label addition"
            );
            return self.session.store.ignore_label(
                &self.session.items[index].record,
                issue.number,
                id,
                &action_key,
                login,
                at,
            );
        }
        let source_at = match at.parse::<Timestamp>() {
            Ok(at) => at,
            Err(error) => {
                tracing::warn!(event = "github_sign_off_invalid_time", error = %error);
                return Ok(true);
            }
        };
        let role_result = match self.remote.as_ref() {
            Some(Remote::Client { gh, down: None }) => gh.collaborator_role(login),
            _ => return Ok(false),
        };
        let role = match role_result {
            Ok(role) => role,
            Err(error) => {
                tracing::warn!(
                    event = "github_sign_off_actor_unverified",
                    login,
                    error = %error
                );
                self.note(error);
                return Ok(false);
            }
        };
        let configured_approvers: Vec<String> = self
            .session
            .config
            .github_approvers()?
            .into_iter()
            .map(str::to_owned)
            .collect();
        let owner = super::_github_surfaces::is_project_owner(&role, login, &configured_approvers);
        let irreversible_sign_off = self.session.config.workflow_irreversible_sign_off()?;
        let record = &self.session.items[index].record;
        let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
        let waiting =
            crate::workflow::waiting_for_irreversibility_sign_off(&evidence, irreversible_sign_off);
        let prep_digest = crate::evidence::preparation_digest(&evidence.artifacts);
        let all_reflected = all_preparation_artifacts_reflected(record);
        let admitted = owner && waiting && all_reflected;
        let Some(target) = prep_digest.filter(|_| admitted) else {
            tracing::info!(
                event = "github_needs_sign_off_ignored",
                issue = issue.number,
                login,
                owner,
                waiting,
                all_reflected,
                "ignoring GitHub needs-sign-off removal"
            );
            return self.session.store.ignore_label(
                &self.session.items[index].record,
                issue.number,
                id,
                &action_key,
                login,
                at,
            );
        };
        let autostart = self.session.config.runner_autostart()?;
        let actor = Actor::GitHub {
            login: login.to_owned(),
        };
        let eval_fingerprint =
            EvalFingerprint::current(self.session.work.home())?.map(|f| f.fingerprint);
        let gate_meta = super::_ops::WorkGateMeta {
            actor: actor.clone(),
            now: source_at,
            role: None,
            eval_fingerprint: eval_fingerprint.clone(),
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        };
        self.session.commit("github needs-sign-off label", |s| {
            let record = &mut s.items[index].record;
            let was_in_active_build = crate::evidence::in_active_build(
                &record.stamps,
                &super::_ops::artifact_histories(record),
            );
            let sequence = record.next_sequence();
            record.stamps.push(StampRecord {
                sequence,
                fact: StampFact::Approval {
                    gate: ApprovalGate::Irreversibility,
                    by: ApprovedBy::Human,
                    target,
                    carried_from: None,
                    carried_stamp: None,
                    reasoning: None,
                    decision_words: None,
                    source_comment_url: None,
                    writers: None,
                    source_action: Some(GitHubActionSource {
                        issue: issue.number,
                        action_id: id,
                        label: _reflect::NEEDS_SIGN_OFF_LABEL.to_owned(),
                        event: "unlabeled".to_owned(),
                    }),
                },
                at: source_at,
                actor: actor.clone(),
                role: None,
                model: None,
                model_provenance: ModelProvenance::OutsideSession,
                eval_fingerprint,
                human_involved: None,
                source_comment_key: None,
            });
            record.label_actions.push(super::_model::LabelAction {
                issue: issue.number,
                id,
                action: action_key,
                login: login.into(),
                at: at.into(),
                outcome: "accepted".into(),
            });
            super::_ops::place_work_gate_hold_after_sign_off(
                record,
                &autostart,
                irreversible_sign_off,
                was_in_active_build,
                &gate_meta,
            );
            Ok(())
        })?;
        Ok(true)
    }
}

/// Whether every preparation artifact currently present on `record` has its
/// latest version reflected on GitHub (`remote` present).
fn all_preparation_artifacts_reflected(record: &super::_model::TodoRecord) -> bool {
    PREPARATION_ARTIFACTS.iter().all(|name| {
        record
            .artifact(name)
            .and_then(|artifact| artifact.versions.last())
            .is_none_or(|version| version.remote.is_some())
    })
}

/// Whether `actor` matches any verified bot identity configured under
/// `github.apps.*` (checking exact numeric `id` and `node_id`).
fn is_configured_bot(bots: &[Bot], actor: &serde_json::Value) -> bool {
    bots.iter().any(|bot| bot.matches(actor))
}

/// Whether the remote `snapshot` output labels diverge from `expected_labels`.
/// When `defer_bidirectional_labels` is true, excludes `"on-hold"` and
/// `"needs-sign-off"` from the comparison so an unverified edit is not
/// overwritten before verification retries.
fn output_labels_drifted(
    expected_labels: &[String],
    snapshot: &serde_json::Value,
    defer_bidirectional_labels: bool,
    defer_kind_label: bool,
) -> bool {
    let include = |label: &str| {
        (!defer_bidirectional_labels
            || (label != "on-hold" && label != _reflect::NEEDS_SIGN_OFF_LABEL))
            && (!defer_kind_label || !super::_envelope::is_kind_output_label(label))
    };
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
                needs_human: true,
                needs_human_by: actor.clone(),
                needs_human_at: source_at,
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
            needs_human: false,
            needs_human_by: Actor::Person { name: "dev".into() },
            needs_human_at: Timestamp::UNIX_EPOCH,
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
    fn on_hold_labeled_sets_needs_human_true_with_actor_provenance() {
        let mut record = sample_record();
        let actor = Actor::GitHub {
            login: "maintainer".into(),
        };
        let at = Timestamp::from_second(100).unwrap();
        apply_on_hold_transition(&mut record, "labeled", "maintainer", &actor, at, None);
        let hold = record.hold.expect("GitHub on-hold label must place a hold");
        assert_eq!(hold.source, HoldSource::GitHub);
        assert!(hold.needs_human);
        assert_eq!(hold.needs_human_by, actor);
        assert_eq!(hold.needs_human_at, at);
        assert_eq!(hold.by, actor);
        assert_eq!(hold.at, at);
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
    fn defer_bidirectional_labels_suppresses_on_hold_and_needs_sign_off_while_keeping_other_checks()
    {
        let expected = vec![
            "instrukt".to_owned(),
            "kind:change".to_owned(),
            "status:active".to_owned(),
            "needs-sign-off".to_owned(),
        ];
        // Both bidirectional labels differ remotely (on-hold added, needs-sign-off removed).
        let snapshot_with_unverified_bidirectional = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:active"},
                {"name": "on-hold"}
            ]
        });
        assert!(!output_labels_drifted(
            &expected,
            &snapshot_with_unverified_bidirectional,
            true,
            false
        ));
        assert!(output_labels_drifted(
            &expected,
            &snapshot_with_unverified_bidirectional,
            false,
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
            true,
            false
        ));
    }

    #[test]
    fn all_preparation_artifacts_reflected_requires_remote_on_latest_preparation_versions_only() {
        let mut record = sample_record();
        let make_artifact = |name: &str, remote: Option<u64>| _model::Artifact {
            name: crate::evidence::ArtifactName::new(name),
            address: remote.map(|_| 1),
            versions: vec![_model::Version {
                digest: ContentDigest::of(name),
                writer: Actor::Person { name: "dev".into() },
                created: Timestamp::UNIX_EPOCH,
                derived_from: Vec::new(),
                sequence: 1,
                grounding: crate::evidence::Grounding::default(),
                remote,
                content: Some(name.into()),
            }],
        };
        record.artifacts.push(make_artifact(
            crate::evidence::artifact_names::INPUT,
            Some(1),
        ));
        record.artifacts.push(make_artifact(
            crate::evidence::artifact_names::IMPLEMENTATION_PLAN,
            Some(2),
        ));
        // Non-preparation artifact (log) missing remote does not block.
        record
            .artifacts
            .push(make_artifact(crate::evidence::artifact_names::LOG, None));
        assert!(super::all_preparation_artifacts_reflected(&record));

        // Adding a newer unreflected version to a preparation artifact blocks.
        record.artifacts[1].versions.push(_model::Version {
            digest: ContentDigest::of("plan v2"),
            writer: Actor::Person { name: "dev".into() },
            created: Timestamp::from_second(10).unwrap(),
            derived_from: Vec::new(),
            sequence: 2,
            grounding: crate::evidence::Grounding::default(),
            remote: None,
            content: Some("plan v2".into()),
        });
        assert!(!super::all_preparation_artifacts_reflected(&record));
    }

    #[test]
    fn matching_structural_holder_labels_do_not_report_drift() {
        let mut holder = sample_record();
        holder.status = TodoStatus::StructuralHolder;
        let expected_holder = super::super::_envelope::expected_output_labels(&holder, false, true);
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
            false,
            false
        ));
    }

    #[test]
    fn missing_structural_holder_status_label_reports_drift() {
        let mut holder = sample_record();
        holder.status = TodoStatus::StructuralHolder;
        let expected_holder = super::super::_envelope::expected_output_labels(&holder, false, true);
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
            false,
            false
        ));
    }

    #[test]
    fn stray_structural_holder_status_label_on_active_todo_reports_drift() {
        let active = sample_record();
        let expected_active = super::super::_envelope::expected_output_labels(&active, false, true);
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
            false,
            false
        ));
    }
}
