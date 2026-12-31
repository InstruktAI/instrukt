//! Focused pre-push hook interactions with Git, shell and filesystem.
use super::{file_mode, git_returns, hook_path, machine, project, write_hook};
use crate::common::TestEnv;
use std::path::{Path, PathBuf};

#[test]
fn disabling_todos_removes_only_the_installed_pre_push_section() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = "#!/bin/sh\necho developer-hook\n";
    write_hook(&pre_push, own_hook, 0o755);
    repo.write(
        "instrukt.yaml",
        &format!("{}modules:\n  todos: true\n", repo.read("instrukt.yaml")),
    );
    repo.commit("switch todos on");

    let installed = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!("install-with-blueprint", env.normalized_stdout(&installed));

    let todos_on = repo.read("instrukt.yaml");
    repo.write(
        "instrukt.yaml",
        &todos_on.replace("todos: true", "todos: false"),
    );
    let reinstalled = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "reinstall-with-blueprint-off",
        env.normalized_stdout(&reinstalled)
    );
    assert_eq!(std::fs::read(&pre_push).unwrap(), own_hook.as_bytes());
    assert_eq!(file_mode(&pre_push), 0o755);
}

/// The names in the test machine's temporary directory.
fn temporary_files(env: &TestEnv) -> Vec<PathBuf> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(env.path("tmp"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    names
}

#[test]
fn a_pre_push_section_after_instrukts_reads_the_full_ref_list() {
    let mut env = machine();
    env.set_env("TMPDIR", &env.path("tmp").display().to_string());
    let without = env.bare_remote("without-instrukt");
    let with = env.bare_remote("with-instrukt");
    let repo = project(&env, "demo");
    for remote in [&without, &with] {
        let name = remote.file_stem().unwrap();
        repo.git([
            std::ffi::OsStr::new("remote"),
            std::ffi::OsStr::new("add"),
            name,
            remote.as_os_str(),
        ]);
    }
    repo.write(
        "instrukt.yaml",
        &format!("{}modules:\n  todos: true\n", repo.read("instrukt.yaml")),
    );
    repo.commit("switch todos on");
    let captured = env.path("captured");
    std::fs::create_dir_all(&captured).unwrap();
    // The developer's own section: keeps the ref list git sent, per remote.
    let own_section = format!("cat > \"{}/$1\"\n", captured.display());
    let pre_push = hook_path(&repo, "pre-push");

    write_hook(&pre_push, &format!("#!/bin/sh\n{own_section}"), 0o755);
    repo.git(["push", "--quiet", "without-instrukt", "main"]);

    std::fs::remove_file(&pre_push).unwrap();
    env.run(repo.path(), ["hooks", "install"]).success();
    let with_section = std::fs::read_to_string(&pre_push).unwrap();
    insta::assert_snapshot!("pre-push-section", with_section);
    write_hook(&pre_push, &format!("{with_section}{own_section}"), 0o755);

    let temporary_before = temporary_files(&env);
    repo.git(["push", "--quiet", "with-instrukt", "main"]);

    let sent = std::fs::read(captured.join("without-instrukt")).unwrap();
    assert!(!sent.is_empty(), "git sent a ref list");
    assert_eq!(
        std::fs::read(captured.join("with-instrukt")).unwrap(),
        sent,
        "the section after instrukt's read the same full ref list"
    );
    assert_eq!(
        env.git(&with, ["rev-parse", "main"]),
        repo.head(),
        "the push completed"
    );
    assert_eq!(
        temporary_files(&env),
        temporary_before,
        "no temporary file stays behind"
    );
}

/// A step of the pre-push section made to fail from outside: a program on
/// `PATH` standing in for the one the step runs, or the temporary directory
/// the section is given.
enum Failure {
    /// `rm` cannot remove the temporary file.
    Removal,
    /// The temporary directory does not exist, so no file can be made.
    TemporaryFile,
    /// `cat` cannot copy the ref list.
    Copy,
    /// The temporary file is gone by the time stdin is restored from it.
    FileGone,
}

/// Pushes through a pre-push hook that runs under `set -eu`, holds
/// instrukt's section, and after it a developer section recording that it
/// ran, with `failure` arranged; asserts git's push result is that of a
/// push without failure and that the following section ran.
fn push_with_failing_step(failure: &Failure) {
    let mut env = machine();
    env.set_env("TMPDIR", &env.path("tmp").display().to_string());
    let fakes = env.path("fake-bin");
    std::fs::create_dir_all(&fakes).unwrap();
    let fake = |name: &str, script: &str| write_hook(&fakes.join(name), script, 0o755);
    match failure {
        // The file it leaves goes with the fixture, not into the host's.
        Failure::Removal => fake("rm", "#!/bin/sh\nexit 1\n"),
        Failure::Copy => fake("cat", "#!/bin/sh\nexit 1\n"),
        // Remove exactly the file this push's section made, as the real
        // `mktemp` named it inside the test's temporary directory.
        Failure::FileGone => {
            let mktemp = std::env::split_paths(env.injected("PATH").unwrap())
                .map(|dir| dir.join("mktemp"))
                .find(|candidate| candidate.is_file())
                .unwrap();
            // Both keep the name of that file beside themselves. A program's
            // text stays the same in every test this way: macOS assesses one
            // it has not seen before running it.
            fake(
                "mktemp",
                &format!(
                    "#!/bin/sh\nmade=\"$('{}' \"$@\")\" || exit 1\n\
                     printf '%s\\n' \"$made\" > \"${{0%/*}}/made\"\nprintf '%s\\n' \"$made\"\n",
                    mktemp.display()
                ),
            );
            fake(
                "cat",
                "#!/bin/sh\nread -r made < \"${0%/*}/made\"\n/bin/rm \"$made\"\n",
            );
        }
        Failure::TemporaryFile => {
            env.set_env("TMPDIR", &env.path("no-such-dir").display().to_string());
        }
    }
    let bin = Path::new(env!("CARGO_BIN_EXE_instrukt")).parent().unwrap();
    let path = format!(
        "{}:{}:{}",
        fakes.display(),
        bin.display(),
        env.injected("PATH").unwrap()
    );
    env.set_env("PATH", &path);

    let remote = env.bare_remote("origin");
    let repo = project(&env, "demo");
    repo.git([
        std::ffi::OsStr::new("remote"),
        std::ffi::OsStr::new("add"),
        std::ffi::OsStr::new("origin"),
        remote.as_os_str(),
    ]);
    repo.write(
        "instrukt.yaml",
        &format!("{}modules:\n  todos: true\n", repo.read("instrukt.yaml")),
    );
    repo.commit("switch todos on");
    let pre_push = hook_path(&repo, "pre-push");
    write_hook(&pre_push, "#!/bin/sh\nset -eu\n", 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    let ran = env.path("following-section-ran");
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    write_hook(
        &pre_push,
        &format!("{installed}echo ran > \"{}\"\n", ran.display()),
        0o755,
    );

    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "main"]),
        repo.head(),
        "the push landed"
    );
    assert!(ran.exists(), "the section after instrukt's ran");
}

#[test]
fn a_temporary_file_that_cannot_be_removed_leaves_the_push_and_later_sections_alone() {
    push_with_failing_step(&Failure::Removal);
}

#[test]
fn a_temporary_file_that_cannot_be_made_leaves_the_push_and_later_sections_alone() {
    push_with_failing_step(&Failure::TemporaryFile);
}

#[test]
fn a_failed_copy_of_the_ref_list_leaves_the_push_and_later_sections_alone() {
    push_with_failing_step(&Failure::Copy);
}

#[test]
fn a_temporary_file_gone_before_stdin_is_restored_leaves_the_push_and_later_sections_alone() {
    push_with_failing_step(&Failure::FileGone);
}
