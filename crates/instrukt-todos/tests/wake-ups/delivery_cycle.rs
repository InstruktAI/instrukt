//! What the runner's wake-up releases of a delivered todo
//! (`project/instrukt/spec/feature/workflow/delivery-cycle`): its pass over
//! the real work record, workflow and repository.

use crate::computer::{Computer, slug};
use instrukt_core::git::staging_path;
use instrukt_core::ids::CommitSha;
use instrukt_runner::interfaces::TodoKind;
use instrukt_runtime::SessionState;
use instrukt_test_support::repo;

#[test]
fn a_release_that_stopped_part_way_is_finished_from_its_staging_folder() {
    let computer = Computer::new("enabled: true");
    computer.create("add-depth", TodoKind::Change, None, &[]);
    computer.wake("2030-01-06T08:00:00Z");
    let [(session, _)] = &computer.runtime.started()[..] else {
        unreachable!("one conversation works on the todo");
    };
    let worktree = computer.runtime.worktree(session);
    computer.runtime.set(session, SessionState::InputReady);
    let root = &computer.project.root;
    repo::git(&worktree, ["commit", "-q", "--allow-empty", "-m", "built"]).unwrap();
    repo::git(&worktree, ["push", "-q", "origin", "add-depth/work"]).unwrap();
    repo::git(root, ["merge", "-q", "--ff-only", "add-depth/work"]).unwrap();
    repo::git(root, ["push", "-q", "origin", "main"]).unwrap();
    let built = repo::git(root, ["rev-parse", "HEAD"]).unwrap();
    let id = computer.record("add-depth").id;
    computer
        .work()
        .deliver(
            &computer.project,
            &slug("add-depth"),
            &CommitSha::parse(built.trim()).unwrap(),
        )
        .unwrap();
    // The runner moved the worktree aside, let go of its branch and stopped.
    let staging = staging_path(&worktree, ".instrukt-dr-", id.as_str()).unwrap();
    let (from, to) = (worktree.to_str().unwrap(), staging.to_str().unwrap());
    repo::git(root, ["worktree", "move", from, to]).unwrap();
    repo::git(&staging, ["checkout", "-q", "--detach"]).unwrap();

    computer.wake("2030-01-06T08:01:00Z");

    assert!(!staging.exists());
    let left = repo::git(root, ["branch", "--list", "--all", "*add-depth/work"]).unwrap();
    assert_eq!(left, "");
}
