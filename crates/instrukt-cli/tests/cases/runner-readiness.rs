//! Runner shutdown through the real process and its readiness worker.

use crate::common::{
    TestEnv,
    clock::OperatorClock,
    t3_readiness::{self, IssuedSession, SessionLabel, SessionScope},
};
use crate::fixtures::conversing::{Running, wait};
use crate::fixtures::runtime::FakeT3;
use anyhow::Context as _;
use instrukt_runtime::{ExecutionRootMode, RuntimeAdapter as _, SessionState, WorktreeActivity};

struct ReadinessRunner {
    process: Running,
    runtime: FakeT3,
    clock: OperatorClock,
    env: TestEnv,
}

impl ReadinessRunner {
    fn start() -> anyhow::Result<Self> {
        let mut env = TestEnv::new();
        std::fs::create_dir_all(env.instrukt_home())?;
        std::fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )?;
        let clock = OperatorClock::on(&mut env, "2030-01-01T00:00:00Z");
        let runtime = FakeT3::create(&env);
        let mut process = Running::spawn(env.instrukt_process(env.home()).arg("run"));
        // Startup and the first wake each refresh readiness. Keep the clock
        // still until both have reached the runtime.
        wait("the runner's first two readiness reads", || {
            assert!(process.exited().is_none(), "runner exited during startup");
            t3_readiness::reads(&env).len() >= 2
        });
        Ok(Self {
            process,
            runtime,
            clock,
            env,
        })
    }
}

#[test]
fn a_stopped_runner_revokes_its_token_and_leaves_no_readiness_row() -> anyhow::Result<()> {
    let mut fixture = ReadinessRunner::start()?;
    let first = t3_readiness::reads(&fixture.env)[0].clone();
    // Its token cannot be renewed: the failed refresh shows while the runner
    // runs, and the first token is still the one kept.
    fixture.runtime.flag("issue-failure", true);
    fixture.clock.advance_seconds(270);
    wait("the failed refresh in status", || {
        t3_readiness::failing(&fixture.env)
    });
    assert!(!t3_readiness::revoked(&fixture.env, &first));
    // Hold the next renewal attempt in flight so SIGTERM aborts it
    // concurrently with the stop hook clearing the readiness failure file.
    fixture.runtime.flag("hold-issue", true);
    fixture.clock.advance(1);
    wait("the in-flight renewal", || {
        fixture.runtime.held_issue_running(1)
    });
    // Stopped as a service manager stops it, the runner revokes its token
    // before it ends, and its readiness worker is no longer shown.
    fixture.process.stop();
    assert!(!fixture.runtime.held_issue_running(1));
    assert!(t3_readiness::revoked(&fixture.env, &first));
    assert!(!t3_readiness::failing(&fixture.env));
    Ok(())
}

#[test]
fn a_stop_during_a_renewal_revokes_the_token_kept_then() -> anyhow::Result<()> {
    let mut fixture = ReadinessRunner::start()?;
    let first = t3_readiness::reads(&fixture.env)[0].clone();
    // The renewal keeps the second token; the first one's revocation is
    // still running when the runner is stopped.
    fixture.runtime.flag("hold-next-revoke", true);
    fixture.clock.advance_seconds(270);
    wait("the earlier token's revocation", || {
        fixture.runtime.held_revoke_running(1)
    });
    assert_eq!(fixture.runtime.issued(), 2);
    let second = "00000000-0000-4000-8000-000000000002";
    fixture.process.stop();
    // The stop revokes the token kept then, once, and not the earlier one
    // again — and every watch token held at stop is revoked as well.
    assert!(t3_readiness::revoked(&fixture.env, second));
    assert_eq!(fixture.runtime.revoke_attempts(second), 1);
    assert_eq!(fixture.runtime.revoke_attempts(&first), 1);
    for entry in std::fs::read_dir(fixture.env.path("t3-readiness/tokens"))? {
        let path = entry?.path();
        if path.file_stem().and_then(std::ffi::OsStr::to_str) == Some(first.as_str()) {
            continue;
        }
        let session = IssuedSession::read(&path);
        assert!(
            session.revoked,
            "every token held at runner stop must be revoked: {}",
            path.display()
        );
    }
    Ok(())
}

#[test]
fn a_slow_stop_revocation_is_bounded_and_leaves_no_child() -> anyhow::Result<()> {
    let mut fixture = ReadinessRunner::start()?;
    let first = t3_readiness::reads(&fixture.env)[0].clone();
    // T3 does not answer the revocation the stop attempts.
    fixture.runtime.flag("hold-revoke", true);
    fixture.process.stop();
    // The runner's watch holds a token of its own, revoked alike.
    for revoke in 1..=fixture.runtime.held_revokes() {
        assert!(
            !fixture.runtime.held_revoke_running(revoke),
            "the stop's revocation ended with the runner"
        );
    }
    assert_eq!(fixture.runtime.revoke_attempts(&first), 1);
    assert!(!t3_readiness::failing(&fixture.env));
    fixture.runtime.flag("release-revoke", true);
    Ok(())
}

#[test]
fn long_lived_t3_reuses_read_lease_refreshes_on_401_and_revokes_on_shutdown() -> anyhow::Result<()>
{
    const WORKER_ROOT: &str = "INSTRUKT_LONG_LIVED_LEASE_TEST_ROOT";
    if let Ok(root) = std::env::var(WORKER_ROOT) {
        let root = std::path::PathBuf::from(root);
        let project = root.join("project");
        let worktree = root.join("wt-lease");
        let tokens_dir = root.join("t3-readiness/tokens");
        let session = instrukt_core::ids::SessionRef::parse("t3:lease-thread")?;
        let adapter =
            instrukt_runtime_t3::T3::long_lived(instrukt_core::config::Env::from_process());

        let first = adapter.execution_root(&project, ExecutionRootMode::Check)?;
        let second = adapter.execution_root(&project, ExecutionRootMode::Check)?;
        assert_eq!(first.project_id.as_deref(), Some("proj-lease"));
        assert_eq!(second.project_id.as_deref(), Some("proj-lease"));
        assert_eq!(
            adapter.worktree_activity(&project, &worktree, Some(&session))?,
            WorktreeActivity::Idle
        );
        assert_eq!(
            adapter.read_state(&session)?.state(),
            SessionState::InputReady
        );

        let read_tokens = || -> anyhow::Result<Vec<(std::path::PathBuf, IssuedSession)>> {
            let mut records = Vec::new();
            for entry in std::fs::read_dir(&tokens_dir)? {
                let path = entry?.path();
                let record = IssuedSession::read(&path);
                records.push((path, record));
            }
            records.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(records)
        };

        let records = read_tokens()?;
        let live_reads: Vec<_> = records
            .iter()
            .filter(|(_, token)| token.label == SessionLabel::LiveRead)
            .collect();
        assert_eq!(
            live_reads.len(),
            1,
            "all multi-read calls must share one leased session"
        );
        assert_eq!(live_reads[0].1.scope, SessionScope::Read);
        assert!(!live_reads[0].1.revoked);
        assert_eq!(
            records
                .iter()
                .filter(|(_, token)| token.label == SessionLabel::ProjectSnapshot)
                .count(),
            0,
            "leased execution_root must not issue instrukt-project-snapshot"
        );
        assert_eq!(
            records
                .iter()
                .filter(|(_, token)| token.label == SessionLabel::ThreadRead)
                .count(),
            0,
            "leased read_state and worktree_activity must not issue instrukt-thread-read"
        );

        // Mark the first leased token revoked on the fake server so the next
        // GET /api/projects answers HTTP 401 and triggers a single refresh.
        let first_token_path = live_reads[0].0.clone();
        let mut first_record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&first_token_path)?)?;
        first_record["revoked"] = serde_json::json!(true);
        std::fs::write(&first_token_path, first_record.to_string())?;

        let refreshed = adapter.execution_root(&project, ExecutionRootMode::Check)?;
        assert_eq!(refreshed.project_id.as_deref(), Some("proj-lease"));

        let after_refresh = read_tokens()?;
        let live_after_refresh: Vec<_> = after_refresh
            .iter()
            .filter(|(_, token)| token.label == SessionLabel::LiveRead)
            .collect();
        assert_eq!(
            live_after_refresh.len(),
            2,
            "HTTP 401 on GET /api/projects must refresh the leased token once"
        );
        let second_token_path = live_after_refresh
            .iter()
            .find(|(path, _)| path != &first_token_path)
            .context("second leased token")?
            .0
            .clone();
        let second_before_shutdown = IssuedSession::read(&second_token_path);
        assert_eq!(second_before_shutdown.scope, SessionScope::Read);
        assert!(!second_before_shutdown.revoked);

        adapter.shutdown();

        let second_after_shutdown = IssuedSession::read(&second_token_path);
        assert_eq!(second_after_shutdown.label, SessionLabel::LiveRead);
        assert_eq!(second_after_shutdown.scope, SessionScope::Read);
        assert!(
            second_after_shutdown.revoked,
            "adapter.shutdown() must revoke the active leased token"
        );
        return Ok(());
    }

    let env = TestEnv::new();
    let fake = FakeT3::create(&env);
    let project = env.git_repo("project");
    project.commit("feat: lease test project");
    let worktree = env.path("wt-lease");
    std::fs::create_dir_all(&worktree)?;
    fake.register_project(project.path(), "proj-lease");
    fake.seed("lease-thread", project.path(), "lease test", "");
    fake.set_status("lease-thread", "idle");
    fake.change("lease-thread", "messages", serde_json::json!([]));
    fake.change("lease-thread", "worktreePath", serde_json::json!(&worktree));
    fake.project(&env, "lease-thread");

    let output = env
        .command(&std::env::current_exe()?, env.home())
        .args([
            "--exact",
            "runner_readiness::long_lived_t3_reuses_read_lease_refreshes_on_401_and_revokes_on_shutdown",
            "--nocapture",
        ])
        .env(WORKER_ROOT, env.path(""))
        .output()?;
    assert!(
        output.status.success(),
        "lease worker failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    Ok(())
}

#[test]
fn one_token_issue_that_times_out_is_not_repeated_for_each_waiting_agent() {
    let r = crate::procedure_event_delivery::Responsibility::beside_a_watcher();
    r.append("initial");
    r.tick();
    let agents = r.runtime.threads();
    assert_eq!(agents.len(), 2);
    for agent in &agents {
        r.runtime.consume(agent);
    }

    // T3's command line answers no issue: the round starts one, and both
    // agents' events wait.
    r.runtime.flag("hold-every-issue", true);
    r.append("next");
    r.tick();
    assert_eq!(r.runtime.held_issues(), 1);
    for agent in &agents {
        assert_eq!(r.runtime.message_count(agent), 1);
    }

    r.runtime.flag("hold-every-issue", false);
    r.tick();
    for agent in &agents {
        assert_eq!(r.runtime.message_count(agent), 2);
    }
}
