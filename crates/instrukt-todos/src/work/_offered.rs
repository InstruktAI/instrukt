//! A change made on a build computer outside any todo, whose project keeps
//! its todos elsewhere: its commits, their review and its hand-in go to the
//! home computer (`project/instrukt/spec/feature/runner/worktree-submission`,
//! "From a build computer").
//!
//! The commits travel first, over the project's own remote and under a ref
//! named by the commit. Home keeps them under the same ref of its own and
//! clears the one on the remote, so nothing there is left to remove later.

use std::path::Path;

use instrukt_core::ids::CommitSha;
use instrukt_core::{git, github};
use instrukt_runner::interfaces::{ProjectRef, TodoWorkspaceOwnership};
use instrukt_runner::review::{PresenceAnswer, SessionPresence};
use instrukt_runner::worktree_submission::{self, WorktreeSubmission};

use super::_error::WorkError;
use super::_hosted::Answer;
use super::_remote::RemoteOperation;
use super::Work;
use super::review::{
    self, CommitEvidence, ExemptRequest, Exemption, RecordRequest, Recorded, ReviewError,
};

/// Where commits another computer hands over are kept until the canonical
/// branch has them.
pub(super) const OFFERED: &str = "refs/instrukt/offered";

fn offered(commit: &CommitSha) -> String {
    format!("{OFFERED}/{commit}")
}

fn remote(root: &Path) -> Result<String, WorkError> {
    let base = github::default_branch(root)?;
    github::tracked_remote(root, &base)?.ok_or_else(|| {
        WorkError::refused(format!(
            "the default branch `{base}` tracks no remote to exchange commits through"
        ))
    })
}

/// Sends `commit` of the checkout `root` to where home takes it from.
fn offer(root: &Path, commit: &CommitSha) -> Result<(), WorkError> {
    let refspec = format!("{commit}:{}", offered(commit));
    git::run_remote(root, ["push", "--quiet", "--", &remote(root)?, &refspec])?;
    Ok(())
}

/// Takes `commit` as another computer offered it, unless this one has it, and
/// clears it from the remote.
pub(super) fn take(root: &Path, commit: &CommitSha) -> Result<(), WorkError> {
    let kept = offered(commit);
    let remote = remote(root)?;
    if !git::succeeds(root, ["show-ref", "--verify", "--quiet", &kept])? {
        let refspec = format!("{kept}:{kept}");
        // With the canonical branch as it is now: a review is judged against
        // it, and the sender can have started from a newer one.
        let base = github::default_branch(root)?;
        let canonical = format!("+refs/heads/{base}:refs/remotes/{remote}/{base}");
        let fetch = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--",
            &remote,
            &refspec,
            &canonical,
        ];
        git::run_remote(root, fetch)?;
    }
    // The name says which commit it is; what it holds is the sender's word.
    if git::run(root, ["rev-parse", "--verify", &kept])?.trim() != commit.as_str() {
        git::run(root, ["update-ref", "-d", &kept])?;
        return Err(WorkError::refused(format!(
            "commit {commit} has not reached your home computer; try again"
        )));
    }
    let cleared = git::run_remote(root, ["push", "--quiet", "--delete", "--", &remote, &kept]);
    if let Err(error) = cleared
        .map_err(WorkError::from)
        .and_then(|_| forget_merged(root))
    {
        tracing::warn!(event = "offered_commits_left", %commit, %error);
    }
    Ok(())
}

/// Lets go of kept commits the canonical branch has by now.
fn forget_merged(root: &Path) -> Result<(), WorkError> {
    let canonical = format!(
        "refs/remotes/{}/{}",
        remote(root)?,
        github::default_branch(root)?
    );
    let merged = git::run(
        root,
        [
            "for-each-ref",
            "--format=%(refname)",
            "--merged",
            &canonical,
            OFFERED,
        ],
    )?;
    for reference in merged.lines() {
        git::run(root, ["update-ref", "-d", reference])?;
    }
    Ok(())
}

/// `text` as the commit it names in the checkout `root`.
fn commit_named(root: &Path, text: &str) -> Result<CommitSha, WorkError> {
    let object = format!("{text}^{{commit}}");
    CommitSha::parse(text)
        .ok()
        .filter(|_| {
            git::succeeds(root, ["rev-parse", "--verify", "--quiet", &object]).unwrap_or(false)
        })
        .ok_or_else(|| WorkError::refused(format!("`{text}` is not the full id of a commit here")))
}

fn as_refused(error: ReviewError) -> WorkError {
    match error {
        ReviewError::Refused(reason) => WorkError::Refused(reason),
        other => WorkError::refused(other.to_string()),
    }
}

impl Work {
    /// Records a verdict (`instrukt review record`) where the project's
    /// evidence is.
    pub fn record_review(
        &self,
        project: &ProjectRef,
        request: &RecordRequest,
        presence: &dyn SessionPresence,
    ) -> Result<Recorded, WorkError> {
        let Some(home) = self.list_elsewhere(project)? else {
            return self.record_review_here(project, request, presence);
        };
        let head = commit_named(&project.root, &request.head)?;
        // Home cannot tell whether a reviewer on this computer is still there.
        let held: CommitEvidence = home.read(RemoteOperation::ReviewEvidence {
            commit: head.clone(),
        })?;
        if let Some(current) = held.current()
            && Some(&current.reviewer) != request.caller.as_ref()
            && presence.presence(&current.reviewer.to_string()) != PresenceAnswer::NotHeld
        {
            return Err(WorkError::refused(format!(
                "{head} is settled by session {}'s verdict, which is still held by the runtime; see `instrukt review show {head}`",
                current.reviewer
            )));
        }
        offer(&project.root, &head)?;
        home.read(RemoteOperation::RecordReview {
            request: request.clone(),
        })
    }

    /// Records the verdict here. The same one given again is the one that
    /// stands, for a sender whose answer was lost.
    pub(super) fn record_review_here(
        &self,
        project: &ProjectRef,
        request: &RecordRequest,
        presence: &dyn SessionPresence,
    ) -> Result<Recorded, WorkError> {
        let here = review::project(project.slug.clone(), &project.root);
        let recorded = review::record(self.home(), &here, request, presence, &|| self.now());
        let error = match recorded {
            Ok(recorded) => return Ok(recorded),
            Err(error) => error,
        };
        if self.remote().is_some()
            && let Ok(head) = CommitSha::parse(&request.head)
            && let Some(current) = review::evidence(self.home(), &project.slug, &head)
                .map_err(as_refused)?
                .current()
            && Some(&current.reviewer) == request.caller.as_ref()
            && current.verdict == request.verdict
            && current.report == request.report
        {
            return Ok(Recorded {
                head,
                version: current.number,
                name: current.name.clone(),
                moment: current.moment,
                base: current.base.clone(),
                reviewer: current.reviewer.clone(),
                recorded_at: current.recorded_at,
            });
        }
        Err(as_refused(error))
    }

    /// Records that a commit owes no review (`instrukt review exempt`) where
    /// the project's evidence is.
    pub fn exempt_from_review(
        &self,
        project: &ProjectRef,
        request: &ExemptRequest,
    ) -> Result<Exemption, WorkError> {
        let Some(home) = self.list_elsewhere(project)? else {
            return self.exempt_from_review_here(project, request);
        };
        offer(
            &project.root,
            &commit_named(&project.root, &request.commit)?,
        )?;
        home.read(RemoteOperation::ExemptFromReview {
            request: request.clone(),
        })
    }

    pub(super) fn exempt_from_review_here(
        &self,
        project: &ProjectRef,
        request: &ExemptRequest,
    ) -> Result<Exemption, WorkError> {
        let here = review::project(project.slug.clone(), &project.root);
        let exempted = review::exempt(self.home(), &here, request, &|| self.now());
        let error = match exempted {
            Ok(exemption) => return Ok(exemption),
            Err(error) => error,
        };
        if self.remote().is_some()
            && let Ok(commit) = CommitSha::parse(&request.commit)
            && let Some(held) = review::evidence(self.home(), &project.slug, &commit)
                .map_err(as_refused)?
                .exemption
            && held.declared_by == request.caller
            && held.basis == request.basis
        {
            return Ok(held);
        }
        Err(as_refused(error))
    }

    /// A commit's review evidence (`instrukt review show`), from where the
    /// project's is.
    pub fn review_evidence(
        &self,
        project: &ProjectRef,
        commit: &CommitSha,
    ) -> Result<CommitEvidence, WorkError> {
        match self.list_elsewhere(project)? {
            Some(home) => home.read(RemoteOperation::ReviewEvidence {
                commit: commit.clone(),
            }),
            None => review::evidence(self.home(), &project.slug, commit).map_err(as_refused),
        }
    }

    /// Hands the ad-hoc worktree `cwd` lies in to integration
    /// (`instrukt repo submit`), where the project is integrated.
    pub fn submit_worktree(
        &self,
        cwd: &Path,
        ownership: &dyn TodoWorkspaceOwnership,
    ) -> Result<WorktreeSubmission, WorkError> {
        let refused =
            |error: worktree_submission::SubmissionError| WorkError::refused(error.to_string());
        let (home, now) = (self.home(), self.now());
        let submission =
            worktree_submission::inspect(home, cwd, self.env(), ownership, now).map_err(refused)?;
        let project = ProjectRef {
            slug: submission.project.clone(),
            root: submission.worktree.clone(),
        };
        let Some(elsewhere) = self.list_elsewhere(&project)? else {
            worktree_submission::record_submission(home, &submission).map_err(refused)?;
            return Ok(submission);
        };
        if self.runs_for_another(cwd)? {
            return Err(refused(
                worktree_submission::SubmissionError::TodoOwnedWorktree {
                    project: submission.project,
                    worktree: submission.worktree,
                },
            ));
        }
        offer(&submission.worktree, &submission.head)?;
        let handed: Answer<()> = elsewhere.ask(RemoteOperation::Submit {
            submission: submission.clone(),
        })?;
        match handed {
            Answer::Done(()) | Answer::Applied(_) => {}
        }
        // The hand-in stands. What is left is freeing the worktree here once
        // the canonical branch has it.
        if let Err(error) = worktree_submission::await_merge(home, &submission) {
            tracing::warn!(event = "submitted_worktree_not_left", %error);
        }
        Ok(submission)
    }
}
