//! `project/instrukt/spec/feature/repository/hook-sections`:
//! `instrukt hooks install|remove|status|run` — one marked section per hook
//! file beside whatever else is there, post-hooks that start publication
//! without blocking git, and the status a hook manager's user needs.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Repo, TestEnv};
use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::publication::{GENERATED_LINE, PublishedRecord};
use instrukt_core::repository::Hook;

/// A test machine whose `PATH` holds the built `instrukt`, as an installed
/// one would: hook sections and the docs filter call it by name.
fn machine() -> TestEnv {
    let mut env = TestEnv::new();
    let bin = Path::new(env!("CARGO_BIN_EXE_instrukt")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    env
}

/// A repository with a project layer (slug `demo`) and a first commit.
fn project(env: &TestEnv, name: &str) -> Repo {
    let repo = env.git_repo(name);
    env.run(repo.path(), ["config", "init"]).success();
    repo.commit("adopt instrukt configuration");
    repo
}

fn hook_path(repo: &Repo, hook: &str) -> PathBuf {
    repo.path().join(".git/hooks").join(hook)
}

fn file_mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn write_hook(path: &Path, text: &str, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The commit publication last recorded for `project`; `None` before the
/// first.
fn published(env: &TestEnv, project: &str) -> Option<String> {
    let home = Home::at_user_home(env.home().to_path_buf());
    PublishedRecord::load(&home, &ProjectSlug::parse(project).unwrap())
        .unwrap()
        .map(|record| record.commit.to_string())
}

/// Waits, within a bound, until publication has recorded `commit`.
fn wait_published(env: &TestEnv, project: &str, commit: &str) {
    crate::common::wait_until(
        &format!("publication of {commit}"),
        Duration::from_secs(60),
        || published(env, project).as_deref() == Some(commit),
    );
}

/// Holds the home's docs lock, under which every sync publishes, so a sync
/// a hook run started cannot complete until the guard is dropped.
fn block_publication(env: &TestEnv) -> LockGuard {
    LockGuard::acquire(
        &env.instrukt_home().join("locks/docs.lock"),
        Duration::from_secs(30),
    )
    .unwrap()
}

/// Runs `git <args>` in `repo`, failing the test unless git returns within
/// a bound: a hook that waited for a blocked publication would not.
fn git_returns(env: &TestEnv, repo: &Repo, args: &[&str]) {
    env.git_command(repo.path())
        .args(args)
        .timeout(Duration::from_secs(30))
        .assert()
        .success();
}

/// A hook file holding the developer's own lines and another tool's
/// marked section.
const OWN_POST_COMMIT: &str = "#!/bin/sh\n\
# >>> other-tool >>>\n\
other-tool run post-commit\n\
# <<< other-tool <<<\n\
echo ran >> \"$(git rev-parse --git-dir)/own-hook-ran\"\n";

/// A developer's post-commit hook that ends by replacing the shell with
/// another program, an assignment prefixing its `exec`.
const OWN_EXEC_POST_COMMIT: &str = "#!/bin/sh\n\
# >>> other-tool >>>\n\
other-tool run post-commit\n\
# <<< other-tool <<<\n\
HOOK_NAME=post-commit exec sh -c 'echo ran >> \"$(git rev-parse --git-dir)/own-hook-ran\"'\n";

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK1
#[test]
fn installing_keeps_the_developers_own_hook_and_a_commit_starts_publication() {
    let env = machine();
    let repo = project(&env, "demo");
    let post_commit = hook_path(&repo, "post-commit");
    write_hook(&post_commit, OWN_EXEC_POST_COMMIT, 0o755);

    let installed = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!("install-beside-own-hook", env.normalized_stdout(&installed));
    insta::assert_snapshot!(
        "own-hook-with-section",
        std::fs::read_to_string(&post_commit).unwrap()
    );

    let blocked = block_publication(&env);
    repo.write("notes.md", "a change\n");
    repo.git(["add", "notes.md"]);
    git_returns(
        &env,
        &repo,
        &["commit", "--quiet", "-m", "a change on main"],
    );
    let head = repo.head();
    assert!(
        repo.path().join(".git/own-hook-ran").exists(),
        "the developer's own hook ran"
    );
    assert_ne!(
        published(&env, "demo").as_deref(),
        Some(head.as_str()),
        "git returned while publication was still blocked"
    );

    drop(blocked);
    wait_published(&env, "demo", &head);
    env.finished_hook_run(repo.path(), Hook::PostCommit);
}

#[path = "hook-sections/pre_push.rs"]
mod pre_push;

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK2
#[test]
fn a_pull_by_merge_or_rebase_completes_and_starts_publication_of_the_new_main() {
    let env = machine();
    let remote = env.bare_remote("origin");
    let upstream = env.clone_repo(&remote, "demo");
    env.run(upstream.path(), ["config", "init"]).success();
    upstream.commit("adopt instrukt configuration");
    upstream.git(["push", "--quiet", "origin", "main"]);

    let developer = env.clone_repo(&remote, "developer");
    env.run(developer.path(), ["hooks", "install"]).success();

    upstream.write("a.md", "first upstream change\n");
    upstream.commit("upstream change by merge");
    upstream.git(["push", "--quiet", "origin", "main"]);
    let blocked = block_publication(&env);
    git_returns(&env, &developer, &["pull", "--quiet", "--no-rebase"]);
    let merged = developer.head();
    assert_eq!(merged, upstream.head(), "the pull completed");
    assert_ne!(
        published(&env, "demo").as_deref(),
        Some(merged.as_str()),
        "the pull returned while publication was still blocked"
    );
    drop(blocked);
    wait_published(&env, "demo", &merged);
    env.finished_hook_run(developer.path(), Hook::PostMerge);

    developer.write("local.md", "a local commit\n");
    developer.commit("local work");
    wait_published(&env, "demo", &developer.head());
    env.finished_hook_run(developer.path(), Hook::PostCommit);
    upstream.write("b.md", "second upstream change\n");
    upstream.commit("upstream change by rebase");
    upstream.git(["push", "--quiet", "origin", "main"]);
    let blocked = block_publication(&env);
    git_returns(&env, &developer, &["pull", "--quiet", "--rebase"]);
    let rebased = developer.head();
    assert_eq!(
        developer.git(["rev-parse", "HEAD~1"]),
        upstream.head(),
        "the rebase put the local commit on the new main"
    );
    assert_ne!(
        published(&env, "demo").as_deref(),
        Some(rebased.as_str()),
        "the pull returned while publication was still blocked"
    );
    drop(blocked);
    wait_published(&env, "demo", &rebased);
    env.finished_hook_run(developer.path(), Hook::PostRewrite);
    // The rebase's detached checkout never publishes unintegrated state. Its
    // separately recorded outcome has no sync.
    let checkout = env.finished_hook_run(developer.path(), Hook::PostCheckout);
    assert_eq!(checkout.sync, None);
}

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK3
#[test]
fn status_names_the_hook_a_hook_manager_regenerated_and_the_line_to_restore_it() {
    let env = machine();
    let repo = project(&env, "demo");
    repo.git(["config", "core.hooksPath", ".manager-hooks"]);
    let hooks_path = repo.git(["config", "core.hooksPath"]);

    let installed = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!("install-into-hooks-path", env.normalized_stdout(&installed));
    assert_eq!(
        repo.git(["config", "core.hooksPath"]),
        hooks_path,
        "core.hooksPath itself is never changed"
    );
    repo.write("notes.md", "a change\n");
    repo.commit("a change on main");
    env.finished_hook_run(repo.path(), Hook::PostCommit);

    write_hook(
        &repo.path().join(".manager-hooks/post-commit"),
        "#!/bin/sh\n# generated by the hook manager\nmanager run post-commit\n",
        0o755,
    );

    let status = env.run(repo.path(), ["hooks", "status"]).success();
    insta::assert_snapshot!("status-after-regeneration", env.normalized_stdout(&status));
}

/// A hook that replaces itself with another program on its last line.
const OWN_POST_MERGE: &str = "#!/bin/sh\n\
exec 1>&2\n\
echo merging\n\
exec other-tool post-merge \"$@\"\n";

/// A hook the developer keeps switched off.
const OWN_POST_CHECKOUT: &str = "#!/bin/sh\necho disabled";

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK4
#[test]
fn removing_leaves_every_byte_of_the_developers_hooks_as_it_was() {
    let env = machine();
    let repo = project(&env, "demo");
    let own = [
        ("post-commit", OWN_POST_COMMIT, 0o755),
        ("post-merge", OWN_POST_MERGE, 0o755),
        ("post-checkout", OWN_POST_CHECKOUT, 0o644),
    ];
    let mut before = Vec::new();
    for (hook, text, mode) in own {
        let path = hook_path(&repo, hook);
        write_hook(&path, text, mode);
        before.push((
            path.clone(),
            std::fs::read(&path).unwrap(),
            file_mode(&path),
        ));
    }

    let installed = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "install-beside-exec-and-disabled-hooks",
        env.normalized_stdout(&installed)
    );
    insta::assert_snapshot!(
        "section-before-exec",
        std::fs::read_to_string(hook_path(&repo, "post-merge")).unwrap()
    );
    let reinstalled = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "reinstall-is-idempotent",
        env.normalized_stdout(&reinstalled)
    );

    let removed = env.run(repo.path(), ["hooks", "remove"]).success();
    insta::assert_snapshot!("remove", env.normalized_stdout(&removed));

    for (path, bytes, mode) in before {
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{}", path.display());
        assert_eq!(
            file_mode(&path),
            mode,
            "{} keeps its permissions",
            path.display()
        );
    }
    let created = hook_path(&repo, "post-rewrite");
    assert!(created.exists(), "a hook file instrukt created remains");
    let status = env.run(repo.path(), ["hooks", "status"]).success();
    insta::assert_snapshot!("status-after-remove", env.normalized_stdout(&status));
}

/// `git status --porcelain`'s lines.
fn porcelain(repo: &Repo) -> Vec<String> {
    repo.git(["status", "--porcelain"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// `instrukt hooks status`, the test's directory shown as `[TMP]` and the
/// head commit as `[SHA]`.
fn hooks_status(env: &TestEnv, repo: &Repo) -> String {
    env.normalized_stdout(&env.run(repo.path(), ["hooks", "status"]).success())
        .replace(&repo.head(), "[SHA]")
}

/// Commits only `paths`, whatever else is staged, through the hooks, and
/// waits for the post-commit run's sync.
fn commit_paths(env: &TestEnv, repo: &Repo, message: &str, paths: &[&str]) {
    let mut args = vec!["commit", "--quiet", "-m", message, "--"];
    args.extend_from_slice(paths);
    repo.git(args);
    env.finished_hook_run(repo.path(), Hook::PostCommit);
}

/// A project policy with every required section, whose rule is `rule`.
fn policy(title: &str, rule: &str) -> String {
    format!(
        "---\ndescription: The {title} policy.\n---\n\n# {title} — Policy\n\n## Rules\n\n{rule}\n\n\
         ## Rationale\n\nBecause.\n\n## Scope\n\nAll work.\n\n## Enforcement\n\nReview.\n\n\
         ## Exceptions\n\nNone.\n"
    )
}

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK6
#[test]
fn a_commit_carries_the_agent_instructions_its_content_yields() {
    let env = machine();
    let repo = env.git_repo("demo");
    // The developer's own pre-commit hook leaves a mark each time it runs.
    write_hook(
        &hook_path(&repo, "pre-commit"),
        "#!/bin/sh\ntouch \"$(git rev-parse --git-dir)/own-pre-commit-ran\"\n",
        0o755,
    );
    let own_mark = repo.path().join(".git/own-pre-commit-ran");
    repo.write("other.txt", "first\n");
    repo.commit("the developer's first commit");
    std::fs::remove_file(&own_mark).unwrap();
    env.run(repo.path(), ["init"]).success();
    repo.write("docs/project/policy/house.md", &policy("House", "Be kind."))
        .write(
            "docs/project/index.yaml",
            "compression: off\nexpanded:\n  - project/demo/policy/house\n",
        );

    // 1. The first commit after init carries the rendering, new in the index.
    repo.commit("adopt instrukt");
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    let first = repo.git(["show", "HEAD:AGENTS.md"]);
    insta::assert_snapshot!("first-committed-rendering", first);
    assert!(own_mark.exists(), "the developer's own hook ran");
    assert_eq!(porcelain(&repo), Vec::<String>::new());

    // 2. A partial commit of a selected snippet renders what is staged, not
    // the unstaged edit beside it, and leaves the developer's staging as it
    // was. The unstaged edit would drop the house policy from the rendering.
    let house = "docs/project/policy/house.md";
    let edited_index = "expanded: []\n";
    repo.write("other.txt", "second\n")
        .write("docs/project/index.yaml", edited_index)
        .write(house, &policy("House", "Be kind, renamed."));
    repo.git(["add", "other.txt"]);
    commit_paths(&env, &repo, "rename", &[house]);
    insta::assert_snapshot!(
        "partial-commit-rendering",
        repo.git(["show", "HEAD:AGENTS.md"])
    );
    assert_eq!(
        porcelain(&repo),
        [" M docs/project/index.yaml", "M  other.txt"]
    );
    assert_eq!(repo.read("docs/project/index.yaml"), edited_index);
    assert!(own_mark.exists());

    // 2, variant: a blob the developer staged for AGENTS.md stays staged.
    repo.write("AGENTS.md", "# My staged notes\n");
    repo.git(["add", "AGENTS.md"]);
    let staged_blob = repo.git(["rev-parse", ":AGENTS.md"]);
    repo.write(house, &policy("House", "Be kind, again."));
    commit_paths(&env, &repo, "again", &[house]);
    assert_eq!(repo.git(["rev-parse", ":AGENTS.md"]), staged_blob);
    repo.git(["reset", "--quiet", "--", "AGENTS.md"]);

    // 2, variant: a layer deleted in the working tree, unstaged, still
    // renders the commit as the project it is in the index.
    std::fs::remove_file(repo.path().join("instrukt.yaml")).unwrap();
    repo.write(house, &policy("House", "Be kind, still."));
    commit_paths(&env, &repo, "still", &[house]);
    insta::assert_snapshot!(
        "rendering-from-the-index-layer",
        repo.git(["show", "HEAD:AGENTS.md"])
    );
    repo.git(["checkout", "--quiet", "--", "instrukt.yaml"]);
    env.finished_hook_run(repo.path(), Hook::PostCheckout);
    assert_eq!(
        porcelain(&repo),
        [" M docs/project/index.yaml", "M  other.txt"]
    );
    repo.git(["checkout", "--quiet", "--", "docs/project/index.yaml"]);
    env.finished_hook_run(repo.path(), Hook::PostCheckout);
    repo.commit("the developer's second commit");
    env.finished_hook_run(repo.path(), Hook::PostCommit);

    // 3. A configured value in a snippet the index expands is a finding: the
    // commit is made and the rendering stays as it was.
    let committed = repo.git(["show", "HEAD:AGENTS.md"]);
    let kept = repo.read(house);
    repo.write(house, &format!("{kept}\n<!-- @config: project -->\n"));
    let before = repo.head();
    repo.commit("a configured value");
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert_ne!(repo.head(), before, "the commit is made");
    assert_eq!(repo.git(["show", "HEAD:AGENTS.md"]), committed);
    insta::assert_snapshot!(
        "status-names-the-configured-value",
        hooks_status(&env, &repo)
    );
    repo.write(house, &kept);
    repo.commit("no configured value");
    env.finished_hook_run(repo.path(), Hook::PostCommit);

    // 4. A reference left for an agent program is a finding: the commit is
    // made, the rendering stays as it was, and both status and the check
    // name it.
    let committed = repo.git(["show", "HEAD:AGENTS.md"]);
    repo.write("notes/house.md", "The house notes.\n").write(
        house,
        &format!("{kept}\nRead it (@notes/house.md) first.\n"),
    );
    repo.commit("a reference");
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert_eq!(repo.git(["show", "HEAD:AGENTS.md"]), committed);
    insta::assert_snapshot!("status-names-the-reference", hooks_status(&env, &repo));
    let check = env
        .run(repo.path(), ["docs", "render", "--check"])
        .failure();
    insta::assert_snapshot!("check-names-the-reference", env.normalized_stdout(&check));
    repo.write(house, &kept);
    repo.commit("no reference");
    env.finished_hook_run(repo.path(), Hook::PostCommit);

    // 5. An override beside the root rendering is named, and left as it is.
    let override_text = format!("{GENERATED_LINE}\n# An old rendering\n");
    repo.write("AGENTS.override.md", &override_text);
    repo.git([
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "beside an override",
    ]);
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert_eq!(repo.read("AGENTS.override.md"), override_text);
    insta::assert_snapshot!("status-names-the-override", hooks_status(&env, &repo));
    let check = env
        .run(repo.path(), ["docs", "render", "--check"])
        .failure();
    insta::assert_snapshot!("check-names-the-override", env.normalized_stdout(&check));
    std::fs::remove_file(repo.path().join("AGENTS.override.md")).unwrap();

    // Status names the repository its hook runs belong to.
    repo.write("other.txt", "third\n");
    repo.commit("third");
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    insta::assert_snapshot!("status-names-the-repository", hooks_status(&env, &repo));
    // Each run the hooks recorded names the repository it belongs to.
    let repository =
        PathBuf::from(repo.git(["rev-parse", "--path-format=absolute", "--git-common-dir"]))
            .canonicalize()
            .unwrap();
    for hook in [Hook::PreCommit, Hook::PostCommit, Hook::PostCheckout] {
        assert_eq!(
            env.finished_hook_run(repo.path(), hook).repository,
            repository,
            "{hook}"
        );
    }

    // A root document that cannot be read: the commit is made, and status
    // shows the finding.
    let before = repo.head();
    repo.write("instrukt.yaml", "[: no\n");
    repo.commit("an unreadable root");
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert_ne!(repo.head(), before, "the commit is made");
    insta::assert_snapshot!(
        "status-names-the-unreadable-root",
        hooks_status(&env, &repo)
    );
}

/// A legacy shell hook containing a conditional failure guard, a heredoc
/// mentioning `exit 0`, and an unconditional top-level `exit 0`.
const OWN_EARLY_EXIT_PRE_PUSH: &str = "#!/bin/sh\n\
if [ -f \"$(git rev-parse --git-dir)/block-push\" ]; then\n\
  echo blocked >> \"$(git rev-parse --git-dir)/guard-ran\"\n\
  exit 1\n\
fi\n\
cat <<'EOF' >/dev/null\n\
exit 0\n\
EOF\n\
echo passed >> \"$(git rev-parse --git-dir)/guard-ran\"\n\
exit 0\n";

/// A legacy post-commit hook with a conditional guard and an unconditional
/// top-level `exit 0`.
const OWN_EARLY_EXIT_POST_COMMIT: &str = "#!/bin/sh\n\
[ ! -f \"$(git rev-parse --git-dir)/skip-commit-hook\" ] || exit 0\n\
echo ran >> \"$(git rev-parse --git-dir)/own-early-exit-ran\"\n\
exit 0\n";

// spec: project/instrukt/spec/feature/repository/hook-sections UC-HK8
#[test]
fn early_exit_hooks_place_section_before_unconditional_exit_and_surface_shadowed_sections() {
    let env = machine();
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

    let post_commit = hook_path(&repo, "post-commit");
    let pre_push = hook_path(&repo, "pre-push");
    write_hook(&post_commit, OWN_EARLY_EXIT_POST_COMMIT, 0o755);
    write_hook(&pre_push, OWN_EARLY_EXIT_PRE_PUSH, 0o755);

    let installed = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "install-before-early-exit",
        env.normalized_stdout(&installed)
    );
    let post_commit_installed = std::fs::read_to_string(&post_commit).unwrap();
    let pre_push_installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        post_commit_installed.find("own-early-exit-ran").unwrap()
            < post_commit_installed.find("# >>> instrukt >>>").unwrap(),
        "conditional guard stays before instrukt's section:\n{post_commit_installed}"
    );
    assert!(
        post_commit_installed.find("# <<< instrukt <<<").unwrap()
            < post_commit_installed.rfind("exit 0").unwrap(),
        "instrukt's section stays before unconditional exit:\n{post_commit_installed}"
    );
    assert!(
        pre_push_installed.find("passed >>").unwrap()
            < pre_push_installed.find("# >>> instrukt >>>").unwrap(),
        "conditional failure guard and heredoc stay before instrukt's section:\n{pre_push_installed}"
    );
    assert!(
        pre_push_installed.find("# <<< instrukt <<<").unwrap()
            < pre_push_installed.rfind("exit 0").unwrap(),
        "instrukt's pre-push section stays before unconditional exit:\n{pre_push_installed}"
    );

    // The developer's conditional failure guard still aborts a blocked push
    // before instrukt's section runs.
    let block_file = repo.path().join(".git/block-push");
    std::fs::write(&block_file, "stop\n").unwrap();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".git/guard-ran")).unwrap(),
        "blocked\n"
    );
    std::fs::remove_file(&block_file).unwrap();

    // When the guard allows it, both the guard and instrukt's section run
    // before the unconditional `exit 0`.
    repo.write("notes.md", "early exit check\n");
    repo.commit("trigger early-exit post-commit");
    let head = repo.head();
    wait_published(&env, "demo", &head);
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert!(
        repo.path().join(".git/own-early-exit-ran").exists(),
        "the developer's post-commit hook ran"
    );
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);
    assert!(
        std::fs::read_to_string(repo.path().join(".git/guard-ran"))
            .unwrap()
            .contains("passed\n")
    );

    // Removing instrukt's hooks restores the developer's hook files byte for byte.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(
        std::fs::read_to_string(&post_commit).unwrap(),
        OWN_EARLY_EXIT_POST_COMMIT
    );
    assert_eq!(
        std::fs::read_to_string(&pre_push).unwrap(),
        OWN_EARLY_EXIT_PRE_PUSH
    );

    // Shadowed existing sections (placed after unconditional `exit` or `exec`)
    // are reported as shadowed by `hooks status` and relocated by `hooks install`.
    let shadowed_post_commit = format!(
        "{OWN_EARLY_EXIT_POST_COMMIT}# >>> instrukt >>>\ninstrukt_rc=$?\ninstrukt hooks run post-commit \"$@\" || true\n(exit \"$instrukt_rc\") && true\n# <<< instrukt <<<\n"
    );
    let post_merge = hook_path(&repo, "post-merge");
    let own_post_merge_exec = "#!/bin/sh\nexec other-tool post-merge \"$@\"\n";
    let shadowed_post_merge = format!(
        "{own_post_merge_exec}# >>> instrukt >>>\ninstrukt_rc=$?\ninstrukt hooks run post-merge \"$@\" || true\n(exit \"$instrukt_rc\") && true\n# <<< instrukt <<<\n"
    );
    write_hook(&post_commit, &shadowed_post_commit, 0o755);
    write_hook(&post_merge, &shadowed_post_merge, 0o755);

    let shadowed_status = hooks_status(&env, &repo);
    insta::assert_snapshot!("status-shadowed-sections", shadowed_status);

    let status_output = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_output.get_output().stdout).unwrap();
    let hooks_json = status_json["repository"]["hooks"].as_array().unwrap();
    for name in ["post-commit", "post-merge"] {
        let entry = hooks_json.iter().find(|item| item["hook"] == name).unwrap();
        assert_eq!(entry["current"], serde_json::Value::Bool(false), "{name}");
    }

    let relocated = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "install-relocates-shadowed-sections",
        env.normalized_stdout(&relocated)
    );
    let post_commit_relocated = std::fs::read_to_string(&post_commit).unwrap();
    let post_merge_relocated = std::fs::read_to_string(&post_merge).unwrap();
    insta::assert_snapshot!(
        "status-after-relocating-shadowed-sections",
        hooks_status(&env, &repo)
    );

    // Reinstalling after relocation is idempotent, and removing still restores
    // the exact pre-install hook bytes.
    let reinstalled = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "reinstall-after-relocating-shadowed-sections",
        env.normalized_stdout(&reinstalled)
    );
    assert_eq!(
        std::fs::read_to_string(&post_commit).unwrap(),
        post_commit_relocated
    );
    assert_eq!(
        std::fs::read_to_string(&post_merge).unwrap(),
        post_merge_relocated
    );
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(
        std::fs::read_to_string(&post_commit).unwrap(),
        OWN_EARLY_EXIT_POST_COMMIT
    );
    assert_eq!(
        std::fs::read_to_string(&post_merge).unwrap(),
        own_post_merge_exec
    );
}

#[test]
fn pre_commit_style_exhaustive_if_places_section_before_if_and_runs_both_hooks() {
    let env = machine();
    let repo = project(&env, "demo");
    let post_commit = hook_path(&repo, "post-commit");
    // Mirrors the `if / elif / else` structure generated by the `pre-commit`
    // hook manager where every branch ends with `exec` or `exit`.
    let pre_commit_style = "#!/usr/bin/env bash\n\
        MARKER=\"$(git rev-parse --git-dir)/pre-commit-style-ran\"\n\
        if [ -x /nonexistent/venv/python ]; then\n\
            exec /nonexistent/venv/python -mpre_commit \"$@\"\n\
        elif command -v sh > /dev/null; then\n\
            exec sh -c \"echo ran > \\\"$MARKER\\\"\"\n\
        else\n\
            echo 'tool not found' 1>&2\n\
            exit 1\n\
        fi\n";
    write_hook(&post_commit, pre_commit_style, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&post_commit).unwrap();
    assert!(
        installed.find("# >>> instrukt >>>").unwrap() < installed.find("if [ -x").unwrap(),
        "section must be placed at top level before `if`:\n{installed}"
    );

    repo.write("notes.md", "exhaustive if\n");
    repo.commit("commit through exhaustive if hook");
    let head = repo.head();
    wait_published(&env, "demo", &head);
    env.finished_hook_run(repo.path(), Hook::PostCommit);
    assert!(
        repo.path().join(".git/pre-commit-style-ran").exists(),
        "the hook's own elif exec branch still ran"
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(
        std::fs::read_to_string(&post_commit).unwrap(),
        pre_commit_style
    );

    // A legacy section previously placed inside the `if` branch is reported as
    // misplaced (not unparseable) by `hooks status` and relocated to top level
    // by `hooks install`.
    let misplaced = pre_commit_style.replacen(
        "exec /nonexistent/venv/python",
        "# >>> instrukt >>>\ninstrukt hooks run post-commit \"$@\" || true\n# <<< instrukt <<<\nexec /nonexistent/venv/python",
        1,
    );
    assert_ne!(misplaced, pre_commit_style);
    write_hook(&post_commit, &misplaced, 0o755);
    insta::assert_snapshot!("status-misplaced-section", hooks_status(&env, &repo));
    env.run(repo.path(), ["hooks", "install"]).success();
    let relocated = std::fs::read_to_string(&post_commit).unwrap();
    assert!(
        relocated.find("# >>> instrukt >>>").unwrap() < relocated.find("if [ -x").unwrap(),
        "misplaced section relocated before `if`:\n{relocated}"
    );
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(
        std::fs::read_to_string(&post_commit).unwrap(),
        pre_commit_style
    );
}

#[test]
fn pre_commit_exit_status_guard_still_refuses_after_install_and_relocation() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-commit\" ]; }\n",
        "check\n",
        "exit $?\n",
    );
    write_hook(&pre_commit, own_hook, 0o755);
    let fail_flag = repo.path().join(".git/fail-commit");

    // Baseline: guard refuses before install.
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("blocked.txt", "before install\n");
    repo.git(["add", "blocked.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail before install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // After fresh install (section placed before `exit $?`), guard still refuses.
    env.run(repo.path(), ["hooks", "install"]).success();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // When the check passes, commit succeeds and instrukt's pre-commit section runs.
    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["commit", "-m", "passes after install"]);
    assert_ne!(repo.head(), head_before);
    env.finished_hook_run(repo.path(), Hook::PreCommit);

    // Remove restores exact bytes.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);

    // Relocating an existing shadowed section placed after `exit $?` also preserves refusal.
    let shadowed = format!(
        "{own_hook}# >>> instrukt >>>\ninstrukt hooks run pre-commit \"$@\" || true\n# <<< instrukt <<<\n"
    );
    write_hook(&pre_commit, &shadowed, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("blocked.txt", "after relocation\n");
    repo.git(["add", "blocked.txt"]);
    let head_after_pass = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after relocation"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_after_pass);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

fn assert_pre_push_guard_preserved(ending: &str) {
    let env = machine();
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
    repo.commit("enable todos for pre-push guard check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let pre_push = hook_path(&repo, "pre-push");
    let hook_script = format!(
        "#!/bin/sh\ncheck() {{ [ ! -f \"$(git rev-parse --git-dir)/fail-push\" ]; }}\ncheck\n{ending}"
    );
    write_hook(&pre_push, &hook_script, 0o755);
    let fail_flag = repo.path().join(".git/fail-push");

    repo.write("push-check.txt", "guard check\n");
    repo.commit("commit guarded by pre-push");
    let remote_before = env.git(&remote, ["rev-parse", "refs/heads/main"]);

    // Baseline: guard refuses before install.
    std::fs::write(&fail_flag, "block\n").unwrap();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();

    // After install, guard must still refuse and leave the remote untouched.
    env.run(repo.path(), ["hooks", "install"]).success();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        remote_before,
        "blocked push must not update remote"
    );

    // Passing check pushes cleanly.
    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        repo.head()
    );

    // Remove restores exact pre-install bytes.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), hook_script);
}

#[test]
fn pre_push_exit_dollar_question_guard_still_refuses_after_install() {
    assert_pre_push_guard_preserved("exit $?\n");
}

#[test]
fn pre_push_bare_exit_guard_still_refuses_after_install() {
    assert_pre_push_guard_preserved("exit\n");
}

#[test]
fn pre_push_if_dollar_question_guard_still_refuses_after_install() {
    assert_pre_push_guard_preserved("if [ $? -ne 0 ]; then exit 1; else exit 0; fi\n");
}

#[test]
fn pre_push_case_dollar_question_guard_still_refuses_after_install() {
    assert_pre_push_guard_preserved("case $? in 0) exit 0 ;; *) exit 1 ;; esac\n");
}

#[test]
fn pre_push_implicit_last_command_guard_still_refuses_after_install() {
    assert_pre_push_guard_preserved("");
}

#[test]
fn set_eu_hook_continues_past_section_with_exact_non_zero_exit_status() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "set -eu\n",
        "check() { return 2; }\n",
        "check && true\n",
        "case $? in\n",
        "  2)\n",
        "    printf 'after-section-rc-2\\n' > \"$(git rev-parse --git-dir)/set-eu-after\"\n",
        "    exit 2\n",
        "    ;;\n",
        "  *)\n",
        "    printf 'unexpected\\n' > \"$(git rev-parse --git-dir)/set-eu-after\"\n",
        "    exit 99\n",
        "    ;;\n",
        "esac\n",
    );
    write_hook(&pre_commit, own_hook, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("case $? in").unwrap(),
        "instrukt's section must sit before the exhaustive case:\n{installed}"
    );

    // Git runs the installed pre-commit hook under the harness environment.
    // The `2)` arm after instrukt's section writes `.git/set-eu-after` only
    // when `set -eu` does not abort inside the section and exact status 2
    // reaches `case $?`.
    repo.write("set-eu.txt", "blocked\n");
    repo.git(["add", "set-eu.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail under set -eu"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".git/set-eu-after")).unwrap(),
        "after-section-rc-2\n"
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

#[test]
fn pre_commit_bash_pipestatus_guard_still_refuses_after_install_and_relocation() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
        "exit \"${PIPESTATUS[0]}\"\n",
    );
    write_hook(&pre_commit, own_hook, 0o755);
    let fail_flag = repo.path().join(".git/fail-pipe");

    // Baseline: guard refuses before install.
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("pipe-blocked.txt", "before install\n");
    repo.git(["add", "pipe-blocked.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail before install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // After fresh install (section placed before the pipeline), guard still refuses.
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("check 2>&1 | tee").unwrap(),
        "section must sit before the pipeline feeding PIPESTATUS:\n{installed}"
    );
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // When the check passes, commit succeeds and instrukt's pre-commit section runs.
    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["commit", "-m", "passes after install"]);
    assert_ne!(repo.head(), head_before);
    env.finished_hook_run(repo.path(), Hook::PreCommit);

    // Remove restores exact pre-install bytes.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);

    // Relocating an existing shadowed section placed after `exit "${PIPESTATUS[0]}"`
    // also preserves refusal.
    let shadowed = format!(
        "{own_hook}# >>> instrukt >>>\ninstrukt hooks run pre-commit \"$@\" || true\n# <<< instrukt <<<\n"
    );
    write_hook(&pre_commit, &shadowed, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("pipe-blocked.txt", "after relocation\n");
    repo.git(["add", "pipe-blocked.txt"]);
    let head_after_pass = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after relocation"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_after_pass);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

#[test]
fn pre_push_bash_pipestatus_if_guard_still_refuses_after_install() {
    let env = machine();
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
    repo.commit("enable todos for pre-push pipestatus check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe-push\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/push-pipe.log\"\n",
        "if [ \"${PIPESTATUS[0]}\" -ne 0 ]; then\n",
        "  exit 1\n",
        "else\n",
        "  exit 0\n",
        "fi\n",
    );
    write_hook(&pre_push, own_hook, 0o755);
    let fail_flag = repo.path().join(".git/fail-pipe-push");

    repo.write("push-pipe.txt", "guarded push\n");
    repo.commit("commit guarded by pre-push pipestatus");
    let remote_before = env.git(&remote, ["rev-parse", "refs/heads/main"]);

    std::fs::write(&fail_flag, "block\n").unwrap();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("check 2>&1 | tee").unwrap(),
        "section must sit before the pipeline feeding PIPESTATUS:\n{installed}"
    );
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        remote_before,
        "blocked push must not update remote"
    );

    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        repo.head()
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

#[test]
fn syntax_error_after_section_reports_unparseable_and_blocks_current_status() {
    let env = machine();
    let repo = project(&env, "demo");
    env.run(repo.path(), ["hooks", "install"]).success();

    let pre_commit = hook_path(&repo, "pre-commit");
    let broken = format!(
        "{}if [ -f trailing-syntax-error ]; then\n  echo unclosed\n",
        std::fs::read_to_string(&pre_commit).unwrap()
    );
    write_hook(&pre_commit, &broken, 0o755);

    let status_output = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_output.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(false));

    insta::assert_snapshot!(
        "status-unparseable-after-section",
        hooks_status(&env, &repo)
    );

    // Re-running install leaves the unparseable file untouched.
    env.run(repo.path(), ["hooks", "install"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), broken);
}

fn assert_pre_commit_pipestatus_hook_preserved(own_hook: &str) {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    write_hook(&pre_commit, own_hook, 0o755);
    let fail_flag = repo.path().join(".git/fail-pipe");

    // Baseline: guard refuses before install.
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("pipe-form.txt", "before install\n");
    repo.git(["add", "pipe-form.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail before install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // Fresh install preserves refusal.
    env.run(repo.path(), ["hooks", "install"]).success();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after install"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // Passing check succeeds and instrukt's pre-commit section runs.
    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["commit", "-m", "passes after install"]);
    assert_ne!(repo.head(), head_before);
    env.finished_hook_run(repo.path(), Hook::PreCommit);

    // Remove restores exact pre-install bytes.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);

    // Relocating a shadowed section appended at the end also preserves refusal.
    let shadowed = format!(
        "{own_hook}# >>> instrukt >>>\ninstrukt hooks run pre-commit \"$@\" || true\n# <<< instrukt <<<\n"
    );
    write_hook(&pre_commit, &shadowed, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    std::fs::write(&fail_flag, "block\n").unwrap();
    repo.write("pipe-form.txt", "after relocation\n");
    repo.git(["add", "pipe-form.txt"]);
    let head_after_pass = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail after relocation"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_after_pass);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

fn assert_pre_push_pipestatus_hook_preserved(own_hook: &str) {
    let env = machine();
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
    repo.commit("enable todos for pre-push pipestatus form");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let pre_push = hook_path(&repo, "pre-push");
    write_hook(&pre_push, own_hook, 0o755);
    let fail_flag = repo.path().join(".git/fail-pipe");

    repo.write("push-pipe-form.txt", "before install\n");
    repo.commit("commit guarded by pre-push pipestatus form");
    let remote_before = env.git(&remote, ["rev-parse", "refs/heads/main"]);

    // Baseline: guard refuses before install.
    std::fs::write(&fail_flag, "block\n").unwrap();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();

    // Fresh install preserves refusal and leaves remote unchanged.
    env.run(repo.path(), ["hooks", "install"]).success();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        remote_before
    );

    // Passing check pushes cleanly.
    std::fs::remove_file(&fail_flag).unwrap();
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        repo.head()
    );

    // Remove restores exact pre-install bytes.
    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);

    // Relocating a shadowed section appended at the end also preserves refusal.
    let shadowed = format!(
        "{own_hook}# >>> instrukt >>>\ninstrukt hooks run pre-push \"$@\" || true\n# <<< instrukt <<<\n"
    );
    write_hook(&pre_push, &shadowed, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    repo.write("push-pipe-form.txt", "after relocation\n");
    repo.commit("second commit guarded after relocation");
    let remote_after_pass = env.git(&remote, ["rev-parse", "refs/heads/main"]);
    std::fs::write(&fail_flag, "block\n").unwrap();
    env.git_command(repo.path())
        .args(["push", "--quiet", "origin", "main"])
        .assert()
        .failure();
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]),
        remote_after_pass
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

const PIPESTATUS_FORM_A: &str = concat!(
    "#!/usr/bin/env bash\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "rc=${PIPESTATUS[0]}; exit $rc\n",
);

const PIPESTATUS_FORM_B: &str = concat!(
    "#!/usr/bin/env bash\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1; exit 0\n",
);

const PIPESTATUS_FORM_C: &str = concat!(
    "#!/usr/bin/env bash\n",
    "check1() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check1 2>&1 | tee \"$(git rev-parse --git-dir)/pipe1.log\"\n",
    "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1\n",
    "if true | true && [ \"${PIPESTATUS[0]}\" -eq 0 ]; then\n",
    "  exit 0\n",
    "else\n",
    "  exit 1\n",
    "fi\n",
);

const PIPESTATUS_FORM_D: &str = concat!(
    "#!/usr/bin/env bash\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "helper() { echo done; }\n",
    "exit \"${PIPESTATUS[0]}\"\n",
);

#[test]
fn pre_commit_same_line_pipestatus_assignment_and_exit_refuses_after_install_and_relocation() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_A);
}

#[test]
fn pre_push_same_line_pipestatus_assignment_and_exit_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_A);
}

#[test]
fn pre_commit_same_line_pipestatus_guard_and_exit_refuses_after_install_and_relocation() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_B);
}

#[test]
fn pre_push_same_line_pipestatus_guard_and_exit_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_B);
}

#[test]
fn pre_commit_pipestatus_guard_before_independent_if_pipeline_refuses_after_install_and_relocation()
{
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_C);
}

#[test]
fn pre_push_pipestatus_guard_before_independent_if_pipeline_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_C);
}

#[test]
fn pre_commit_function_definition_before_pipestatus_exit_refuses_after_install_and_relocation() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_D);
}

#[test]
fn pre_push_function_definition_before_pipestatus_exit_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_D);
}

#[test]
fn existing_section_splitting_pipestatus_is_reported_misplaced_and_relocated() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
        "exit \"${PIPESTATUS[0]}\"\n",
    );
    let splitting = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
        "# >>> instrukt >>>\n",
        "instrukt_rc=$?\n",
        "instrukt hooks run pre-commit \"$@\" || true\n",
        "(exit \"$instrukt_rc\") && true\n",
        "# <<< instrukt <<<\n",
        "exit \"${PIPESTATUS[0]}\"\n",
    );
    write_hook(&pre_commit, splitting, 0o755);

    let status_output = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_output.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(false));
    insta::assert_snapshot!("status-misplaced-pipe-status", hooks_status(&env, &repo));

    env.run(repo.path(), ["hooks", "install"]).success();
    let relocated = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        relocated.find("# <<< instrukt <<<").unwrap() < relocated.find("check()").unwrap(),
        "splitting section must relocate before the hook's first command:\n{relocated}"
    );
    std::fs::write(repo.path().join(".git/fail-pipe"), "block\n").unwrap();
    repo.write("splitting.txt", "blocked\n");
    repo.git(["add", "splitting.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args([
            "commit",
            "-m",
            "must fail after relocating splitting section",
        ])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

const PIPESTATUS_FORM_E: &str = concat!(
    "#!/usr/bin/env bash\n",
    "finish() { rc=${PIPESTATUS[0]}; rm -f \"$(git rev-parse --git-dir)/pipe.log\"; exit \"$rc\"; }\n",
    "trap finish EXIT\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "exit\n",
);

const PIPESTATUS_FORM_F: &str = concat!(
    "#!/usr/bin/env bash\n",
    "finish() { rc=${PIPESTATUS[0]}; rm -f \"$(git rev-parse --git-dir)/pipe.log\"; exit \"$rc\"; }\n",
    "trap finish EXIT\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
);

#[test]
fn pre_commit_exit_trap_function_pipestatus_with_exit_refuses_after_install_and_relocation() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_E);
}

#[test]
fn pre_push_exit_trap_function_pipestatus_with_exit_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_E);
}

#[test]
fn pre_commit_exit_trap_function_pipestatus_without_exit_refuses_after_install_and_relocation() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_FORM_F);
}

#[test]
fn pre_push_exit_trap_function_pipestatus_without_exit_refuses_after_install_and_relocation() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_FORM_F);
}

#[test]
fn existing_section_splitting_pipestatus_without_early_exit_is_misplaced_and_relocated() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
        "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1\n",
    );
    let splitting = concat!(
        "#!/usr/bin/env bash\n",
        "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
        "check 2>&1 | tee \"$(git rev-parse --git-dir)/pipe.log\"\n",
        "# >>> instrukt >>>\n",
        "instrukt_rc=$?\n",
        "instrukt hooks run pre-commit \"$@\" || true\n",
        "(exit \"$instrukt_rc\") && true\n",
        "# <<< instrukt <<<\n",
        "[ \"${PIPESTATUS[0]}\" -eq 0 ] || exit 1\n",
    );
    write_hook(&pre_commit, splitting, 0o755);

    insta::assert_snapshot!(
        "status-misplaced-pipe-status-no-exit",
        hooks_status(&env, &repo)
    );

    env.run(repo.path(), ["hooks", "install"]).success();
    let relocated = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        relocated.find("# <<< instrukt <<<").unwrap() < relocated.find("check()").unwrap(),
        "splitting section without early exit must relocate before hook commands:\n{relocated}"
    );

    let status_after = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_after.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(true));

    std::fs::write(repo.path().join(".git/fail-pipe"), "block\n").unwrap();
    repo.write("splitting-no-exit.txt", "blocked\n");
    repo.git(["add", "splitting-no-exit.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args([
            "commit",
            "-m",
            "must fail after relocating no-exit splitting",
        ])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

const PIPESTATUS_LEADING_REDIR_BASH: &str = concat!(
    "#!/usr/bin/env bash\n",
    "> \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee -a \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "exit \"${PIPESTATUS[0]}\"\n",
);

#[test]
fn pre_commit_leading_redirection_pipestatus_keeps_shebang_on_line_one() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_LEADING_REDIR_BASH);
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    write_hook(&pre_commit, PIPESTATUS_LEADING_REDIR_BASH, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.starts_with("#!/usr/bin/env bash\n# >>> instrukt >>>\n"),
        "shebang must remain on line 1:\n{installed}"
    );
}

#[test]
fn pre_push_leading_redirection_pipestatus_keeps_shebang_on_line_one() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_LEADING_REDIR_BASH);
}

#[test]
fn pre_commit_barrier_starting_with_redirection_keeps_shebang_on_line_one() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "[ ! -f \"$(git rev-parse --git-dir)/fail-guard\" ] || exit 1\n",
        "> \"$(git rev-parse --git-dir)/done.log\"; exit 0\n",
    );
    write_hook(&pre_commit, own_hook, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.starts_with("#!/usr/bin/env bash\n[ ! -f "),
        "shebang and guard must remain ahead of section:\n{installed}"
    );
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("> \"").unwrap(),
        "section must precede redirection-led exit line:\n{installed}"
    );

    std::fs::write(repo.path().join(".git/fail-guard"), "block\n").unwrap();
    repo.write("redir-barrier.txt", "blocked\n");
    repo.git(["add", "redir-barrier.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail before redirection barrier"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    std::fs::remove_file(repo.path().join(".git/fail-guard")).unwrap();
    git_returns(
        &env,
        &repo,
        &["commit", "-m", "passes with redirection barrier"],
    );
    assert_ne!(repo.head(), head_before);
    env.finished_hook_run(repo.path(), Hook::PreCommit);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

const PIPESTATUS_MULTILINE_REDIR_OR_EXIT: &str = concat!(
    "#!/usr/bin/env bash\n",
    "> \"$(git rev-parse --git-dir)/pipe.log\" ||\n",
    "  exit 1\n",
    "check() { [ ! -f \"$(git rev-parse --git-dir)/fail-pipe\" ]; }\n",
    "check 2>&1 | tee -a \"$(git rev-parse --git-dir)/pipe.log\"\n",
    "exit \"${PIPESTATUS[0]}\"\n",
);

#[test]
fn pre_commit_multiline_redirection_or_exit_pipestatus_is_not_split() {
    assert_pre_commit_pipestatus_hook_preserved(PIPESTATUS_MULTILINE_REDIR_OR_EXIT);
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    write_hook(&pre_commit, PIPESTATUS_MULTILINE_REDIR_OR_EXIT, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.starts_with("#!/usr/bin/env bash\n# >>> instrukt >>>\n"),
        "section must precede the two-line redirection-or-exit command:\n{installed}"
    );
    let status_out = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(true));
}

#[test]
fn pre_push_multiline_redirection_or_exit_pipestatus_is_not_split() {
    assert_pre_push_pipestatus_hook_preserved(PIPESTATUS_MULTILINE_REDIR_OR_EXIT);
}

#[test]
fn pre_commit_multiline_redirection_and_exec_is_not_split() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "cat <<'EOF' >/dev/null\n",
        "heredoc body\n",
        "EOF\n",
        "TARGET=\"$(cat \"$(git rev-parse --git-dir)/redir-target\")\"\n",
        "> \"$TARGET\" &&\n",
        "  exec sh -c 'exit 0'\n",
    );
    write_hook(&pre_commit, own_hook, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_commit).unwrap();
    assert!(
        installed.find("TARGET=").unwrap() < installed.find("# >>> instrukt >>>").unwrap(),
        "section must follow heredoc and TARGET assignment:\n{installed}"
    );
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("> \"$TARGET\"").unwrap(),
        "section must precede two-line redirection-and-exec command:\n{installed}"
    );

    let status_out = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(true));

    // Reinstalling is idempotent.
    env.run(repo.path(), ["hooks", "install"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), installed);

    // When the redirection target cannot be opened, `&&` must skip `exec sh -c 'exit 0'`
    // and refuse the commit (proving the two-line `&&` command was not split).
    let target_file = repo.path().join(".git/redir-target");
    let bad_target = repo.path().join(".git/no-such-dir/done.log");
    std::fs::write(&target_file, format!("{}\n", bad_target.display())).unwrap();
    repo.write("multiline-redir-exec.txt", "blocked\n");
    repo.git(["add", "multiline-redir-exec.txt"]);
    let head_before = repo.head();
    env.git_command(repo.path())
        .args(["commit", "-m", "must fail when redirection fails"])
        .assert()
        .failure();
    assert_eq!(repo.head(), head_before);

    // When the redirection succeeds, `exec sh -c 'exit 0'` allows the commit
    // and instrukt's section ran before it.
    let good_target = repo.path().join(".git/done.log");
    std::fs::write(&target_file, format!("{}\n", good_target.display())).unwrap();
    git_returns(
        &env,
        &repo,
        &["commit", "-m", "passes with multiline redir exec"],
    );
    assert_ne!(repo.head(), head_before);
    env.finished_hook_run(repo.path(), Hook::PreCommit);

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), own_hook);
}

#[test]
fn pre_push_noclobber_exhaustive_if_guard_receives_full_refs_and_refuses() {
    let env = machine();
    let remote = env.bare_remote("noclobber-if");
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
    repo.commit("enable todos for pre-push noclobber check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let guard_path = repo.path().join(".git/guard.sh");
    let seen_refs = repo.path().join(".git/guard-seen-refs.txt");
    write_hook(
        &guard_path,
        concat!(
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "refs=\"$(cat)\"\n",
            "printf '%s\\n' \"$refs\" > \"$(git rev-parse --git-dir)/guard-seen-refs.txt\"\n",
            "if printf '%s\\n' \"$refs\" | grep -q 'refs/heads/blocked'; then\n",
            "  exit 1\n",
            "fi\n",
            "exit 0\n",
        ),
        0o755,
    );

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/usr/bin/env bash\n",
        "set -euCo pipefail\n",
        "if \"$(git rev-parse --git-dir)/guard.sh\"; then\n",
        "  exit 0\n",
        "else\n",
        "  exit 1\n",
        "fi\n",
    );
    write_hook(&pre_push, own_hook, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        installed.contains("# >>> instrukt >>>"),
        "pre-push section must be installed:\n{installed}"
    );
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("if \"").unwrap(),
        "section must precede exhaustive if:\n{installed}"
    );

    repo.git(["checkout", "-b", "blocked"]);
    repo.write("blocked.txt", "do not push\n");
    repo.commit("commit on blocked branch");
    env.git_command(repo.path())
        .args(["push", "origin", "blocked"])
        .assert()
        .failure();
    let seen = std::fs::read_to_string(&seen_refs).unwrap();
    assert!(
        seen.contains("refs/heads/blocked"),
        "guard must receive full ref list under noclobber, got: {seen:?}"
    );
    assert!(
        env.git(&remote, ["branch", "--list", "blocked"])
            .trim()
            .is_empty(),
        "refused push must not create remote branch"
    );

    repo.git(["checkout", "main"]);
    repo.write("allowed.txt", "ok to push\n");
    repo.commit("commit on main");
    git_returns(&env, &repo, &["push", "origin", "main"]);
    let seen_main = std::fs::read_to_string(&seen_refs).unwrap();
    assert!(
        seen_main.contains("refs/heads/main"),
        "guard must receive main ref list under noclobber, got: {seen_main:?}"
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

#[test]
fn pre_push_sh_noclobber_exit_status_guard_receives_full_refs_and_refuses() {
    let env = machine();
    let remote = env.bare_remote("noclobber-sh");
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
    repo.commit("enable todos for pre-push sh noclobber check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let guard_path = repo.path().join(".git/guard.sh");
    let seen_refs = repo.path().join(".git/guard-seen-refs.txt");
    write_hook(
        &guard_path,
        concat!(
            "#!/bin/sh\n",
            "refs=\"$(cat)\"\n",
            "printf '%s\\n' \"$refs\" > \"$(git rev-parse --git-dir)/guard-seen-refs.txt\"\n",
            "printf '%s\\n' \"$refs\" | grep -q 'refs/heads/blocked' && exit 1\n",
            "exit 0\n",
        ),
        0o755,
    );

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "set -C\n",
        "\"$(git rev-parse --git-dir)/guard.sh\"\n",
        "exit $?\n",
    );
    write_hook(&pre_push, own_hook, 0o755);

    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        installed.contains("# >>> instrukt >>>"),
        "pre-push section must be installed:\n{installed}"
    );

    repo.git(["checkout", "-b", "blocked"]);
    repo.write("blocked.txt", "do not push\n");
    repo.commit("commit on blocked branch");
    env.git_command(repo.path())
        .args(["push", "origin", "blocked"])
        .assert()
        .failure();
    let seen = std::fs::read_to_string(&seen_refs).unwrap();
    assert!(
        seen.contains("refs/heads/blocked"),
        "guard must receive full ref list under sh set -C, got: {seen:?}"
    );

    repo.git(["checkout", "main"]);
    repo.write("allowed.txt", "ok to push\n");
    repo.commit("commit on main");
    git_returns(&env, &repo, &["push", "origin", "main"]);
    let seen_main = std::fs::read_to_string(&seen_refs).unwrap();
    assert!(
        seen_main.contains("refs/heads/main"),
        "guard must receive main ref list under sh set -C, got: {seen_main:?}"
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

const PTY_PUSH_DRIVER: &str = concat!(
    "import fcntl, os, pty, select, subprocess, sys, termios, time\n",
    "prompt = sys.argv[1].encode()\n",
    "answer = sys.argv[2].encode()\n",
    "git_bin = sys.argv[3]\n",
    "master, slave = pty.openpty()\n",
    "def attach_tty():\n",
    "    os.setsid()\n",
    "    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)\n",
    "proc = subprocess.Popen(\n",
    "    [git_bin, 'push', 'origin', 'main'],\n",
    "    stdin=slave, stdout=slave, stderr=slave,\n",
    "    preexec_fn=attach_tty,\n",
    "    close_fds=True,\n",
    ")\n",
    "os.close(slave)\n",
    "buf = b''\n",
    "sent = False\n",
    "deadline = time.monotonic() + 8.0\n",
    "while time.monotonic() < deadline:\n",
    "    if proc.poll() is not None:\n",
    "        break\n",
    "    r, _, _ = select.select([master], [], [], 0.1)\n",
    "    if r:\n",
    "        try:\n",
    "            chunk = os.read(master, 4096)\n",
    "        except OSError:\n",
    "            break\n",
    "        if not chunk:\n",
    "            break\n",
    "        buf += chunk\n",
    "        if not sent and prompt in buf:\n",
    "            os.write(master, answer)\n",
    "            sent = True\n",
    "os.close(master)\n",
    "try:\n",
    "    proc.wait(timeout=max(0.0, deadline - time.monotonic()))\n",
    "except subprocess.TimeoutExpired:\n",
    "    proc.kill()\n",
    "    proc.wait()\n",
    "    sys.stderr.write('timed out waiting for interactive pre-push\\n')\n",
    "    sys.exit(124)\n",
    "sys.exit(proc.returncode)\n",
);

#[test]
fn pre_push_terminal_exec_tty_prompt_completes_without_hanging() {
    let env = machine();
    let remote = env.bare_remote("tty-remote");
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
    repo.commit("enable todos for pre-push tty check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "exec < /dev/tty\n",
        "printf 'really? (y/n) '\n",
        "read ans\n",
        "[ \"$ans\" = y ] || exit 1\n",
        "exit 0\n",
    );
    write_hook(&pre_push, own_hook, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        installed.contains("# >>> instrukt >>>"),
        "pre-push section must be installed:\n{installed}"
    );

    repo.write("tty-1.txt", "first\n");
    repo.commit("tty push refused");
    let refuse = env
        .command(&common::tool_executable("python3"), repo.path())
        .args([
            "-c",
            PTY_PUSH_DRIVER,
            "really? (y/n)",
            "n\n",
            &common::tool_executable("git").display().to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        refuse.status.code(),
        Some(1),
        "answering n must refuse push promptly; stderr: {}",
        String::from_utf8_lossy(&refuse.stderr)
    );

    let allow = env
        .command(&common::tool_executable("python3"), repo.path())
        .args([
            "-c",
            PTY_PUSH_DRIVER,
            "really? (y/n)",
            "y\n",
            &common::tool_executable("git").display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        allow.status.success(),
        "answering y must complete push without hanging; status: {:?}, stderr: {}",
        allow.status.code(),
        String::from_utf8_lossy(&allow.stderr)
    );
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]).trim(),
        repo.head()
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

#[test]
fn pre_push_terminal_exec_tty_before_section_keeps_terminal_readable_after_section() {
    let env = machine();
    let remote = env.bare_remote("tty-after");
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
    repo.commit("enable todos for pre-push tty-after check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "exec < /dev/tty\n",
        "if [ -n \"${SKIP_PROMPT:-}\" ]; then\n",
        "  exec sh -c 'exit 0'\n",
        "fi\n",
        "printf 'confirm? (y/n) '\n",
        "read ans\n",
        "[ \"$ans\" = y ] || exit 1\n",
    );
    write_hook(&pre_push, own_hook, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed = std::fs::read_to_string(&pre_push).unwrap();
    assert!(
        installed.find("exec < /dev/tty").unwrap() < installed.find("# >>> instrukt >>>").unwrap(),
        "section must follow exec < /dev/tty:\n{installed}"
    );
    assert!(
        installed.find("# <<< instrukt <<<").unwrap() < installed.find("read ans").unwrap(),
        "section must precede read ans so later terminal reads are tested:\n{installed}"
    );

    repo.write("tty-after.txt", "second\n");
    repo.commit("tty push after section");
    let refuse = env
        .command(&common::tool_executable("python3"), repo.path())
        .args([
            "-c",
            PTY_PUSH_DRIVER,
            "confirm? (y/n)",
            "n\n",
            &common::tool_executable("git").display().to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        refuse.status.code(),
        Some(1),
        "answering n after section must refuse push promptly; stderr: {}",
        String::from_utf8_lossy(&refuse.stderr)
    );

    let allow = env
        .command(&common::tool_executable("python3"), repo.path())
        .args([
            "-c",
            PTY_PUSH_DRIVER,
            "confirm? (y/n)",
            "y\n",
            &common::tool_executable("git").display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        allow.status.success(),
        "answering y after section must complete push; status: {:?}, stderr: {}",
        allow.status.code(),
        String::from_utf8_lossy(&allow.stderr)
    );
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]).trim(),
        repo.head()
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

#[test]
fn section_as_sole_content_of_if_block_is_reported_misplaced_not_unparseable() {
    let env = machine();
    let repo = project(&env, "demo");
    let pre_commit = hook_path(&repo, "pre-commit");
    env.run(repo.path(), ["hooks", "install"]).success();
    let installed_section = std::fs::read_to_string(&pre_commit).unwrap();
    let section_only = installed_section
        .strip_prefix("#!/bin/sh\n")
        .expect("fresh hook starts with #!/bin/sh");
    let wrapped = format!("#!/bin/sh\nif [ -z \"${{CI:-}}\" ]; then\n{section_only}fi\n");
    write_hook(&pre_commit, &wrapped, 0o755);

    let syntax_check = env
        .command(&common::tool_executable("sh"), repo.path())
        .args(["-n", &pre_commit.display().to_string()])
        .output()
        .unwrap();
    assert!(
        syntax_check.status.success(),
        "wrapped hook must be valid POSIX shell: {}",
        String::from_utf8_lossy(&syntax_check.stderr)
    );

    insta::assert_snapshot!("status-misplaced-sole-block", hooks_status(&env, &repo));

    let status_json_out = env.run(repo.path(), ["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_json_out.get_output().stdout).unwrap();
    let pre_commit_json = status_json["repository"]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["hook"] == "pre-commit")
        .unwrap();
    assert_eq!(pre_commit_json["current"], serde_json::Value::Bool(false));

    let install_out = env.run(repo.path(), ["hooks", "install"]).success();
    insta::assert_snapshot!(
        "install-misplaced-sole-block",
        env.normalized_stdout(&install_out)
    );
    assert_eq!(
        std::fs::read_to_string(&pre_commit).unwrap(),
        wrapped,
        "install must leave the hook file byte-for-byte untouched"
    );

    repo.write("sole-block.txt", "ok\n");
    repo.git(["add", "sole-block.txt"]);
    git_returns(
        &env,
        &repo,
        &["commit", "-m", "commit with sole-block hook"],
    );
    env.finished_hook_run(repo.path(), Hook::PreCommit);
}

#[test]
fn pre_push_umask_0400_unreadable_temp_file_preserves_full_refs_for_guard() {
    let env = machine();
    let remote = env.bare_remote("umask-0400");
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
    repo.commit("enable todos for pre-push umask 0400 check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let guard_path = repo.path().join(".git/guard.sh");
    write_hook(
        &guard_path,
        concat!(
            "#!/bin/sh\n",
            "refs=\"$(cat)\"\n",
            "printf '%s\\n' \"$refs\" | grep -q 'refs/heads/blocked' && exit 1\n",
            "printf '%s\\n' \"$refs\" | grep -q 'refs/heads/main' && exit 0\n",
            "exit 2\n",
        ),
        0o755,
    );

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "umask 0400\n",
        "if \"$(git rev-parse --git-dir)/guard.sh\"; then\n",
        "  exit 0\n",
        "else\n",
        "  exit 1\n",
        "fi\n",
    );
    write_hook(&pre_push, own_hook, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();

    repo.git(["checkout", "-b", "blocked"]);
    repo.write("blocked.txt", "do not push\n");
    repo.commit("commit on blocked branch under umask 0400");
    env.git_command(repo.path())
        .args(["push", "origin", "blocked"])
        .assert()
        .failure();
    assert!(
        env.git(&remote, ["branch", "--list", "blocked"])
            .trim()
            .is_empty(),
        "refused push under umask 0400 must not create remote branch"
    );

    repo.git(["checkout", "main"]);
    repo.write("allowed.txt", "ok\n");
    repo.commit("commit on main under umask 0400");
    git_returns(&env, &repo, &["push", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]).trim(),
        repo.head()
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}

#[test]
fn pre_push_ulimit_f_zero_unwritable_temp_file_preserves_full_refs_for_guard() {
    let env = machine();
    let remote = env.bare_remote("ulimit-f-zero");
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
    repo.commit("enable todos for pre-push ulimit -f 0 check");
    git_returns(&env, &repo, &["push", "--quiet", "origin", "main"]);

    let guard_path = repo.path().join(".git/guard.sh");
    write_hook(
        &guard_path,
        concat!(
            "#!/bin/sh\n",
            "refs=\"$(cat)\"\n",
            "printf '%s\\n' \"$refs\" | grep -q 'refs/heads/blocked' && exit 1\n",
            "printf '%s\\n' \"$refs\" | grep -q 'refs/heads/main' && exit 0\n",
            "exit 2\n",
        ),
        0o755,
    );

    let pre_push = hook_path(&repo, "pre-push");
    let own_hook = concat!(
        "#!/bin/sh\n",
        "ulimit -f 0\n",
        "if \"$(git rev-parse --git-dir)/guard.sh\"; then\n",
        "  exit 0\n",
        "else\n",
        "  exit 1\n",
        "fi\n",
    );
    write_hook(&pre_push, own_hook, 0o755);
    env.run(repo.path(), ["hooks", "install"]).success();

    repo.git(["checkout", "-b", "blocked"]);
    repo.write("blocked.txt", "do not push\n");
    repo.commit("commit on blocked branch under ulimit -f 0");
    env.git_command(repo.path())
        .args(["push", "origin", "blocked"])
        .assert()
        .failure();
    assert!(
        env.git(&remote, ["branch", "--list", "blocked"])
            .trim()
            .is_empty(),
        "refused push under ulimit -f 0 must not create remote branch"
    );

    repo.git(["checkout", "main"]);
    repo.write("allowed.txt", "ok\n");
    repo.commit("commit on main under ulimit -f 0");
    git_returns(&env, &repo, &["push", "origin", "main"]);
    assert_eq!(
        env.git(&remote, ["rev-parse", "refs/heads/main"]).trim(),
        repo.head()
    );

    env.run(repo.path(), ["hooks", "remove"]).success();
    assert_eq!(std::fs::read_to_string(&pre_push).unwrap(), own_hook);
}
