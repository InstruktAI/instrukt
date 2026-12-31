//! How commits made on the computer a todo runs on reach the todo's work
//! branch (`project/instrukt/spec/feature/runner/build-computers`, "A todo
//! on a build computer").
//!
//! That computer pushes to a ref of its placement and to nothing else. This
//! computer takes the commits from there and alone moves the work branch,
//! while the placement stands. What an earlier placement pushes later stays
//! on its own ref.

use std::path::Path;

use instrukt_core::ids::CommitSha;
use instrukt_core::{git, github};

use super::_error::WorkError;
use super::_model::{TodoId, TodoRecord};
use super::_placement::{self, RemoteCommand};
use super::_publication::{self, Pushed};
use super::_session::Session;
use super::Checkout;

/// Where the commits of `todo`'s placement `generation` arrive.
fn arrivals(todo: &TodoId, generation: u32) -> String {
    format!("refs/instrukt/placed/{}/{generation}", todo.as_str())
}

/// Publishes the head of `checkout` for the home computer of `todo`, from
/// the computer the todo runs on. Only ever adds commits.
pub fn publish(
    checkout: &Checkout,
    base_branch: &str,
    todo: &TodoId,
    generation: u32,
) -> Result<(), WorkError> {
    let remote = remote(&checkout.root, base_branch)?;
    let refspec = format!("{}:{}", checkout.head, arrivals(todo, generation));
    git::run_remote(&checkout.root, ["push", "--quiet", "--", &remote, &refspec])?;
    Ok(())
}

/// Takes the commits up to the head `command`'s checkout names and moves the
/// work branch of `record` there. Which branch that is stands in the record:
/// a checkout on any other is refused. So is a head that was not published,
/// and one that leaves out commits the branch already has.
pub(super) fn receive(
    s: &Session<'_>,
    record: &TodoRecord,
    command: &RemoteCommand,
    checkout: &Checkout,
) -> Result<(), WorkError> {
    let work_branch = work_branch(record);
    if checkout.branch != work_branch {
        return Err(WorkError::refused(format!(
            "work on this todo happens on `{work_branch}`, not on `{}`",
            checkout.branch
        )));
    }
    let root = &s.project.root;
    let head = &checkout.head;
    let stay = command.stay.as_ref().ok_or_else(_placement::outside)?;
    let arrivals = arrivals(&stay.todo, stay.generation);
    let remote = remote(root, &s.default_branch()?)?;
    let refspec = format!("{arrivals}:{arrivals}");
    git::run_remote(
        root,
        ["fetch", "--quiet", "--no-tags", "--", &remote, &refspec],
    )?;
    let object = format!("{head}^{{commit}}");
    let arrived = git::succeeds(root, ["rev-parse", "--verify", "--quiet", &object])?
        && git::succeeds(
            root,
            ["merge-base", "--is-ancestor", head.as_str(), &arrivals],
        )?;
    if !arrived {
        return Err(WorkError::refused(format!(
            "commit {head} has not reached the todo's home computer; publish it first"
        )));
    }
    let branch = format!("refs/heads/{work_branch}");
    let tip = tip(root, &branch)?;
    let moves = match &tip {
        None => true,
        Some(tip)
            if git::succeeds(
                root,
                ["merge-base", "--is-ancestor", head.as_str(), tip.as_str()],
            )? =>
        {
            false
        }
        Some(tip)
            if git::succeeds(
                root,
                ["merge-base", "--is-ancestor", tip.as_str(), head.as_str()],
            )? =>
        {
            true
        }
        Some(_) => {
            return Err(WorkError::refused(format!(
                "commit {head} leaves out commits `{work_branch}` already has"
            )));
        }
    };
    if !moves {
        return Ok(());
    }
    // Under the lock that also takes a todo back, so a placement that ended
    // meanwhile moves nothing. Git refuses if the branch is not at `tip`.
    let from = tip.as_ref().map_or("", CommitSha::as_str);
    _placement::while_placed(&s.store, command, || {
        git::run(root, ["update-ref", &branch, head.as_str(), from])?;
        Ok(())
    })
}

/// Publishes the work branch of `record` where the project's other branches
/// are.
pub(super) fn publish_branch(s: &Session<'_>, record: &TodoRecord) -> Result<(), WorkError> {
    let root = &s.project.root;
    let branch = work_branch(record);
    match _publication::push(root, &remote(root, &s.default_branch()?)?, &branch) {
        Pushed::Published => Ok(()),
        Pushed::Diverged => Err(WorkError::refused(format!(
            "the published `{branch}` has commits this todo's checkout lacks; merge them first"
        ))),
        Pushed::Unreached(reason) => {
            tracing::warn!(event = "handoff_branch_unpublished", branch, reason);
            Err(WorkError::refused(format!(
                "the home computer cannot publish `{branch}` now; hand it over again later"
            )))
        }
    }
}

fn work_branch(record: &TodoRecord) -> String {
    let recorded = record.branch.clone();
    recorded.unwrap_or_else(|| format!("{}/work", record.slug))
}

/// Frees the work branch `branch` of `todo`, whose commits came from another
/// computer, for a new worktree here, and returns the last commit that
/// arrived; `None` when none did. The commit keeps a ref of its own, so a
/// repeat finds it.
pub(super) fn release_branch(
    root: &Path,
    todo: &TodoId,
    generation: u32,
    branch: &str,
) -> Result<Option<CommitSha>, WorkError> {
    let full = format!("refs/heads/{branch}");
    let kept = format!("refs/instrukt/continued/{}/{generation}", todo.as_str());
    let Some(head) = tip(root, &full)? else {
        return tip(root, &kept);
    };
    let checked_out = git::run(root, ["worktree", "list", "--porcelain"])?
        .lines()
        .any(|line| line == format!("branch {full}"));
    if !checked_out {
        git::run(root, ["update-ref", &kept, head.as_str()])?;
        git::run(root, ["update-ref", "-d", &full, head.as_str()])?;
    }
    Ok(Some(head))
}

/// Deletes what the exchange of `todo`'s commits left, on `remote` and here,
/// once its work is on the canonical branch or withdrawn. The refs here go
/// last: while they are there, it is known that the rest is owed.
pub(super) fn forget(root: &Path, remote: &str, todo: &TodoId) -> Result<(), WorkError> {
    let placed = format!("refs/instrukt/placed/{}/", todo.as_str());
    let continued = format!("refs/instrukt/continued/{}/", todo.as_str());
    let listed = [
        "for-each-ref",
        "--format=%(refname)",
        placed.as_str(),
        continued.as_str(),
    ];
    let here = git::run(root, listed)?;
    if here.trim().is_empty() {
        return Ok(());
    }
    let there = git::run_remote(root, ["ls-remote", "--", remote, &format!("{placed}*")])?;
    let there: Vec<&str> = there
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    if !there.is_empty() {
        let delete = ["push", "--quiet", "--delete", "--", remote];
        git::run_remote(root, delete.into_iter().chain(there))?;
    }
    for reference in here.lines() {
        git::run(root, ["update-ref", "-d", reference])?;
    }
    Ok(())
}

fn tip(root: &Path, reference: &str) -> Result<Option<CommitSha>, WorkError> {
    if !git::succeeds(root, ["show-ref", "--verify", "--quiet", reference])? {
        return Ok(None);
    }
    super::_attempts::head(root, reference).map(Some)
}

fn remote(root: &Path, base_branch: &str) -> Result<String, WorkError> {
    github::tracked_remote(root, base_branch)?.ok_or_else(|| {
        WorkError::refused(format!(
            "the default branch `{base_branch}` tracks no remote to exchange commits through"
        ))
    })
}
