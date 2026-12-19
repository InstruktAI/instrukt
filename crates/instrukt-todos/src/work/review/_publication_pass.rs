//! Verdict publication pass and pre-readiness owed-destination check
//! (`github-apps`, Verdict publication).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::{ProjectRef, PublishPass, PublishTrigger};
use jiff::Timestamp;

use super::_publication_store::{PublicationKey, PublicationRecord};
use super::_recognition::{StatusTarget, Target};
use super::{
    _candidate, _coreview_store, _publication, _publication_store, _recognition, _store,
    PullHeadRecord, ReviewError, ReviewWork, Verdict, Version, derived_target, evidence,
    maintain_coreview_lifecycle, project, refused, retention_cutoff, standing_derived,
};

fn owes_status(
    publications: &BTreeMap<PublicationKey, PublicationRecord>,
    commit: &CommitSha,
    target: &StatusTarget<'_>,
    wanted_link: Option<&str>,
    trigger: &PublishTrigger,
) -> bool {
    let row = publications
        .get(&PublicationKey::Status(commit.clone()))
        .and_then(PublicationRecord::as_commit_status);
    _publication_store::commit_status_need(row, target, wanted_link, commit, trigger).is_owed()
}

fn owes_delivery(
    publications: &BTreeMap<PublicationKey, PublicationRecord>,
    commit: &CommitSha,
    target: &Target,
    pulls: &[u64],
    trigger: &PublishTrigger,
) -> bool {
    let mut lowest_link: Option<&str> = None;
    for &pr in pulls {
        let row = publications
            .get(&PublicationKey::PullReview {
                commit: commit.clone(),
                pull_request: pr,
            })
            .and_then(PublicationRecord::as_pull_review);
        if _publication_store::pull_review_need(row, &target.published, commit, pr, trigger)
            .is_owed()
        {
            return true;
        }
        if lowest_link.is_none() {
            lowest_link = row.and_then(|r| r.review_url.as_deref());
        }
    }
    owes_status(
        publications,
        commit,
        &StatusTarget::Verdict(target),
        lowest_link,
        trigger,
    )
}

fn owes_derived_delivery(
    publications: &BTreeMap<PublicationKey, PublicationRecord>,
    commit: &CommitSha,
    target: &Target,
    pulls: &[u64],
    trigger: &PublishTrigger,
) -> bool {
    let status_target = StatusTarget::Verdict(target);
    let status_row = publications
        .get(&PublicationKey::Status(commit.clone()))
        .and_then(PublicationRecord::as_commit_status);
    if _publication_store::commit_status_presence(
        status_row,
        &status_target,
        commit,
        trigger,
        false,
    ) == _publication_store::StatusPresence::UnconfirmedIdle
    {
        return false;
    }
    let mut lowest_link: Option<&str> = None;
    for &pr in pulls {
        let row = publications
            .get(&PublicationKey::PullReview {
                commit: commit.clone(),
                pull_request: pr,
            })
            .and_then(PublicationRecord::as_pull_review);
        if _publication_store::pull_review_need(row, &target.published, commit, pr, trigger)
            .is_owed()
        {
            return true;
        }
        if lowest_link.is_none() {
            lowest_link = row.and_then(|r| r.review_url.as_deref());
        }
    }
    lowest_link.is_some()
        && _publication_store::commit_status_need(
            status_row,
            &status_target,
            lowest_link,
            commit,
            trigger,
        )
        .is_owed()
}

fn head_noticed(trigger: &PublishTrigger, commit: &CommitSha, pulls: &[u64]) -> bool {
    trigger.notice_commits.contains(commit)
        || pulls.iter().any(|pr| trigger.notice_pulls.contains(pr))
}

fn pulls_for_commit(eligible: &[(u64, CommitSha)], commit: &CommitSha) -> Vec<u64> {
    let mut pulls: Vec<u64> = eligible
        .iter()
        .filter(|(_, head)| head == commit)
        .map(|(number, _)| *number)
        .collect();
    pulls.sort_unstable();
    pulls.dedup();
    pulls
}

fn standing_status_override(
    home: &Home,
    project: &ProjectSlug,
    commit: &CommitSha,
    version: &Version,
    pulls: &[u64],
    recorded_pull_heads: &[PullHeadRecord],
    owner_approval_required: bool,
) -> Result<Option<_recognition::StatusOverride>, ReviewError> {
    if version.verdict != Verdict::Approve {
        return Ok(None);
    }
    let mut headed_pulls: BTreeSet<u64> = pulls.iter().copied().collect();
    for head_row in recorded_pull_heads {
        if &head_row.head_commit == commit {
            headed_pulls.insert(head_row.pull_request);
        }
    }
    for pr in headed_pulls {
        if _coreview_store::head_lacks_owner_approval(
            home,
            project,
            pr,
            commit,
            owner_approval_required,
        )? {
            return Ok(Some(_recognition::StatusOverride::PendingOwnerApproval));
        }
    }
    Ok(None)
}

/// Pure local check (zero GitHub calls, zero credentials): whether `project_ref`
/// owes any verdict publication write, candidate status write, or triggered
/// cold-computer recognition on this pass.
///
/// Uses `_publication_store`'s `pull_review_need` and `commit_status_need`
/// predicates shared with `_recognition::Publication`.
pub(super) fn has_owed_publications(
    work: &ReviewWork,
    project_ref: &ProjectRef,
    eligible: &[(u64, CommitSha)],
    candidate: Option<&CommitSha>,
    trigger: &PublishTrigger,
) -> Result<bool, ReviewError> {
    if trigger.sweep {
        return Ok(true);
    }
    let home = &work.home;
    let project = &project_ref.slug;
    let owner_approval_required =
        instrukt_core::config::Configuration::load(home, Some(&project_ref.root))
            .and_then(|cfg| cfg.review_owner_approval())
            .map_err(|error| refused(error.to_string()))?;
    let publications = _publication_store::load_project(home, project)?;
    let (standing, recorded_pull_heads) = match _store::reader(home)? {
        Some(conn) => (
            _store::standing(&conn, project)?,
            _coreview_store::load_pull_heads(&conn, project)?,
        ),
        None => (Vec::new(), Vec::new()),
    };

    // 1. Standing local head verdicts.
    for (commit, version) in &standing {
        let pulls = pulls_for_commit(eligible, commit);
        let status_override = standing_status_override(
            home,
            project,
            commit,
            version,
            &pulls,
            &recorded_pull_heads,
            owner_approval_required,
        )?;
        let target = _recognition::Target {
            published: _publication::Published {
                verdict: version.verdict,
                name: version.name.clone(),
                moment: version.moment,
            },
            body: None,
            status_first: false,
            status_override,
        };
        if owes_delivery(&publications, commit, &target, &pulls, trigger) {
            return Ok(true);
        }
    }

    // 2. Standing derived approvals: only derived approvals already recorded on
    // GitHub (or noticed/swept) owe delivery here; unrecorded derived approvals
    // for non-active candidates do not re-read GitHub on idle rounds.
    let derived = standing_derived(home, project)?;
    for approval in &derived {
        let commit = &approval.candidate;
        let target = derived_target(approval);
        if owes_derived_delivery(
            &publications,
            commit,
            &target,
            &pulls_for_commit(eligible, commit),
            trigger,
        ) {
            return Ok(true);
        }
    }

    // 3. Cold-computer recognition owed on noticed heads/PRs, or locally
    // covered PR heads whose derived approval is not recorded yet.
    let mut heads: Vec<&CommitSha> = eligible.iter().map(|(_, head)| head).collect();
    heads.sort();
    heads.dedup();
    for commit in heads {
        if standing.iter().any(|(held, _)| held == commit)
            || derived.iter().any(|approval| &approval.candidate == commit)
        {
            continue;
        }
        let pulls = pulls_for_commit(eligible, commit);
        if head_noticed(trigger, commit, &pulls) {
            return Ok(true);
        }
        let held_locally = instrukt_core::git::succeeds(
            &project_ref.root,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{}^{{commit}}", commit.as_str()),
            ],
        )?;
        if held_locally
            && matches!(
                _candidate::candidate_gate_holds(work, project_ref, commit, owner_approval_required),
                Ok(holds) if holds.is_empty()
            )
            && _candidate::candidate_is_locally_covered(work, project_ref, commit).unwrap_or(false)
        {
            return Ok(true);
        }
    }

    // 4. Active candidate gate-hold or newly-covered derived approval status.
    if let Some(cand) = candidate {
        let holds =
            _candidate::candidate_gate_holds(work, project_ref, cand, owner_approval_required)
                .map_err(refused)?;
        if let Some(cause) = _candidate::primary_gate_hold_cause(&holds) {
            if owes_status(
                &publications,
                cand,
                &StatusTarget::GateHold(cause),
                None,
                trigger,
            ) {
                return Ok(true);
            }
        } else {
            let held = evidence(home, project, cand)?;
            let settled_own = held
                .current()
                .is_some_and(|version| version.base_on_canonical);
            if !settled_own {
                let settled_derived = derived
                    .iter()
                    .find(|a| &a.candidate == cand && a.withdrawn.is_none())
                    .is_some_and(|approval| {
                        !owes_status(
                            &publications,
                            cand,
                            &StatusTarget::Verdict(&derived_target(approval)),
                            None,
                            trigger,
                        )
                    });
                if !settled_derived
                    && _candidate::candidate_is_locally_covered(work, project_ref, cand)?
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// Publishes the current verdict of every commit whose head verdict stands
/// here, and recognises what the reviewer bot already published for each
/// eligible head this computer holds no evidence of (`github-apps`, Verdict
/// publication).
///
/// On idle rounds between sweeps for cold-computer heads, re-parses already
/// cached `request_validators` responses with zero GitHub calls so recognised
/// heads stay unasked for review without persisting a separate mirror table.
pub(super) fn publish(
    home: &Home,
    access: &super::super::GitHubAccess,
    pass: &PublishPass<'_>,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<BTreeSet<CommitSha>, ReviewError> {
    let project_ref = pass.project;
    let repository = pass.repository;
    let eligible = pass.eligible;
    let candidate = pass.candidate;
    let trigger = pass.trigger;
    let project_slug = &project_ref.slug;
    let project_cfg = instrukt_core::config::Configuration::load(home, Some(&project_ref.root))
        .map_err(|error| refused(error.to_string()))?;
    let owner_approval_required = project_cfg
        .review_owner_approval()
        .map_err(|error| refused(error.to_string()))?;
    let contributor_intake = project_cfg
        .review_contributor_intake()
        .map_err(|error| refused(error.to_string()))?;
    let reviewer = access
        .review_identities()
        .map_err(|error| refused(error.to_string()))?
        .reviewer;
    let publication = _recognition::Publication::new(_recognition::PublicationContext {
        home,
        access,
        project: project_slug,
        repository,
        reviewer: &reviewer,
        now,
        clock,
    })?
    .with_contributor_intake(contributor_intake);
    let (standing, recorded_pull_heads) = match _store::reader(home)? {
        Some(conn) => (
            _store::standing(&conn, project_slug)?,
            _coreview_store::load_pull_heads(&conn, project_slug)?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    for (commit, version) in &standing {
        let pulls = pulls_for_commit(eligible, commit);
        let status_override = standing_status_override(
            home,
            project_slug,
            commit,
            version,
            &pulls,
            &recorded_pull_heads,
            owner_approval_required,
        )?;
        let target = _recognition::Target {
            published: _publication::Published {
                verdict: version.verdict,
                name: version.name.clone(),
                moment: version.moment,
            },
            body: Some(_publication::body(
                &version.name,
                version.moment,
                &version.report,
                commit,
            )),
            status_first: false,
            status_override,
        };
        publication.deliver(commit, &target, &pulls, trigger)?;
    }
    let mut current: Vec<CommitSha> = standing.iter().map(|(commit, _)| commit.clone()).collect();
    current.extend(candidate.cloned());
    let derived = standing_derived(home, project_slug)?;
    for approval in &derived {
        // Only a derived approval GitHub already shows as the status is
        // completed here; the active candidate's own pass publishes one GitHub
        // does not show. On idle rounds without a recorded status, skip reading
        // GitHub so unrecorded non-active derived approvals stay idle.
        let target = derived_target(approval);
        match publication.status_shows(&approval.candidate, &target, trigger, false) {
            Ok(true) => {
                publication.deliver(
                    &approval.candidate,
                    &target,
                    &pulls_for_commit(eligible, &approval.candidate),
                    trigger,
                )?;
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(
                    event = "review_derived_status_check_failed",
                    project = %project_slug,
                    candidate = %approval.candidate,
                    error = %error
                );
            }
        }
    }
    let mut heads: Vec<&CommitSha> = eligible.iter().map(|(_, head)| head).collect();
    heads.sort();
    heads.dedup();
    let mut recognised_commits = BTreeSet::new();
    for commit in heads {
        // A commit whose verdict this computer holds is published from it,
        // never recognised.
        if standing.iter().any(|(held, _)| held == commit)
            || derived.iter().any(|approval| &approval.candidate == commit)
        {
            continue;
        }
        current.push(commit.clone());
        let pulls = pulls_for_commit(eligible, commit);
        let should_recognise_live = trigger.sweep || head_noticed(trigger, commit, &pulls);
        if !should_recognise_live {
            match publication.recognise_cached(commit, &pulls) {
                Ok(Some(_)) => {
                    recognised_commits.insert(commit.clone());
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(
                        event = "review_cached_recognition_failed",
                        project = %project_slug,
                        commit = %commit,
                        error = %error
                    );
                }
            }
            continue;
        }
        let recognised = match publication.recognise(commit, &pulls) {
            Ok(recognised) => recognised,
            Err(error) => {
                tracing::warn!(event = "review_recognition_failed", project = %project_slug, commit = %commit, error = %error);
                continue;
            }
        };
        let Some(recognised) = recognised else {
            continue;
        };
        recognised_commits.insert(commit.clone());
        tracing::info!(event = "review_verdict_recognised", project = %project_slug, commit = %commit, verdict = recognised.published.verdict.as_str());
        let status_override = if recognised.published.verdict == Verdict::Approve {
            let mut awaiting_owner = false;
            for &pr in &pulls {
                if _coreview_store::head_lacks_owner_approval(
                    home,
                    project_slug,
                    pr,
                    commit,
                    owner_approval_required,
                )? {
                    awaiting_owner = true;
                    break;
                }
            }
            awaiting_owner.then_some(_recognition::StatusOverride::PendingOwnerApproval)
        } else {
            None
        };
        let target = _recognition::Target {
            published: recognised.published,
            body: recognised.body,
            status_first: false,
            status_override,
        };
        publication.deliver(commit, &target, &pulls, trigger)?;
    }
    let mut db = _store::open(home)?;
    db.write(|tx| _store::retire_derived(tx, project_slug, retention_cutoff(now), &current))?;
    drop(db);
    let mut keep_commits: BTreeSet<CommitSha> = current.into_iter().collect();
    keep_commits.extend(derived.iter().map(|approval| approval.candidate.clone()));
    let keep_pulls: BTreeSet<u64> = eligible.iter().map(|(number, _)| *number).collect();
    publication.prune_validators(&keep_commits, &keep_pulls);
    if trigger.sweep
        && let Err(error) =
            _publication_store::prune(home, project_slug, &keep_commits, &keep_pulls)
    {
        tracing::warn!(event = "review_publications_prune_failed", project = %project_slug, error = %error);
    }
    let review_project = project(project_ref.slug.clone(), &project_ref.root);
    maintain_coreview_lifecycle(home, &review_project, &keep_pulls, &BTreeSet::new(), now)?;
    Ok(recognised_commits)
}
