//! Runner shutdown through the real process and its readiness worker.

use crate::common::{TestEnv, clock::OperatorClock, t3_readiness};
use crate::fixtures::conversing::{Running, wait};
use crate::fixtures::runtime::FakeT3;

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
    // again.
    assert!(t3_readiness::revoked(&fixture.env, second));
    assert_eq!(fixture.runtime.revoke_attempts(second), 1);
    assert_eq!(fixture.runtime.revoke_attempts(&first), 1);
    Ok(())
}

#[test]
fn a_slow_stop_revocation_is_bounded_and_leaves_no_child() -> anyhow::Result<()> {
    let mut fixture = ReadinessRunner::start()?;
    let first = t3_readiness::reads(&fixture.env)[0].clone();
    // T3 does not answer the revocation the stop attempts.
    fixture.runtime.flag("hold-revoke", true);
    fixture.process.stop();
    assert_eq!(fixture.runtime.held_revokes(), 1);
    assert!(
        !fixture.runtime.held_revoke_running(1),
        "the stop's revocation ended with the runner"
    );
    assert_eq!(fixture.runtime.revoke_attempts(&first), 1);
    assert!(!t3_readiness::failing(&fixture.env));
    fixture.runtime.flag("release-revoke", true);
    Ok(())
}
