//! Subprocess integration tests for local canonical `main` self-update
//! primitives: local Git ancestry, adopted-checkout eligibility, host tool
//! probing, and monitored command timeout reaping.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, Env, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::process::Limit;
use instrukt_core::repository;
use instrukt_runner::self_update::{
    Ancestry, CheckoutEligibility, HostToolsOutcome, MonitoredError, RELEASE_REPOSITORY,
    Sha1Commit, check_adopted_checkout, compare_local_commits, peel_tag_commit, probe_host_tools,
    resolve_unique_short_commit, run_monitored_command,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct AncestryFixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    sha_a: Sha1Commit,
    sha_b: Sha1Commit,
    sha_side: Sha1Commit,
    path_env: String,
}

impl AncestryFixture {
    fn new() -> TestResult<Self> {
        let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-ancestry-"))?;
        let repo = dir.path().join("repo");
        fsx::create_dir_all(&repo)?;
        git::run(&repo, ["init", "-q", "--initial-branch=main"])?;
        git::run(&repo, ["config", "user.name", "Test"])?;
        git::run(&repo, ["config", "user.email", "test@example.invalid"])?;
        git::run(&repo, ["config", "commit.gpgsign", "false"])?;

        fsx::write(repo.join("f"), b"1\n")?;
        git::run(&repo, ["add", "f"])?;
        git::run(&repo, ["commit", "-q", "-m", "a"])?;
        let sha_a = Sha1Commit::parse(git::run(&repo, ["rev-parse", "HEAD"])?.trim())?;
        git::run(&repo, ["tag", "-a", "v0.1.0", "-m", "release v0.1.0"])?;

        fsx::write(repo.join("f"), b"2\n")?;
        git::run(&repo, ["add", "f"])?;
        git::run(&repo, ["commit", "-q", "-m", "b"])?;
        let sha_b = Sha1Commit::parse(git::run(&repo, ["rev-parse", "HEAD"])?.trim())?;

        git::run(&repo, ["checkout", "-q", "-b", "side", sha_a.as_str()])?;
        fsx::write(repo.join("g"), b"side\n")?;
        git::run(&repo, ["add", "g"])?;
        git::run(&repo, ["commit", "-q", "-m", "side"])?;
        let sha_side = Sha1Commit::parse(git::run(&repo, ["rev-parse", "HEAD"])?.trim())?;

        let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
        Ok(Self {
            _dir: dir,
            repo,
            sha_a,
            sha_b,
            sha_side,
            path_env,
        })
    }
}

#[test]
fn compare_local_commits_reports_equal_for_same_commit() -> TestResult {
    let f = AncestryFixture::new()?;
    let rel = compare_local_commits(&f.repo, Path::new("git"), &f.path_env, &f.sha_a, &f.sha_a)?;
    assert_eq!(rel, Ancestry::Equal);
    Ok(())
}

#[test]
fn compare_local_commits_reports_candidate_newer_for_descendant() -> TestResult {
    let f = AncestryFixture::new()?;
    let rel = compare_local_commits(&f.repo, Path::new("git"), &f.path_env, &f.sha_a, &f.sha_b)?;
    assert_eq!(rel, Ancestry::CandidateNewer);
    Ok(())
}

#[test]
fn compare_local_commits_reports_candidate_older_for_ancestor() -> TestResult {
    let f = AncestryFixture::new()?;
    let rel = compare_local_commits(&f.repo, Path::new("git"), &f.path_env, &f.sha_b, &f.sha_a)?;
    assert_eq!(rel, Ancestry::CandidateOlder);
    Ok(())
}

#[test]
fn compare_local_commits_reports_unrelated_for_diverged_branches() -> TestResult {
    let f = AncestryFixture::new()?;
    let rel = compare_local_commits(
        &f.repo,
        Path::new("git"),
        &f.path_env,
        &f.sha_b,
        &f.sha_side,
    )?;
    assert_eq!(rel, Ancestry::Unrelated);
    Ok(())
}

#[test]
fn compare_local_commits_reports_unresolved_for_missing_commit() -> TestResult {
    let f = AncestryFixture::new()?;
    let missing = Sha1Commit::parse(&"0".repeat(40))?;
    let rel = compare_local_commits(&f.repo, Path::new("git"), &f.path_env, &f.sha_a, &missing)?;
    assert_eq!(rel, Ancestry::Unresolved);
    Ok(())
}

#[test]
fn resolve_unique_short_commit_expands_12_char_prefix() -> TestResult {
    let f = AncestryFixture::new()?;
    let resolved = resolve_unique_short_commit(
        &f.repo,
        Path::new("git"),
        &f.path_env,
        &f.sha_b.as_str()[..12],
    )?;
    assert_eq!(resolved, Some(f.sha_b));
    Ok(())
}

#[test]
fn peel_tag_commit_resolves_annotated_tag() -> TestResult {
    let f = AncestryFixture::new()?;
    let peeled = peel_tag_commit(&f.repo, Path::new("git"), &f.path_env, "v0.1.0")?;
    assert_eq!(peeled, Some(f.sha_a));
    Ok(())
}

#[test]
fn peel_tag_commit_returns_none_for_missing_tag() -> TestResult {
    let f = AncestryFixture::new()?;
    let peeled = peel_tag_commit(&f.repo, Path::new("git"), &f.path_env, "v9.9.9")?;
    assert_eq!(peeled, None);
    Ok(())
}

fn make_edge_home(root: &Path, github_api_url: Option<&str>) -> TestResult<Home> {
    let home = Home::at_user_home(root.to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    let mut yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n");
    if let Some(url) = github_api_url {
        yaml.push_str(&format!("github:\n  api_url: {url}\n"));
    }
    fsx::atomic_write(&home.global_config(), yaml.as_bytes())?;
    Ok(home)
}

fn init_project_repo(dir: &Path, slug: &str, github_repo: &str) -> TestResult {
    fsx::create_dir_all(dir)?;
    git::run(dir, ["init", "-q", "--initial-branch=main"])?;
    git::run(dir, ["config", "user.name", "Test"])?;
    git::run(dir, ["config", "user.email", "test@example.invalid"])?;
    git::run(dir, ["config", "commit.gpgsign", "false"])?;
    let yaml = format!(
        "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {slug}\ngithub:\n  repository: {github_repo}\n"
    );
    fsx::write(dir.join("instrukt.yaml"), yaml.as_bytes())?;
    git::run(dir, ["add", "."])?;
    git::run(dir, ["commit", "-q", "-m", "seed"])?;
    Ok(())
}

fn register_project(home: &Home, slug: &str, checkout: &Path) -> TestResult {
    let commit = git::run(checkout, ["rev-parse", "HEAD"])?;
    let pub_dir = home.publication_state_dir();
    fsx::create_dir_all(&pub_dir)?;
    let yaml = format!(
        "project: {slug}\ncommit: {}\ncheckout: {}\n",
        commit.trim(),
        checkout.display()
    );
    fsx::write(pub_dir.join(format!("{slug}.yaml")), yaml.as_bytes())?;
    Ok(())
}

fn write_exec(path: &Path, body: &str) -> TestResult {
    fsx::write(path, body.as_bytes())?;
    fsx::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[test]
fn check_adopted_checkout_rejects_unrelated_github_repository() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-checkout-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let wrong_repo = dir.path().join("wrong");
    init_project_repo(&wrong_repo, "instrukt", "OtherOrg/instrukt")?;
    repository::install_hooks(&home, &wrong_repo)?;
    register_project(&home, "instrukt", &wrong_repo)?;
    let admitted = Admitted::load(&home)?.generation;

    assert_eq!(
        check_adopted_checkout(&home, &admitted, "https://api.github.com"),
        CheckoutEligibility::NotEligible
    );
    Ok(())
}

#[test]
fn check_adopted_checkout_rejects_canonical_repo_without_hooks() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-checkout-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let real_repo = dir.path().join("real");
    init_project_repo(&real_repo, "my-alias", RELEASE_REPOSITORY)?;
    register_project(&home, "my-alias", &real_repo)?;
    let admitted = Admitted::load(&home)?.generation;

    assert_eq!(
        check_adopted_checkout(&home, &admitted, "https://api.github.com"),
        CheckoutEligibility::NotEligible
    );
    Ok(())
}

#[test]
fn check_adopted_checkout_accepts_canonical_repo_with_current_hooks() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-checkout-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let real_repo = dir.path().join("real");
    init_project_repo(&real_repo, "my-alias", RELEASE_REPOSITORY)?;
    repository::install_hooks(&home, &real_repo)?;
    register_project(&home, "my-alias", &real_repo)?;
    let admitted = Admitted::load(&home)?.generation;

    assert_eq!(
        check_adopted_checkout(&home, &admitted, "https://api.github.com"),
        CheckoutEligibility::Eligible
    );
    Ok(())
}

#[test]
fn check_adopted_checkout_returns_not_eligible_after_checkout_removed() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-checkout-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let real_repo = dir.path().join("real");
    init_project_repo(&real_repo, "my-alias", RELEASE_REPOSITORY)?;
    repository::install_hooks(&home, &real_repo)?;
    register_project(&home, "my-alias", &real_repo)?;
    fsx::remove_dir_all(&real_repo)?;
    let admitted = Admitted::load(&home)?.generation;

    assert_eq!(
        check_adopted_checkout(&home, &admitted, "https://api.github.com"),
        CheckoutEligibility::NotEligible
    );
    Ok(())
}

fn populate_fake_host_tools(tools: &Path, nats_version: &str) -> TestResult {
    fsx::create_dir_all(tools)?;
    write_exec(
        &tools.join("rustc"),
        "#!/bin/sh\necho 'rustc 1.99.1'\necho 'host: aarch64-apple-darwin'\n",
    )?;
    write_exec(&tools.join("cargo"), "#!/bin/sh\necho 'cargo 1.99.1'\n")?;
    write_exec(&tools.join("rustdoc"), "#!/bin/sh\necho 'rustdoc 1.99.1'\n")?;
    write_exec(&tools.join("cc"), "#!/bin/sh\nexit 0\n")?;
    write_exec(&tools.join("git"), "#!/bin/sh\nexit 0\n")?;
    write_exec(&tools.join("python3"), "#!/bin/sh\nexit 0\n")?;
    write_exec(
        &tools.join("nats-server"),
        &format!("#!/bin/sh\necho 'nats-server: {nats_version}'\n"),
    )?;
    Ok(())
}

#[test]
fn probe_host_tools_returns_no_rust_toolchain_on_empty_path() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-host-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let admitted = Admitted::load(&home)?.generation;
    let empty_bin = dir.path().join("empty-bin");
    fsx::create_dir_all(&empty_bin)?;
    let env = Env::from_pairs([("PATH", empty_bin.to_string_lossy().as_ref())]);

    assert_eq!(
        probe_host_tools(&home, &env, &admitted),
        HostToolsOutcome::NoRustToolchain
    );
    Ok(())
}

#[test]
fn probe_host_tools_blocks_outdated_nats_server() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-host-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let admitted = Admitted::load(&home)?.generation;
    let tools = dir.path().join("tools");
    populate_fake_host_tools(&tools, "v2.10.0")?;
    let env = Env::from_pairs([
        ("PATH", tools.to_string_lossy().as_ref()),
        ("HOME", dir.path().to_string_lossy().as_ref()),
    ]);

    assert!(matches!(
        probe_host_tools(&home, &env, &admitted),
        HostToolsOutcome::BlockedPrerequisite(_)
    ));
    Ok(())
}

#[test]
fn probe_host_tools_returns_ready_with_pinned_nats_and_host_triple() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-host-"))?;
    let home = make_edge_home(&dir.path().join("home"), None)?;
    let admitted = Admitted::load(&home)?.generation;
    let tools = dir.path().join("tools");
    populate_fake_host_tools(&tools, "v2.15.3")?;
    let env = Env::from_pairs([
        ("PATH", tools.to_string_lossy().as_ref()),
        ("HOME", dir.path().to_string_lossy().as_ref()),
    ]);

    let HostToolsOutcome::Ready(tc) = probe_host_tools(&home, &env, &admitted) else {
        panic!("expected Ready toolchain with pinned nats-server");
    };
    assert_eq!(tc.host_triple, "aarch64-apple-darwin");
    assert_eq!(tc.nats_server, tools.join("nats-server"));
    Ok(())
}

#[test]
fn run_monitored_command_stops_and_reaps_process_group_on_timeout() -> TestResult {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", "sleep 30 & wait"]);
    let limit = Limit::start(Duration::from_millis(150));
    let started = Instant::now();
    let err = run_monitored_command(&mut cmd, limit, None)
        .err()
        .ok_or("expected timed-out process group error")?;
    assert!(matches!(err, MonitoredError::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(5));
    Ok(())
}
