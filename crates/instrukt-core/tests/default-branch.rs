//! The default branch and the commit it stands at, asked of a real repository
//! while what decides them changes.

mod common;

use std::path::Path;

use instrukt_core::fsx;
use instrukt_core::git::{RefListing, default_branch, default_branch_tip};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn commit(repo: &Path, message: &str) -> Result<String, Box<dyn std::error::Error>> {
    common::git(repo, ["commit", "--quiet", "--allow-empty", "-m", message])?;
    Ok(common::git(repo, ["rev-parse", "HEAD"])?)
}

/// Both questions name one branch; the tip is the second one's alone.
fn ask(repo: &Path) -> Result<(String, Option<String>), Box<dyn std::error::Error>> {
    let (branch, tip) = default_branch_tip(repo, "origin")?;
    assert_eq!(branch, default_branch(repo, "origin")?);
    Ok((branch, tip))
}

#[test]
fn the_default_branch_and_its_commit_are_what_the_repository_says_now() -> TestResult {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let repo = tmp.path();
    common::git(repo, ["init", "--quiet", "--initial-branch=trunk"])?;
    common::git(repo, ["config", "init.defaultBranch", "trunk"])?;
    assert_eq!(ask(repo)?, ("trunk".to_owned(), None));

    let first = commit(repo, "first")?;
    assert_eq!(ask(repo)?, ("trunk".to_owned(), Some(first)));
    let second = commit(repo, "second")?;
    assert_eq!(ask(repo)?, ("trunk".to_owned(), Some(second.clone())));

    // The remote's own word outranks the configuration, as soon as the
    // branch it names is there, and names a local branch that may not be.
    common::git(
        repo,
        [
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/release/next",
        ],
    )?;
    assert_eq!(ask(repo)?, ("trunk".to_owned(), Some(second.clone())));
    common::git(
        repo,
        ["update-ref", "refs/remotes/origin/release/next", &second],
    )?;
    assert_eq!(ask(repo)?, ("release/next".to_owned(), None));
    common::git(repo, ["checkout", "--quiet", "-b", "release/next"])?;
    let third = commit(repo, "third")?;
    assert_eq!(ask(repo)?, ("release/next".to_owned(), Some(third.clone())));

    // The remote's branch is told apart from the local one that is ahead, and
    // a ref whose name continues another's is not taken for it.
    let refs = RefListing::read(repo, "origin", &["refs/heads/release"])?;
    assert_eq!(refs.remote_default(), Some(("release/next", &*second)));
    assert_eq!(refs.tip("refs/heads/release/next"), Some(&*third));
    assert_eq!(refs.tip("refs/heads/release"), None);

    // A branch or remote whose name only begins alike decides nothing.
    common::git(
        repo,
        ["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    )?;
    common::git(
        repo,
        ["update-ref", "refs/remotes/origin-old/main", &second],
    )?;
    common::git(
        repo,
        [
            "symbolic-ref",
            "refs/remotes/origin-old/HEAD",
            "refs/remotes/origin-old/main",
        ],
    )?;
    common::git(repo, ["config", "init.defaultBranch", "release"])?;
    assert_eq!(ask(repo)?, ("release".to_owned(), None));
    Ok(())
}
