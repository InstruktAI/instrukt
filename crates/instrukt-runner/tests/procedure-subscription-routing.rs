//! Subscription index failures exposed by the runner's operator read model.

use instrukt_core::config::{Env, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::index::GlobalIndex;
use instrukt_core::interfaces::{AutomaticReviewReadiness, ProposalReadiness, ReviewReadiness};
use instrukt_core::publication::PublishedRecord;
use instrukt_runner::install::{Scheduler, SchedulerLocations, WakeUp};
use instrukt_runner::installation::{InstallScope, Request, events_status};
use instrukt_runner::interfaces::GitHubReadiness;
use instrukt_runner::runtime::RuntimeRegistry;
use jiff::Timestamp;

struct NoGitHub;

impl AutomaticReviewReadiness for NoGitHub {
    fn review_readiness(&self, _: &str, _: Timestamp) -> ReviewReadiness {
        ReviewReadiness::CannotAsk("no GitHub in this fixture".into())
    }
}

impl ProposalReadiness for NoGitHub {
    fn proposal_readiness(&self, _: &str, _: Timestamp) -> ReviewReadiness {
        ReviewReadiness::CannotAsk("no GitHub in this fixture".into())
    }
}

impl instrukt_core::interfaces::ContributionReadiness for NoGitHub {
    fn contribution_readiness(
        &self,
        _: &str,
        _: Timestamp,
    ) -> instrukt_core::interfaces::ContributionReadinessReport {
        let cannot = || {
            instrukt_core::interfaces::OperationReadiness::CannotAsk(
                "no GitHub in this fixture".into(),
            )
        };
        instrukt_core::interfaces::ContributionReadinessReport {
            project_app_id: None,
            project_bot: None,
            read: cannot(),
            check: cannot(),
            notice: cannot(),
            disposition: cannot(),
        }
    }
}

impl GitHubReadiness for NoGitHub {
    fn reflection_ready(
        &self,
        _: &str,
        _: Option<&instrukt_core::config::BoardRef>,
        _: Timestamp,
    ) -> Result<(), instrukt_core::github::AppError> {
        Err(instrukt_core::github::AppError::Unreachable)
    }
}

#[test]
fn missing_index_after_publication_is_not_an_empty_subscription_set() -> anyhow::Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let records = home.publication_state_dir();
    fsx::create_dir_all(&records)?;
    fsx::write(
        home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"),
    )?;
    let checkout = dir.path().join("demo");
    fsx::create_dir_all(&checkout)?;
    fsx::write(
        checkout.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    let record = PublishedRecord {
        project: ProjectSlug::parse("demo")?,
        commit: CommitSha::parse("0123456789012345678901234567890123456789")?,
        checkout,
        remote: None,
    };
    fsx::write(
        records.join("demo.yaml"),
        serde_yaml_ng::to_string(&record)?,
    )?;
    fsx::write(
        home.index_file(),
        serde_yaml_ng::to_string(&GlobalIndex::default())?,
    )?;

    let env = Env::default();
    let runtimes = RuntimeRegistry::new();
    let meter = instrukt_outside::CallMeter::new();
    let request = Request {
        home: &home,
        cwd: dir.path(),
        env: &env,
        runtimes: &runtimes,
        scheduler: Scheduler::Crontab,
        wake: WakeUp {
            home: &home,
            locations: SchedulerLocations {
                systemd: dir.path().join("systemd"),
                launch_agents: dir.path().join("launch-agents"),
                crontab_file: Some(dir.path().join("crontab")),
                environment: Default::default(),
            },
            executable: dir.path(),
            path_env: "",
        },
        check: true,
        scope: InstallScope::Events,
        github: &NoGitHub,
        now: "2026-12-06T12:00:01Z".parse()?,
        company: None,
        migrations: Default::default(),
        migrated: false,
        defer_runner_restart: false,
        meter: &meter,
    };
    let status = events_status(&request)?;
    assert_eq!(
        status["consumers"]["subscriptions"],
        serde_json::json!({"dropped": []})
    );
    fsx::remove_file(home.index_file())?;
    let status = events_status(&request)?;
    assert!(
        status["consumers"]["subscriptions"]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );
    Ok(())
}
