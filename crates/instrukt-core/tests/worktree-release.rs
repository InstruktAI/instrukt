//! `git::move_aside_and_remove` on real repositories: what a release that
//! frees the worktree's branch leaves behind when the worktree has to stay,
//! including one an interrupted release left in staging.

mod common;

use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use common::git;
use instrukt_core::fsx;
use instrukt_core::git::{MoveRemoveOutcome, move_aside_and_remove};
use tempfile::TempDir;

const BRANCH: &str = "topic";

type Checked<T = ()> = Result<T, Box<dyn Error>>;

/// A repository with a linked worktree on `topic`, one commit ahead of `main`.
struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    original: PathBuf,
    staging: PathBuf,
}

impl Fixture {
    fn new() -> Checked<Self> {
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let base = dir.path().canonicalize()?;
        let fixture = Self {
            _dir: dir,
            root: base.join("repo"),
            original: base.join("wt"),
            staging: base.join(".staged"),
        };
        fsx::create_dir_all(&fixture.root)?;
        git(&fixture.root, ["init", "--quiet", "--initial-branch=main"])?;
        commit(&fixture.root, "base")?;
        fixture.worktree(["add", "--quiet", "-b", BRANCH], &[&fixture.original])?;
        commit(&fixture.original, "work")?;
        Ok(fixture)
    }

    /// An earlier release moved the worktree aside, detached it and stopped.
    fn interrupted() -> Checked<Self> {
        let fixture = Self::new()?;
        fixture.worktree(["move"], &[&fixture.original, &fixture.staging])?;
        git(&fixture.staging, ["checkout", "--quiet", "--detach"])?;
        Ok(fixture)
    }

    /// The conversation's worktree, recreated at the original path.
    fn recreate(&self) -> Checked {
        self.worktree(["add", "--quiet"], &[&self.original, Path::new(BRANCH)])
    }

    fn worktree<const N: usize>(&self, verb: [&str; N], operands: &[&Path]) -> Checked {
        let args = std::iter::once("worktree")
            .chain(verb)
            .map(OsStr::new)
            .chain(operands.iter().map(|operand| operand.as_os_str()));
        git(&self.root, args)?;
        Ok(())
    }

    fn release(
        &self,
        already_staged: bool,
        recheck: impl Fn() -> Checked,
    ) -> Checked<MoveRemoveOutcome<String>> {
        Ok(move_aside_and_remove(
            &self.root,
            &self.original,
            &self.staging,
            Some(BRANCH),
            already_staged,
            |_| recheck().map_err(|why| why.to_string()),
        )?)
    }
}

fn commit(dir: &Path, message: &str) -> Checked<String> {
    git(dir, ["commit", "--quiet", "--allow-empty", "-m", message])?;
    head(dir)
}

fn head(dir: &Path) -> Checked<String> {
    Ok(git(dir, ["rev-parse", "HEAD"])?)
}

fn branch(dir: &Path) -> Checked<String> {
    Ok(git(dir, ["branch", "--show-current"])?)
}

#[test]
fn a_worktree_that_must_stay_returns_to_its_path_on_its_branch() -> Checked {
    let fixture = Fixture::new()?;
    let before = head(&fixture.original)?;

    let outcome = fixture.release(false, || Err("in use".into()))?;

    assert!(matches!(
        outcome,
        MoveRemoveOutcome::Kept {
            restore_note: None,
            ..
        }
    ));
    assert!(!fixture.staging.exists());
    assert_eq!(head(&fixture.original)?, before);
    assert_eq!(branch(&fixture.original)?, BRANCH);
    Ok(())
}

#[test]
fn a_worktree_its_user_detached_returns_to_its_path_detached() -> Checked {
    let fixture = Fixture::new()?;
    git(&fixture.original, ["checkout", "--quiet", "--detach"])?;

    let outcome = fixture.release(false, || Err("not on its branch".into()))?;

    assert!(matches!(
        outcome,
        MoveRemoveOutcome::Kept {
            restore_note: None,
            ..
        }
    ));
    assert_eq!(branch(&fixture.original)?, "");
    Ok(())
}

#[test]
fn a_worktree_an_interrupted_release_left_in_staging_returns_on_its_branch() -> Checked {
    let fixture = Fixture::interrupted()?;
    let before = head(&fixture.staging)?;

    let outcome = fixture.release(true, || Err("in use".into()))?;

    assert!(matches!(
        outcome,
        MoveRemoveOutcome::Kept {
            restore_note: None,
            ..
        }
    ));
    assert!(!fixture.staging.exists());
    assert_eq!(head(&fixture.original)?, before);
    assert_eq!(branch(&fixture.original)?, BRANCH);
    Ok(())
}

#[test]
fn a_worktree_an_interrupted_release_left_in_staging_goes_without_touching_the_recreated_one()
-> Checked {
    let fixture = Fixture::interrupted()?;
    fixture.recreate()?;
    let continued = commit(&fixture.original, "continued")?;

    let outcome = fixture.release(true, || Ok(()))?;

    assert_eq!(outcome, MoveRemoveOutcome::Removed);
    assert!(!fixture.staging.exists());
    assert_eq!(head(&fixture.original)?, continued);
    assert_eq!(branch(&fixture.original)?, BRANCH);
    Ok(())
}

#[test]
fn a_worktree_that_must_stay_beside_a_recreated_one_leaves_it_alone() -> Checked {
    let fixture = Fixture::new()?;

    let outcome = fixture.release(false, || {
        fixture.recreate()?;
        Err("in use".into())
    })?;

    assert!(matches!(
        outcome,
        MoveRemoveOutcome::Kept {
            restore_note: Some(_),
            ..
        }
    ));
    assert!(fixture.staging.is_dir());
    assert!(!fixture.original.join(".staged").exists());
    assert_eq!(branch(&fixture.original)?, BRANCH);
    assert_eq!(head(&fixture.staging)?, head(&fixture.original)?);
    Ok(())
}

#[test]
fn a_worktree_whose_path_is_taken_waits_in_staging_with_its_branch_free() -> Checked {
    let fixture = Fixture::new()?;

    let outcome = fixture.release(false, || {
        fsx::create_dir_all(&fixture.original)?;
        Err("in use".into())
    })?;

    assert!(matches!(
        outcome,
        MoveRemoveOutcome::Kept {
            restore_note: Some(_),
            ..
        }
    ));
    assert!(fixture.staging.is_dir());
    assert_eq!(branch(&fixture.staging)?, "");
    Ok(())
}

#[test]
fn a_commit_made_while_the_worktree_is_aside_is_not_deleted_with_it() -> Checked {
    let fixture = Fixture::new()?;

    let outcome = fixture.release(false, || {
        commit(&fixture.staging, "made in the folder")?;
        Ok(())
    })?;

    assert!(matches!(outcome, MoveRemoveOutcome::Kept { .. }));
    let made = git(&fixture.staging, ["log", "-1", "--format=%s"])?;
    assert_eq!(made, "made in the folder");
    Ok(())
}
