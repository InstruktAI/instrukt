//! A company home's knowledge proposals in the review observation
//! (`project/instrukt/spec/feature/runner/pull-request-review`, Knowledge
//! proposals in a company home): opening a pull request for each admitted
//! proposal on a remote-tracking branch, handing an approved one to the
//! standing integrator as `runner.proposal_approved`, and raising what the
//! operator must see. Whether a head is admitted is the company context's
//! answer; GitHub is reached through work's boundary. A failure for one head
//! is warned and that head skipped; the next tick tries again, and nothing
//! here writes state but the readiness cause and the event.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use instrukt_core::ids::CommitSha;
use instrukt_core::interfaces::ReviewReadiness;

use super::_eligibility::TrustedAuthor;
use super::{REMOTE, ReviewPass};
use crate::events::Event;
use crate::interfaces::{
    CompanyPorts, ProposalAnswer, ProposalOpening, ProposalPull, ProposalSource,
    ProposalStoreCondition,
};
use crate::maintenance::{ProposalBlockCause, ProposalBlockedItem};
use crate::runner::RoundTrigger;
use crate::self_update::_state::redact_error;
use crate::state::{
    ReadSubjectKind, load_read_heads, prune_read_heads, read_heads_need_prune, record_read_heads,
};

/// Proposal upkeep observations collected across `_proposals::open` and
/// `_proposals::hand_off` for one complete company-home review pass.
#[derive(Debug, Default)]
pub(super) struct ProposalPassObservations {
    pub(super) blocked: Vec<ProposalBlockedItem>,
    pub(super) incomplete: bool,
}

/// The references this running process already raised as anomalies, so
/// each is raised once per process.
#[derive(Debug, Default)]
pub struct ProposalReports(Mutex<BTreeSet<String>>);

impl ProposalReports {
    /// Whether `reference` is raised for the first time in this process.
    fn first(&self, reference: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(reference.to_owned())
    }
}

/// The proposal heads among the remote-tracking branches `listing` names
/// (`<refname> <sha>` per line): every branch of the remote but the
/// canonical branch, the integration branch and `HEAD`.
fn proposal_heads(listing: &str, canonical: &str) -> Vec<(String, CommitSha)> {
    let prefix = format!("refs/remotes/{REMOTE}/");
    listing
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(name, sha)| {
            let branch = name.strip_prefix(prefix.as_str())?;
            if branch == canonical || branch == crate::sources::INTEGRATE_BRANCH || branch == "HEAD"
            {
                return None;
            }
            Some((branch.to_owned(), CommitSha::parse(sha.trim()).ok()?))
        })
        .collect()
}

/// Pre-computed proposal opening plan for one company home on one round.
///
/// Built once before `port.readiness` (`review::prepare`) so `git fetch --prune`,
/// ref listing, local admission checks, and `read_heads` pruning run once per
/// round and both the pre-readiness gate and `open` consume the exact same plan.
pub(super) struct ProposalPlan {
    canonical: String,
    tracked: String,
    read_heads: BTreeMap<(ReadSubjectKind, String), CommitSha>,
    to_check: Vec<(String, CommitSha)>,
    obs: ProposalPassObservations,
}

impl ProposalPlan {
    pub(super) fn has_github_work(&self) -> bool {
        !self.to_check.is_empty()
    }
}

/// Runs the pruning Git fetch, branch ref inspection, local
/// `company.admitted_proposal(..., Recorded)` check, and durable `read_heads`
/// comparison once (zero GitHub calls).
pub(super) fn plan(
    home: &instrukt_core::home::Home,
    state: &crate::state::RunnerState,
    project: &crate::interfaces::ProjectRef,
    company: &dyn CompanyPorts,
    trigger: &RoundTrigger<'_>,
) -> Result<ProposalPlan, String> {
    let slug = &project.slug;
    let root = &project.root;
    let mut obs = ProposalPassObservations::default();
    instrukt_core::git::run(root, ["fetch", "--quiet", "--prune", REMOTE])
        .map_err(|error| error.to_string())?;
    let canonical = instrukt_core::git::default_branch(root, REMOTE).map_err(|e| e.to_string())?;
    let tracked = format!("refs/remotes/{REMOTE}/{canonical}");
    let prefix = format!("refs/remotes/{REMOTE}");
    let listing = instrukt_core::git::run(
        root,
        [
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            prefix.as_str(),
        ],
    )
    .map_err(|error| error.to_string())?;
    let heads = proposal_heads(&listing, &canonical);

    let read_heads = match load_read_heads(state, slug) {
        Ok(loaded) => loaded,
        Err(error) => {
            tracing::warn!(event = "read_heads_unreadable", project = %slug, error = %error);
            BTreeMap::new()
        }
    };
    let live_branches: BTreeSet<String> = heads.iter().map(|(branch, _)| branch.clone()).collect();
    if read_heads_need_prune(&read_heads, ReadSubjectKind::Proposal, &live_branches)
        && let Err(error) = prune_read_heads(state, slug, ReadSubjectKind::Proposal, &live_branches)
    {
        tracing::warn!(event = "read_heads_prune_failed", project = %slug, kind = ReadSubjectKind::Proposal.as_str(), error = %error);
    }

    let mut admitted_heads = Vec::new();
    for (branch, head) in heads {
        let admitted = match company.admitted_proposal(home, root, &head, ProposalSource::Recorded)
        {
            Ok(admitted) => admitted,
            Err(error) => {
                tracing::warn!(event = "proposal_opening_failed", project = %slug, branch = %branch, head = %head, error = %error.0, "the next tick tries again");
                obs.incomplete = true;
                continue;
            }
        };
        if admitted {
            admitted_heads.push((branch, head));
        }
    }

    let check_all =
        !trigger.notices.pull_requests.is_empty() || trigger.owed.proposals || trigger.sweep;
    let to_check = if check_all {
        admitted_heads
    } else {
        admitted_heads
            .into_iter()
            .filter(|(branch, head)| {
                read_heads.get(&(ReadSubjectKind::Proposal, branch.clone())) != Some(head)
            })
            .collect()
    };

    Ok(ProposalPlan {
        canonical,
        tracked,
        read_heads,
        to_check,
        obs,
    })
}

/// Steps one to four of a company home's pass, consuming the already-computed
/// [`ProposalPlan`] (zero repeat `git fetch --prune`). Asks
/// `proposal_readiness` and calls `heads_pull`/`open_proposal` ONLY when
/// `plan.to_check` is non-empty. On `ReviewReadiness::Unmet`, records the
/// observed proposal heads in `read_heads` so idle rounds between sweeps do not
/// re-ask `proposal_readiness` until the next sweep or a new head.
pub(super) fn open(
    pass: &ReviewPass<'_>,
    plan: ProposalPlan,
    trigger: &mut RoundTrigger<'_>,
) -> Result<(ProposalPassObservations, bool), String> {
    let project = &pass.project.slug;
    let root = &pass.project.root;
    let ProposalPlan {
        canonical,
        tracked,
        read_heads,
        to_check,
        mut obs,
    } = plan;
    if to_check.is_empty() {
        trigger.owed.proposals = false;
        return Ok((obs, false));
    }

    let readiness = pass
        .port
        .proposal_readiness(pass.repository, (pass.clock)());
    let met = match readiness {
        ReviewReadiness::Met { .. } => true,
        ReviewReadiness::Unmet(finding) => {
            tracing::warn!(event = "proposal_readiness_unmet", project = %project, finding = %finding, "proposal pull requests are not opened until the finding is repaired");
            obs.blocked.push(ProposalBlockedItem {
                target: "proposal-readiness".into(),
                cause: ProposalBlockCause::ReadinessUnmet,
                finding: redact_error(&finding),
            });
            // Record the observed proposal heads so idle rounds between sweeps
            // make zero GitHub calls while readiness remains Unmet; the next
            // sweep or a new proposal head re-checks readiness.
            let to_record: Vec<(ReadSubjectKind, &str, &CommitSha)> = to_check
                .iter()
                .filter(|(branch, head)| {
                    read_heads.get(&(ReadSubjectKind::Proposal, branch.clone())) != Some(head)
                })
                .map(|(branch, head)| (ReadSubjectKind::Proposal, branch.as_str(), head))
                .collect();
            if !to_record.is_empty()
                && let Err(error) = record_read_heads(pass.state, project, &to_record, pass.now)
            {
                tracing::warn!(event = "read_heads_record_failed", project = %project, error = %error);
            }
            trigger.owed.proposals = false;
            false
        }
        ReviewReadiness::CannotAsk(cause) => {
            if let Err(error) =
                crate::ci::record_source_cause(pass.state, project, &cause, (pass.clock)())
            {
                tracing::warn!(event = "ci_observation_state_failed", error = %error);
            }
            tracing::warn!(event = "proposal_readiness_unavailable", project = %project, cause = %cause);
            obs.incomplete = true;
            trigger.owed.proposals = true;
            false
        }
    };
    if !met {
        return Ok((obs, false));
    }

    let mut pulls_changed = false;
    let mut any_failed = false;
    let mut to_record: Vec<(ReadSubjectKind, &str, &CommitSha)> = Vec::new();
    for (branch, head) in &to_check {
        let already_recorded =
            read_heads.get(&(ReadSubjectKind::Proposal, branch.clone())) == Some(head);
        match pass.port.heads_pull(pass.repository, head, pass.clock) {
            ProposalAnswer::Answered(true) => {
                if !already_recorded {
                    pulls_changed = true;
                    to_record.push((ReadSubjectKind::Proposal, branch.as_str(), head));
                }
                continue;
            }
            ProposalAnswer::Answered(false) => {}
            ProposalAnswer::CannotAsk(cause) => {
                tracing::warn!(event = "proposal_opening_failed", project = %project, branch = %branch, head = %head, error = %cause, "the next tick tries again");
                obs.incomplete = true;
                any_failed = true;
                continue;
            }
            ProposalAnswer::Refused(finding) => {
                tracing::warn!(event = "proposal_opening_failed", project = %project, branch = %branch, head = %head, error = %finding, "the next tick tries again");
                obs.blocked.push(ProposalBlockedItem {
                    target: branch.clone(),
                    cause: ProposalBlockCause::OpeningRefused,
                    finding: redact_error(&finding),
                });
                continue;
            }
        }
        match pass.port.open_proposal(
            &ProposalPull {
                root,
                repository: pass.repository,
                branch,
                base: &canonical,
                canonical: &tracked,
                head,
            },
            pass.clock,
        ) {
            ProposalAnswer::Answered(ProposalOpening::Opened(number)) => {
                tracing::info!(event = "proposal_pull_opened", project = %project, branch = %branch, head = %head, pull = number);
                pulls_changed = true;
                if !already_recorded {
                    to_record.push((ReadSubjectKind::Proposal, branch.as_str(), head));
                }
            }
            ProposalAnswer::Answered(ProposalOpening::AlreadyOpen) => {
                tracing::debug!(event = "proposal_pull_open_already", project = %project, branch = %branch, head = %head);
                if !already_recorded {
                    pulls_changed = true;
                    to_record.push((ReadSubjectKind::Proposal, branch.as_str(), head));
                }
            }
            ProposalAnswer::CannotAsk(cause) => {
                tracing::warn!(event = "proposal_opening_failed", project = %project, branch = %branch, head = %head, error = %cause, "the next tick tries again");
                obs.incomplete = true;
                any_failed = true;
            }
            ProposalAnswer::Refused(finding) => {
                tracing::warn!(event = "proposal_opening_failed", project = %project, branch = %branch, head = %head, error = %finding, "the next tick tries again");
                obs.blocked.push(ProposalBlockedItem {
                    target: branch.clone(),
                    cause: ProposalBlockCause::OpeningRefused,
                    finding: redact_error(&finding),
                });
            }
        }
    }
    if let Err(error) = record_read_heads(pass.state, project, &to_record, pass.now) {
        tracing::warn!(event = "read_heads_record_failed", project = %project, error = %error);
    }
    trigger.owed.proposals = any_failed;
    Ok((obs, pulls_changed))
}

/// Step five: for each open eligible pull request, maps its classified author
/// kind to its [`ProposalSource`] (`TrustedHumanPullRequest` for trusted human
/// authors, `Recorded` for configured App bots) and, when company admits the
/// current head for that source and work holds a current approving verdict
/// covering the canonical branch, logs `runner.proposal_approved` with that
/// verdict's pinned base.
pub(super) fn hand_off(
    pass: &ReviewPass<'_>,
    company: &dyn CompanyPorts,
    eligible: &[&super::_eligibility::Eligible],
    obs: &mut ProposalPassObservations,
) {
    let project = &pass.project.slug;
    for pull in eligible {
        let source = match pull.author {
            TrustedAuthor::Human => ProposalSource::TrustedHumanPullRequest,
            TrustedAuthor::Bot => ProposalSource::Recorded,
        };
        let owner_approval_required = pass.config.review_owner_approval().unwrap_or(false);
        let approved = company
            .admitted_proposal(pass.home, &pass.project.root, &pull.head, source)
            .map_err(|error| error.0)
            .and_then(|admitted| match admitted {
                true => pass.port.approved_head(
                    project,
                    pull.number,
                    &pull.head,
                    owner_approval_required,
                ),
                false => Ok(None),
            });
        let base = match approved {
            Ok(Some(base)) => base,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(event = "proposal_handoff_failed", project = %project, pull = pull.number, head = %pull.head, error = %error, "the next tick tries again");
                obs.blocked.push(ProposalBlockedItem {
                    target: format!("pull/{}", pull.number),
                    cause: ProposalBlockCause::HandoffFailed,
                    finding: redact_error(&error),
                });
                continue;
            }
        };
        let handoff = Event::ProposalApproved {
            project: project.clone(),
            pull_request: pull.number,
            head_branch: pull.head_branch.clone(),
            base_branch: pull.base_branch.clone(),
            head: pull.head.clone(),
            base,
        };
        match pass.log.log(&handoff) {
            Ok(crate::events::AppendOutcome::AlreadyLogged) => {
                tracing::debug!(event = "proposal_handoff_unchanged", project = %project, pull = pull.number, head = %pull.head);
            }
            Ok(crate::events::AppendOutcome::Appended) => {
                tracing::info!(event = "proposal_handed_off", project = %project, pull = pull.number, head = %pull.head);
            }
            Err(error) => {
                tracing::warn!(event = "proposal_handoff_failed", project = %project, pull = pull.number, head = %pull.head, error = %error, "the next tick tries again");
                obs.blocked.push(ProposalBlockedItem {
                    target: format!("pull/{}", pull.number),
                    cause: ProposalBlockCause::HandoffFailed,
                    finding: redact_error(&error.to_string()),
                });
            }
        }
    }
}

/// Raises, once per running process, each unestablished entry a
/// remote-tracking branch holds and a proposal store that is not usable.
pub(super) fn report(pass: &ReviewPass<'_>, company: &dyn CompanyPorts) {
    let root = &pass.project.root;
    let project = &pass.project.slug;
    match company.unestablished_proposals(pass.home, root) {
        Ok(entries) => {
            for entry in entries {
                let reference = format!("knowledge-proposal:{}/{}", entry.company, entry.commit);
                if pass.reports.first(&reference) {
                    crate::anomaly::notify(
                        pass.home,
                        pass.config,
                        pass.env,
                        Some(company),
                        &reference,
                        None,
                        pass.now,
                    );
                }
            }
        }
        Err(error) => {
            tracing::warn!(event = "proposal_lookup_failed", project = %project, error = %error.0);
        }
    }
    match company.proposal_store(pass.home, root) {
        Ok(ProposalStoreCondition::Usable) => {}
        Ok(_) => {
            let company_slug = project
                .as_str()
                .strip_prefix("company-")
                .unwrap_or(project.as_str());
            let reference = format!("knowledge-proposal-store:{company_slug}");
            if pass.reports.first(&reference) {
                crate::anomaly::notify(
                    pass.home,
                    pass.config,
                    pass.env,
                    Some(company),
                    &reference,
                    None,
                    pass.now,
                );
            }
        }
        Err(error) => {
            tracing::warn!(event = "proposal_lookup_failed", project = %project, error = %error.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::proposal_heads;

    #[test]
    fn only_remote_tracking_branches_other_than_canonical_integrate_and_head_are_proposals() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let listing = format!(
            "refs/remotes/origin/HEAD {a}\nrefs/remotes/origin/main {a}\nrefs/remotes/origin/integrate {a}\nrefs/remotes/origin/knowledge/pricing {b}\nrefs/remotes/upstream/other {b}\nrefs/heads/local {b}\n"
        );
        let heads = proposal_heads(&listing, "main");
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].0, "knowledge/pricing");
        assert_eq!(heads[0].1.as_str(), b);
    }
}
