//! Delivering a verdict to its destinations and recognising the verdict
//! the reviewer bot already published (`github-apps`, Verdict publication).
//!
//! Reads and writes run directly through `octocrab` (`GitHub::get` /
//! `GitHub::post`), using conditional `If-None-Match` validators persisted
//! through Runner's published [`RequestValidators`] contract strictly outside
//! HTTP I/O. No local pre-effect publication mirror or recognition cache is
//! stored (`sdlc/policy/state-storage`).

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::github::Bot;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::events::GateHoldCause;
use instrukt_runner::interfaces::PublishTrigger;
use instrukt_runner::validators::{CachedValidator, RequestValidators};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::_publication::{
    Published, STATUS_CONTEXT, decided_last, description, parse_body, parse_description,
    parse_link, pending_owner_description, review_event, review_verdict, status_state,
    status_verdict,
};
use super::_publication_store::{
    self, CommitStatusRecord, CommitStatusState, PublicationKey, PublicationRecord,
    PullReviewRecord, StatusSource,
};
use super::ReviewError;
use crate::work::_apps::GitHubAccess;
use crate::work::_github::{Fetched, GitHub, GitHubError};

/// Page size for conditional GitHub list reads; a shorter page ends the listing.
const PAGE_SIZE: usize = 100;

/// Optional commit-status override when an owner gate withholds `success` on
/// `instrukt/review` without changing the reviewer's PR review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusOverride {
    PendingOwnerApproval,
}

impl StatusOverride {
    fn state(self) -> CommitStatusState {
        match self {
            StatusOverride::PendingOwnerApproval => CommitStatusState::Pending,
        }
    }

    fn description(self, published: &Published) -> String {
        match self {
            StatusOverride::PendingOwnerApproval => {
                pending_owner_description(&published.name, published.moment)
            }
        }
    }
}

/// A verdict to deliver: what it is and the review body that carries it,
/// when this computer has one.
pub(super) struct Target {
    pub published: Published,
    pub body: Option<String>,
    /// A derived approval: its status is written first, and a pull request
    /// receives its review only once GitHub shows that status.
    pub status_first: bool,
    /// Optional status override (e.g. `pending` awaiting owner approval).
    pub status_override: Option<StatusOverride>,
}

/// Closed commit-status target: either a verdict status or a candidate gate hold.
pub(super) enum StatusTarget<'a> {
    Verdict(&'a Target),
    GateHold(GateHoldCause),
}

impl StatusTarget<'_> {
    pub(super) fn desired_status(&self) -> (CommitStatusState, String) {
        match self {
            StatusTarget::Verdict(target) => match target.status_override {
                Some(ov) => (ov.state(), ov.description(&target.published)),
                None => (
                    CommitStatusState::parse(status_state(target.published.verdict))
                        .unwrap_or(CommitStatusState::Failure),
                    description(&target.published.name, target.published.moment),
                ),
            },
            StatusTarget::GateHold(GateHoldCause::RevisedChangesRequested) => (
                CommitStatusState::Failure,
                "held: revised change request".into(),
            ),
            StatusTarget::GateHold(GateHoldCause::OwnerGate) => (
                CommitStatusState::Pending,
                "held: awaiting owner approval".into(),
            ),
        }
    }

    pub(super) fn source(&self) -> StatusSource {
        match self {
            StatusTarget::Verdict(target) => StatusSource::Verdict(target.published.clone()),
            StatusTarget::GateHold(cause) => StatusSource::GateHold(*cause),
        }
    }
}

/// A verdict recognised in memory during one pass, with the review body that
/// carries it when one was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Recognised {
    pub published: Published,
    pub body: Option<String>,
}

/// One publication pass: where a verdict's destinations are and who may show it.
///
/// The GitHub client is initialized lazily ONLY when a read or write is owed,
/// after checking local `review_publications`, so idle rounds perform zero
/// credential lookups and zero GitHub calls.
pub(super) struct Publication<'a> {
    home: &'a Home,
    access: &'a GitHubAccess,
    validators: RequestValidators,
    client: OnceCell<GitHub>,
    recorded: RefCell<BTreeMap<PublicationKey, PublicationRecord>>,
    project: &'a ProjectSlug,
    repository: &'a str,
    reviewer: &'a Bot,
    contributor_intake: bool,
    now: Timestamp,
    clock: &'a dyn Fn() -> Timestamp,
}

/// Inputs needed to open a lazy [`Publication`] pass.
pub(super) struct PublicationContext<'a> {
    pub home: &'a Home,
    pub access: &'a GitHubAccess,
    pub project: &'a ProjectSlug,
    pub repository: &'a str,
    pub reviewer: &'a Bot,
    pub now: Timestamp,
    pub clock: &'a dyn Fn() -> Timestamp,
}

impl<'a> Publication<'a> {
    pub(super) fn new(cx: PublicationContext<'a>) -> Result<Self, ReviewError> {
        let recorded = _publication_store::load_project(cx.home, cx.project)?;
        Ok(Self {
            home: cx.home,
            access: cx.access,
            validators: RequestValidators::for_home(cx.home),
            client: OnceCell::new(),
            recorded: RefCell::new(recorded),
            project: cx.project,
            repository: cx.repository,
            reviewer: cx.reviewer,
            contributor_intake: false,
            now: cx.now,
            clock: cx.clock,
        })
    }

    pub(super) fn with_contributor_intake(mut self, enabled: bool) -> Self {
        self.contributor_intake = enabled;
        self
    }

    fn gh(&self) -> Result<&GitHub, GitHubError> {
        if let Some(gh) = self.client.get() {
            return Ok(gh);
        }
        let gh = self
            .access
            .review_client(self.repository, self.clock)
            .map_err(GitHubError::App)?;
        Ok(self.client.get_or_init(|| gh))
    }

    fn record_written(&self, row: PublicationRecord) {
        if let Err(error) = _publication_store::upsert(self.home, self.project, &row) {
            let (commit, kind, pull) = row.log_fields();
            tracing::warn!(
                event = "review_publication_record_failed",
                project = %self.project,
                commit = %commit,
                kind,
                pull,
                error = %error
            );
            return;
        }
        let key = row.key();
        self.recorded.borrow_mut().insert(key, row);
    }

    fn forget_recorded(&self, key: &PublicationKey) {
        if self.recorded.borrow_mut().remove(key).is_none() {
            return;
        }
        if let Err(error) = _publication_store::delete_destination(self.home, self.project, key) {
            tracing::warn!(
                event = "review_publication_invalidate_failed",
                project = %self.project,
                error = %error
            );
        }
    }

    fn recorded_get(&self, key: &PublicationKey) -> Option<PublicationRecord> {
        self.recorded.borrow().get(key).cloned()
    }
    fn list_conditional(
        &self,
        base_path: &str,
        key_prefix: &str,
    ) -> Result<Vec<Value>, GitHubError> {
        let cached = self
            .validators
            .load_prefix(self.project, key_prefix)
            .map_err(|error| GitHubError::Decode {
                path: base_path.to_owned(),
                message: error.to_string(),
            })?;
        let mut all = Vec::new();
        let mut updates = BTreeMap::new();
        let mut keep_keys = BTreeSet::new();
        for page in 1usize.. {
            let key = format!("{key_prefix}{page}");
            let path = format!("{base_path}?per_page={PAGE_SIZE}&page={page}");
            let etag = cached.get(&key).map(|entry| entry.etag.as_str());
            let items: Vec<Value> = match self.gh()?.get(&path, etag)? {
                Fetched::NotModified => {
                    let entry = cached.get(&key).ok_or_else(|| GitHubError::Decode {
                        path: path.clone(),
                        message: "received 304 Not Modified without a cached body".into(),
                    })?;
                    keep_keys.insert(key);
                    serde_json::from_str(&entry.body).map_err(|error| GitHubError::Decode {
                        path: path.clone(),
                        message: error.to_string(),
                    })?
                }
                Fetched::Fresh { body, etag } => {
                    let raw = body.to_string();
                    let items: Vec<Value> =
                        serde_json::from_value(body).map_err(|error| GitHubError::Decode {
                            path: path.clone(),
                            message: error.to_string(),
                        })?;
                    keep_keys.insert(key.clone());
                    updates.insert(key, etag.map(|etag| CachedValidator { etag, body: raw }));
                    items
                }
            };
            let full = items.len() == PAGE_SIZE;
            all.extend(items);
            if !full {
                break;
            }
        }
        let has_stale = cached.keys().any(|key| !keep_keys.contains(key));
        if !updates.is_empty() || has_stale {
            self.validators
                .save_and_prune_prefix(self.project, key_prefix, &updates, &keep_keys)
                .map_err(|error| GitHubError::Decode {
                    path: base_path.to_owned(),
                    message: error.to_string(),
                })?;
        }
        Ok(all)
    }

    fn read_conditional(&self, path: &str, key: &str) -> Result<Option<Value>, GitHubError> {
        let cached =
            self.validators
                .get(self.project, key)
                .map_err(|error| GitHubError::Decode {
                    path: path.to_owned(),
                    message: error.to_string(),
                })?;
        match self
            .gh()?
            .get(path, cached.as_ref().map(|c| c.etag.as_str()))
        {
            Ok(Fetched::NotModified) => {
                let entry = cached.ok_or_else(|| GitHubError::Decode {
                    path: path.to_owned(),
                    message: "received 304 Not Modified without a cached body".into(),
                })?;
                let value =
                    serde_json::from_str(&entry.body).map_err(|error| GitHubError::Decode {
                        path: path.to_owned(),
                        message: error.to_string(),
                    })?;
                Ok(Some(value))
            }
            Ok(Fetched::Fresh { body, etag }) => {
                let entry = etag.map(|etag| CachedValidator {
                    etag,
                    body: body.to_string(),
                });
                if entry.is_some() || cached.is_some() {
                    let updates = BTreeMap::from([(key.to_owned(), entry)]);
                    self.validators
                        .save(self.project, &updates)
                        .map_err(|error| GitHubError::Decode {
                            path: path.to_owned(),
                            message: error.to_string(),
                        })?;
                }
                Ok(Some(body))
            }
            Err(GitHubError::NotFound { .. }) => {
                if cached.is_some() {
                    let updates = BTreeMap::from([(key.to_owned(), None)]);
                    if let Err(error) = self.validators.save(self.project, &updates) {
                        tracing::warn!(
                            event = "review_validator_delete_failed",
                            project = %self.project,
                            key,
                            %error
                        );
                    }
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Reads already-cached pages for `key_prefix` strictly from
    /// `request_validators` without opening `review_client` or making any
    /// GitHub request.
    fn list_cached(&self, key_prefix: &str) -> Result<Option<Vec<Value>>, GitHubError> {
        let cached = self
            .validators
            .load_prefix(self.project, key_prefix)
            .map_err(|error| GitHubError::Decode {
                path: key_prefix.to_owned(),
                message: error.to_string(),
            })?;
        if cached.is_empty() {
            return Ok(None);
        }
        let mut all = Vec::new();
        for page in 1.. {
            let key = format!("{key_prefix}{page}");
            let Some(entry) = cached.get(&key) else {
                break;
            };
            let items: Vec<Value> =
                serde_json::from_str(&entry.body).map_err(|error| GitHubError::Decode {
                    path: key,
                    message: error.to_string(),
                })?;
            let full = items.len() == PAGE_SIZE;
            all.extend(items);
            if !full {
                break;
            }
        }
        Ok(Some(all))
    }

    fn read_cached(&self, key: &str) -> Result<Option<Value>, GitHubError> {
        let Some(entry) =
            self.validators
                .get(self.project, key)
                .map_err(|error| GitHubError::Decode {
                    path: key.to_owned(),
                    message: error.to_string(),
                })?
        else {
            return Ok(None);
        };
        serde_json::from_str(&entry.body)
            .map(Some)
            .map_err(|error| GitHubError::Decode {
                path: key.to_owned(),
                message: error.to_string(),
            })
    }

    /// The reviewer bot's latest review of exactly `commit` on pull request
    /// `number`, the one GitHub lists last there.
    fn latest_review(
        &self,
        number: u64,
        commit: &CommitSha,
        live: bool,
    ) -> Result<Option<Value>, GitHubError> {
        let prefix = format!("review:pull_reviews:{number}:page:");
        let reviews = if live {
            self.list_conditional(&format!("/pulls/{number}/reviews"), &prefix)?
        } else {
            self.list_cached(&prefix)?.unwrap_or_default()
        };
        Ok(reviews.into_iter().rfind(|review| {
            self.reviewer.matches(&review["user"]) && review["commit_id"] == commit.as_str()
        }))
    }

    /// The reviewer bot's newest review status on `commit`.
    fn newest_status(&self, commit: &CommitSha, live: bool) -> Result<Option<Value>, GitHubError> {
        let prefix = format!("review:statuses:{commit}:page:");
        let statuses = if live {
            self.list_conditional(&format!("/commits/{commit}/statuses"), &prefix)?
        } else {
            self.list_cached(&prefix)?.unwrap_or_default()
        };
        Ok(statuses.into_iter().find(|status| {
            status["context"] == STATUS_CONTEXT && self.reviewer.matches(&status["creator"])
        }))
    }

    /// Whether GitHub's newest `instrukt/review` status on `commit` by the
    /// reviewer bot already shows `target`, deciding local hit vs idle skip vs
    /// live conditional read via `_publication_store::commit_status_presence`.
    pub(super) fn status_shows(
        &self,
        commit: &CommitSha,
        target: &Target,
        trigger: &PublishTrigger,
        read_if_unrecorded: bool,
    ) -> Result<bool, GitHubError> {
        use _publication_store::StatusPresence;

        let status_target = StatusTarget::Verdict(target);
        let current = self.recorded_get(&PublicationKey::Status(commit.clone()));
        let recorded = current
            .as_ref()
            .and_then(PublicationRecord::as_commit_status);
        match _publication_store::commit_status_presence(
            recorded,
            &status_target,
            commit,
            trigger,
            read_if_unrecorded,
        ) {
            StatusPresence::ConfirmedLocally => return Ok(true),
            StatusPresence::UnconfirmedIdle => return Ok(false),
            StatusPresence::ReadLive => {}
        }
        let Some(status) = self.newest_status(commit, true)? else {
            return Ok(false);
        };
        if status_matches(&status, &status_target, self.repository, None) {
            let (desired_state, desired_desc) = status_target.desired_status();
            let review_url = status["target_url"].as_str().map(str::to_owned);
            let needs_sync = !recorded.is_some_and(|row| {
                row.matches_ignoring_link(&status_target) && row.review_url == review_url
            });
            if needs_sync {
                self.record_written(PublicationRecord::CommitStatus(CommitStatusRecord {
                    commit_id: commit.clone(),
                    source: status_target.source(),
                    state: desired_state,
                    description: desired_desc,
                    review_url,
                    written_at: self.now,
                }));
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// The verdict a review carries when it counts: by the reviewer bot, of
    /// exactly `commit`, approving or change-requesting, its body headed by
    /// a name and moment.
    fn review_counts(&self, review: &Value, commit: &CommitSha) -> Option<Published> {
        if !self.reviewer.matches(&review["user"]) || review["commit_id"] != commit.as_str() {
            return None;
        }
        let verdict = review_verdict(review["state"].as_str()?)?;
        let (name, moment) = parse_body(review["body"].as_str()?)?;
        Some(Published {
            verdict,
            name,
            moment,
        })
    }

    /// Delivers `target` to `commit`'s status and to a review on each of
    /// `pulls`, the eligible pull requests whose head it is.
    ///
    /// Consults `review_publications` first: skips GitHub when the recorded
    /// destination already matches and no foreign-change trigger applies;
    /// writes directly without reading GitHub first when an existing record
    /// differs; and reads conditionally before writing whenever no record
    /// exists (first write or unknown prior outcome) or a foreign-change
    /// trigger applies (`github-apps`, Verdict publication).
    pub(super) fn deliver(
        &self,
        commit: &CommitSha,
        target: &Target,
        pulls: &[u64],
        trigger: &PublishTrigger,
    ) -> Result<(), ReviewError> {
        let status_target = StatusTarget::Verdict(target);
        if target.status_first {
            match self.ensure_status(commit, &status_target, None, trigger) {
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(
                        event = "review_status_failed",
                        project = %self.project,
                        commit = %commit,
                        transient = is_transient(&error, true),
                        error = %error
                    );
                    return Ok(());
                }
            }
        }

        let mut sorted_pulls = pulls.to_vec();
        sorted_pulls.sort_unstable();
        sorted_pulls.dedup();
        let mut links: Vec<(u64, String)> = Vec::new();
        for number in sorted_pulls {
            let key = PublicationKey::PullReview {
                commit: commit.clone(),
                pull_request: number,
            };
            let recorded = self.recorded_get(&key).and_then(|rec| match rec {
                PublicationRecord::PullReview(r) => Some(r),
                PublicationRecord::CommitStatus(_) => None,
            });
            let need = _publication_store::pull_review_need(
                recorded.as_ref(),
                &target.published,
                commit,
                number,
                trigger,
            );
            if !need.is_owed() {
                if let Some(link) = recorded.and_then(|row| row.review_url) {
                    links.push((number, link));
                }
                continue;
            }
            if let Some(already_matches) = need.read_first_local_matches() {
                let latest = match self.latest_review(number, commit, true) {
                    Ok(latest) => latest,
                    Err(error) => {
                        let transient = is_transient(&error, false);
                        tracing::warn!(
                            event = "review_publication_failed",
                            project = %self.project,
                            commit = %commit,
                            pull = number,
                            transient,
                            error = %error
                        );
                        if transient {
                            return Ok(());
                        }
                        continue;
                    }
                };
                if let Some(review) = latest.filter(|review| {
                    self.review_counts(review, commit).as_ref() == Some(&target.published)
                }) {
                    let link = review["html_url"].as_str().map(str::to_owned);
                    let needs_sync = !already_matches
                        || recorded.as_ref().and_then(|r| r.review_url.as_deref())
                            != link.as_deref();
                    if needs_sync {
                        self.record_written(PublicationRecord::PullReview(PullReviewRecord {
                            commit_id: commit.clone(),
                            pull_request: number,
                            published: target.published.clone(),
                            review_url: link.clone(),
                            written_at: self.now,
                        }));
                    }
                    if let Some(link) = link {
                        links.push((number, link));
                    }
                    continue;
                }
            }

            let Some(body) = &target.body else {
                tracing::debug!(
                    event = "review_publication_body_unavailable",
                    project = %self.project,
                    commit = %commit,
                    pull = number
                );
                continue;
            };
            let post_result = self.gh().and_then(|gh| {
                gh.post(
                    &format!("/pulls/{number}/reviews"),
                    &json!({
                        "commit_id": commit.as_str(),
                        "event": review_event(target.published.verdict),
                        "body": body,
                    }),
                )
            });
            match post_result {
                Ok(review) => {
                    let link = review["html_url"].as_str().map(str::to_owned);
                    self.record_written(PublicationRecord::PullReview(PullReviewRecord {
                        commit_id: commit.clone(),
                        pull_request: number,
                        published: target.published.clone(),
                        review_url: link.clone(),
                        written_at: self.now,
                    }));
                    if let Some(link) = link {
                        links.push((number, link));
                    }
                    tracing::info!(
                        event = "review_publication_written",
                        project = %self.project,
                        commit = %commit,
                        pull = number
                    );
                }
                Err(error) => {
                    let transient = is_transient(&error, false);
                    let outcome_unknown = error.write_outcome_unknown();
                    tracing::warn!(
                        event = "review_publication_failed",
                        project = %self.project,
                        commit = %commit,
                        pull = number,
                        transient,
                        outcome_unknown,
                        error = %error
                    );
                    if outcome_unknown {
                        self.forget_recorded(&key);
                    }
                    if transient || outcome_unknown {
                        return Ok(());
                    }
                }
            }
        }

        let link = links
            .into_iter()
            .min_by_key(|(number, _)| *number)
            .map(|(_, link)| link);
        if target.status_first && link.is_none() {
            return Ok(());
        }
        if let Err(error) = self.ensure_status(commit, &status_target, link.as_deref(), trigger) {
            tracing::warn!(
                event = "review_status_failed",
                project = %self.project,
                commit = %commit,
                transient = is_transient(&error, true),
                error = %error
            );
        }
        Ok(())
    }

    fn ensure_status(
        &self,
        commit: &CommitSha,
        target: &StatusTarget<'_>,
        link: Option<&str>,
        trigger: &PublishTrigger,
    ) -> Result<(), GitHubError> {
        let key = PublicationKey::Status(commit.clone());
        let recorded = self.recorded_get(&key).and_then(|rec| match rec {
            PublicationRecord::CommitStatus(r) => Some(r),
            PublicationRecord::PullReview(_) => None,
        });
        let need = _publication_store::commit_status_need(
            recorded.as_ref(),
            target,
            link,
            commit,
            trigger,
        );
        if !need.is_owed() {
            return Ok(());
        }

        let wanted_link = link.and_then(|l| parse_link(l, self.repository));
        let (desired_state, desired_desc) = target.desired_status();

        if let Some(already_matches) = need.read_first_local_matches() {
            let newest = self.newest_status(commit, true)?;
            if let Some(status) = newest
                .as_ref()
                .filter(|status| status_matches(status, target, self.repository, wanted_link))
            {
                let observed_url = status["target_url"].as_str().map(str::to_owned);
                let needs_sync = !already_matches
                    || recorded.as_ref().and_then(|r| r.review_url.as_deref())
                        != observed_url.as_deref();
                if needs_sync {
                    self.record_written(PublicationRecord::CommitStatus(CommitStatusRecord {
                        commit_id: commit.clone(),
                        source: target.source(),
                        state: desired_state,
                        description: desired_desc,
                        review_url: observed_url,
                        written_at: self.now,
                    }));
                }
                return Ok(());
            }
        }

        let mut status = json!({
            "state": desired_state.as_str(),
            "context": STATUS_CONTEXT,
            "description": desired_desc,
        });
        if let Some(link) = link {
            status["target_url"] = json!(link);
        }
        if let Err(error) = self.gh()?.post(&format!("/statuses/{commit}"), &status) {
            if error.write_outcome_unknown() {
                self.forget_recorded(&key);
            }
            return Err(error);
        }
        self.record_written(PublicationRecord::CommitStatus(CommitStatusRecord {
            commit_id: commit.clone(),
            source: target.source(),
            state: desired_state,
            description: desired_desc,
            review_url: link.map(str::to_owned),
            written_at: self.now,
        }));
        if self.contributor_intake
            && desired_state == CommitStatusState::Success
            && let Err(err) = crate::work::intake::publish_not_outside_status(self.gh()?, commit)
        {
            tracing::warn!(
                event = "contributor_bar_not_outside_status_failed",
                project = %self.project,
                commit = %commit,
                error = %err
            );
        }
        tracing::info!(event = "review_status_written", project = %self.project, commit = %commit);
        Ok(())
    }

    /// Publishes an idempotent gate-hold status (`failure` for a revised change
    /// request, `pending` for an unsatisfied owner gate) on `commit`,
    /// overwriting any earlier `success` status.
    pub(super) fn publish_gate_hold_status(
        &self,
        commit: &CommitSha,
        cause: GateHoldCause,
        trigger: &PublishTrigger,
    ) -> Result<(), GitHubError> {
        self.ensure_status(commit, &StatusTarget::GateHold(cause), None, trigger)
    }

    /// The verdict the reviewer bot published last for `commit`, from its
    /// newest status, the review that status links and its latest review of
    /// the commit on each of `pulls`; none when none of them counts.
    pub(super) fn recognise(
        &self,
        commit: &CommitSha,
        pulls: &[u64],
    ) -> Result<Option<Recognised>, GitHubError> {
        self.recognise_with(commit, pulls, true)
    }

    /// Pure local recognition from already-cached `request_validators` bodies
    /// (zero GitHub calls, zero credentials) so a head recognised on an earlier
    /// sweep or notice stays unasked for review on idle rounds between sweeps.
    pub(super) fn recognise_cached(
        &self,
        commit: &CommitSha,
        pulls: &[u64],
    ) -> Result<Option<Recognised>, GitHubError> {
        self.recognise_with(commit, pulls, false)
    }

    fn recognise_with(
        &self,
        commit: &CommitSha,
        pulls: &[u64],
        live: bool,
    ) -> Result<Option<Recognised>, GitHubError> {
        let mut found: Vec<(Published, Option<String>)> = Vec::new();
        if let Some(status) = self.newest_status(commit, live)? {
            if let (Some(verdict), Some((name, moment))) = (
                status_verdict(status["state"].as_str().unwrap_or_default()),
                status["description"].as_str().and_then(parse_description),
            ) {
                found.push((
                    Published {
                        verdict,
                        name,
                        moment,
                    },
                    None,
                ));
            }
            if let Some((number, id)) = status["target_url"]
                .as_str()
                .and_then(|link| parse_link(link, self.repository))
            {
                let key = format!("review:pull_review:{number}:{id}");
                let linked = if live {
                    self.read_conditional(&format!("/pulls/{number}/reviews/{id}"), &key)?
                } else {
                    self.read_cached(&key)?
                };
                if let Some(review) = linked
                    && let Some(published) = self.review_counts(&review, commit)
                {
                    found.push((published, review["body"].as_str().map(str::to_owned)));
                }
            }
        }
        for number in pulls {
            if let Some(review) = self.latest_review(*number, commit, live)?
                && let Some(published) = self.review_counts(&review, commit)
            {
                found.push((published, review["body"].as_str().map(str::to_owned)));
            }
        }
        let published: Vec<Published> = found.iter().map(|(p, _)| p.clone()).collect();
        let Some(last) = decided_last(&published).cloned() else {
            return Ok(None);
        };
        let body = found
            .into_iter()
            .find(|(p, body)| p == &last && body.is_some())
            .and_then(|(_, body)| body);
        Ok(Some(Recognised {
            published: last,
            body,
        }))
    }

    /// Prunes stale Work-owned `review:statuses:*`, `review:pull_reviews:*`,
    /// and `review:pull_review:*` validator rows for commits/pulls outside the
    /// current pass, leaving Runner's `review:pulls:page:*` validators intact.
    pub(super) fn prune_validators(
        &self,
        keep_commits: &BTreeSet<CommitSha>,
        keep_pulls: &BTreeSet<u64>,
    ) {
        let prune_by = |prefix: &str, keep: &dyn Fn(&str) -> bool| {
            let loaded = match self.validators.load_prefix(self.project, prefix) {
                Ok(loaded) => loaded,
                Err(error) => {
                    tracing::warn!(event = "review_validator_prune_failed", project = %self.project, prefix, error = %error);
                    return;
                }
            };
            let keep_keys: BTreeSet<String> =
                loaded.keys().filter(|key| keep(key)).cloned().collect();
            if keep_keys.len() < loaded.len()
                && let Err(error) = self
                    .validators
                    .prune_prefix(self.project, prefix, &keep_keys)
            {
                tracing::warn!(event = "review_validator_prune_failed", project = %self.project, prefix, error = %error);
            }
        };
        prune_by("review:statuses:", &|key| {
            key.strip_prefix("review:statuses:")
                .and_then(|rest| rest.split(':').next())
                .and_then(|sha| CommitSha::parse(sha).ok())
                .is_some_and(|sha| keep_commits.contains(&sha))
        });
        prune_by("review:pull_reviews:", &|key| {
            key.strip_prefix("review:pull_reviews:")
                .and_then(|rest| rest.split(':').next())
                .and_then(|num| num.parse::<u64>().ok())
                .is_some_and(|num| keep_pulls.contains(&num))
        });
        prune_by("review:pull_review:", &|key| {
            key.strip_prefix("review:pull_review:")
                .and_then(|rest| rest.split(':').next())
                .and_then(|num| num.parse::<u64>().ok())
                .is_some_and(|num| keep_pulls.contains(&num))
        });
    }
}

fn status_matches(
    status: &Value,
    target: &StatusTarget<'_>,
    repository: &str,
    wanted_link: Option<(u64, u64)>,
) -> bool {
    let link_matches = wanted_link.is_none()
        || status["target_url"]
            .as_str()
            .and_then(|link| parse_link(link, repository))
            == wanted_link;
    let (desired_state, desired_desc) = target.desired_status();
    match target {
        StatusTarget::GateHold(_) => {
            status["state"].as_str() == Some(desired_state.as_str())
                && status["description"].as_str() == Some(desired_desc.as_str())
                && link_matches
        }
        StatusTarget::Verdict(verdict_target) => {
            if verdict_target.status_override.is_some() {
                return status["state"].as_str() == Some(desired_state.as_str())
                    && status["description"].as_str() == Some(desired_desc.as_str())
                    && link_matches;
            }
            status_verdict(status["state"].as_str().unwrap_or_default())
                == Some(verdict_target.published.verdict)
                && status["description"].as_str().and_then(parse_description)
                    == Some((
                        verdict_target.published.name.clone(),
                        verdict_target.published.moment,
                    ))
                && link_matches
        }
    }
}

/// Whether a GitHub error is transient (retry on next tick, pause further
/// writes for this commit) versus a permanent 4xx destination refusal.
fn is_transient(error: &GitHubError, status: bool) -> bool {
    match error {
        GitHubError::Invalid { status: 422, .. } if status => true,
        GitHubError::Status { status, .. } if *status >= 500 => true,
        error if error.is_reach() => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::evidence::ContentDigest;

    #[test]
    fn status_matches_verifies_verdict_name_moment_and_optional_link() {
        let moment = super::super::Moment::at(Timestamp::UNIX_EPOCH);
        let name = ContentDigest::of("coverage");
        let target = Target {
            published: Published {
                verdict: super::super::Verdict::Approve,
                name: name.clone(),
                moment,
            },
            body: Some("coverage".into()),
            status_first: true,
            status_override: None,
        };
        let status = json!({
            "state": "success",
            "description": description(&name, moment),
            "target_url": "https://github.com/acme/demo/pull/7#pullrequestreview-42",
        });
        assert!(status_matches(
            &status,
            &StatusTarget::Verdict(&target),
            "acme/demo",
            None
        ));
        assert!(status_matches(
            &status,
            &StatusTarget::Verdict(&target),
            "acme/demo",
            Some((7, 42))
        ));
        assert!(!status_matches(
            &status,
            &StatusTarget::Verdict(&target),
            "acme/demo",
            Some((8, 42))
        ));

        let pending_target = Target {
            status_override: Some(StatusOverride::PendingOwnerApproval),
            ..target
        };
        let pending_status = json!({
            "state": "pending",
            "description": pending_owner_description(&name, moment),
            "target_url": "https://github.com/acme/demo/pull/7#pullrequestreview-42",
        });
        assert!(status_matches(
            &pending_status,
            &StatusTarget::Verdict(&pending_target),
            "acme/demo",
            Some((7, 42))
        ));
        assert!(!status_matches(
            &status,
            &StatusTarget::Verdict(&pending_target),
            "acme/demo",
            Some((7, 42))
        ));
        assert_eq!(status_verdict("pending"), None);
    }
}
