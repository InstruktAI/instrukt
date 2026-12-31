//! Operator alerts at the runner's boundary with a real process and a real
//! store: the shell-command form of `runner.notify`, the wake and the operator
//! status that report a home backup, and what the feedback digest alert requires before it is
//! recorded.
#[path = "support/input_adapter.rs"]
mod input_adapter;

#[path = "support/operator_status.rs"]
mod operator_status;

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use input_adapter::StubAdapter;
use instrukt_core::capabilities::{Assignment, Capabilities, FEEDBACK_KEY_PREFIX, RoleClass};
use instrukt_core::config::{
    Configuration, Env, FEEDBACK_CURATOR_ROLE, GLOBAL_SCHEMA_VERSION, install_runtime_declarations,
    set_secret,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_core::state_db::StateDb;
use instrukt_runner::anomaly::{DeliveryOutcome, OperatorAlert, deliver};
use instrukt_runner::events::{AppendOutcome, SignalCaller};
use instrukt_runner::interfaces::RunnerWiring;
use instrukt_runner::runner::{RunnerContext, tick};
use instrukt_runner::sessions::SessionsError;
use instrukt_runner::standing::{AlertKind, AlertRequest, BindingHome, alert};
use instrukt_runtime::{InputState, RuntimeAdapter, RuntimeFactory, RuntimeRegistry, SessionState};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use operator_status::operator_status;

/// A notification command in `dir` that appends what it is given to the
/// returned file, one argument a line.
fn recording_command(dir: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    use std::os::unix::fs::PermissionsExt as _;
    let received = dir.join("args.txt");
    let command = dir.join("notify.sh");
    fsx::atomic_write_with_permissions(
        &command,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\n",
            received.display()
        )
        .as_bytes(),
        std::fs::Permissions::from_mode(0o755),
    )?;
    Ok((command, received))
}

#[test]
fn shell_command_delivery_passes_only_reference_and_link_never_summary()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let (script, out_file) = recording_command(dir.path())?;
    let cfg_dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(cfg_dir.path().to_path_buf());
    let yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify: '{}'\n",
        script.display()
    );
    fsx::atomic_write(&home.global_config(), yaml.as_bytes())?;
    let cfg = Configuration::load_global(&home)?;
    let now: Timestamp = "2030-01-06T09:00:00Z".parse()?;
    let alert = OperatorAlert::StandingWait {
        session: SessionRef::parse("t3:s1")?,
        role: RoleName::parse("sdlc-coordinator")?,
        home: BindingHome::Project(ProjectSlug::parse("demo")?),
        summary: "$(touch pwned) summary never passed to shell".into(),
        deep_link: Some("https://example.test/threads/s1".into()),
    };
    assert_eq!(
        deliver(&home, &cfg, &Env::default(), None, &alert, now)?,
        DeliveryOutcome::Delivered
    );
    insta::assert_snapshot!(std::fs::read_to_string(&out_file)?, @"
    t3:s1
    https://example.test/threads/s1
    ");
    Ok(())
}

/// The secret half of the backup credentials of [`backed_up_home`].
const BACKUP_SECRET: &str = "s3-secret-value";

/// A home under `root` that notifies through `command` and whose backup ended
/// as `state` records.
fn backed_up_home(root: &Path, command: &Path, state: &str) -> anyhow::Result<Home> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let home = Home::at_user_home(root.to_path_buf());
    let recipient = age::x25519::Identity::generate().to_public();
    fsx::atomic_write(
        &home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{notify: '{}'}}\nbackup:\n  endpoint: https://s3.example.test\n  region: auto\n  bucket: bkt\n  access_key_id: '${{BK_KEY}}'\n  secret_access_key: '${{BK_SECRET}}'\n  age_recipient: {recipient}\n",
            command.display()
        )
        .as_bytes(),
    )?;
    set_secret(&home, "BK_KEY", "s3-key-value")?;
    set_secret(&home, "BK_SECRET", BACKUP_SECRET)?;
    fsx::atomic_write(&home.backup_state_file(), state.as_bytes())?;
    Ok(home)
}

#[test]
fn a_wake_reports_a_home_backup_that_went_stale() -> anyhow::Result<()> {
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let (command, received) = recording_command(root.path())?;
    let home = backed_up_home(
        root.path(),
        &command,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-06T03:00:00Z","last_outcome":"ok","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":null}"#,
    )?;
    let computer = instrukt_core::machine::machine_id(&home)?;
    let now: Timestamp = "2030-01-08T03:00:00Z".parse()?;
    let adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
    tick(
        &RunnerContext {
            home: &home,
            env: &Env::default(),
            tz: &TimeZone::UTC,
            wiring: &RunnerWiring {
                runtimes: RuntimeRegistry::new().with(Arc::new(LinkedRuntime(Arc::new(adapter)))),
                ..RunnerWiring::default()
            },
            reports: &Default::default(),
            meter: &instrukt_outside::CallMeter::new(),
        },
        &|| now,
    )?;
    assert_eq!(
        std::fs::read_to_string(&received)?,
        format!("backup:stale:{computer}\n")
    );
    let status = operator_status(&home, root.path(), now)?;
    insta::assert_json_snapshot!(status["backup"], @r#"
    {
      "standing": "stale",
      "admitted": true,
      "stale": true,
      "last_attempt_at": "2030-01-06T03:00:00Z",
      "last_success_at": "2030-01-06T03:00:00Z",
      "last_generation": "g1",
      "last_error": null,
      "repair_door": "run `instrukt backup run` to publish a fresh generation, and run `instrukt install --check` to verify the daily backup timer"
    }
    "#);
    Ok(())
}

#[test]
fn a_failed_home_backup_stays_in_status_while_the_configuration_is_refused() -> anyhow::Result<()> {
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let (command, _) = recording_command(root.path())?;
    let home = backed_up_home(
        root.path(),
        &command,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-07T15:05:00Z","last_outcome":"failed","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":"upload failed"}"#,
    )?;
    let mut refused = std::fs::read_to_string(home.global_config())?;
    refused.push_str("unknown_top_level_key: true\n");
    fsx::atomic_write(&home.global_config(), refused.as_bytes())?;

    let status = operator_status(&home, root.path(), "2030-01-07T15:05:00Z".parse()?)?;
    assert!(status["admission"]["error"].is_string());
    insta::assert_json_snapshot!(status["backup"], @r#"
    {
      "standing": "failed",
      "admitted": true,
      "stale": true,
      "last_attempt_at": "2030-01-07T15:05:00Z",
      "last_success_at": "2030-01-06T03:00:00Z",
      "last_generation": "g1",
      "last_error": "upload failed",
      "repair_door": "resolve the error in `last_error` and run `instrukt backup run` to publish a fresh generation; run `instrukt install --check` if scheduled runs are failing"
    }
    "#);
    assert!(!status.to_string().contains(BACKUP_SECRET));
    Ok(())
}

/// The runtime whose threads carry the link its adapter names now.
struct LinkedRuntime(Arc<StubAdapter>);

impl RuntimeFactory for LinkedRuntime {
    fn runtime_name(&self) -> &'static str {
        self.0.runtime_name()
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        self.0.clone()
    }
}

/// A home whose bound feedback curator has its digest ready.
struct DigestReady {
    _root: tempfile::TempDir,
    home: Home,
    adapter: Arc<StubAdapter>,
    session: SessionRef,
    curator: (Assignment, Capabilities),
}

impl DigestReady {
    /// Notified through `notify`, its thread linked at `link`.
    fn new(notify: &str, link: &str) -> anyhow::Result<Self> {
        let root = fsx::temp_dir(&tempfile::Builder::new())?;
        let adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
        let fx = Self {
            home: Home::at_user_home(root.path().to_path_buf()),
            _root: root,
            adapter: Arc::new(adapter),
            session: SessionRef::parse("t3:curator")?,
            curator: (
                Assignment {
                    worker: false,
                    role: RoleName::parse(FEEDBACK_CURATOR_ROLE)?,
                    project: None,
                    procedure: None,
                    todo: None,
                    workspace: None,
                    key: format!("{FEEDBACK_KEY_PREFIX}{}", "a".repeat(64)),
                    platform: true,
                    company: None,
                    dispatcher: None,
                },
                Capabilities {
                    role: FEEDBACK_CURATOR_ROLE.into(),
                    class: RoleClass::Focused,
                    grants: Default::default(),
                },
            ),
        };
        fx.notify_through(notify)?;
        fx.link_at(link)?;
        Ok(fx)
    }

    fn notify_through(&self, notify: &str) -> anyhow::Result<()> {
        fsx::atomic_write(
            &self.home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{notify: '{notify}'}}\n")
                .as_bytes(),
        )?;
        Ok(())
    }

    fn link_at(&self, link: &str) -> anyhow::Result<()> {
        *self
            .adapter
            .link
            .lock()
            .map_err(|error| anyhow::anyhow!("{error}"))? = Some(link.into());
        Ok(())
    }

    /// The curator says its digest is ready.
    fn announce(&self) -> Result<(String, AppendOutcome), SessionsError> {
        alert(
            &self.home,
            &Env::default(),
            &RuntimeRegistry::new().with(Arc::new(LinkedRuntime(self.adapter.clone()))),
            AlertRequest {
                caller: SignalCaller {
                    session: Some(&self.session),
                    recorded: Some(&self.curator),
                },
                kind: AlertKind::FeedbackDigest,
            },
            Timestamp::UNIX_EPOCH,
        )
    }

    fn recorded_events(&self) -> anyhow::Result<u32> {
        Ok(StateDb::open(&self.home)?.conn().query_row(
            "SELECT count(*) FROM events",
            [],
            |row| row.get(0),
        )?)
    }
}

#[test]
fn a_digest_without_a_notification_route_stays_open_for_the_same_request() -> anyhow::Result<()> {
    let fx = DigestReady::new("off", "https://example.test/threads/curator")?;
    let Err(refused) = fx.announce() else {
        anyhow::bail!("the alert was recorded without what it needs");
    };
    insta::assert_snapshot!(refused.to_string(), @"cannot record feedback digest alert without an explicit `runner.notify` command or connector route; configure `runner.notify` and retry `instrukt events alert --feedback-digest`");
    assert_eq!(fx.recorded_events()?, 0);
    fx.notify_through("true")?;
    assert_eq!(fx.announce()?.1, AppendOutcome::Appended);
    Ok(())
}

#[test]
fn a_digest_without_a_usable_thread_link_stays_open_for_the_same_request() -> anyhow::Result<()> {
    let fx = DigestReady::new("true", "javascript:alert(1)")?;
    let Err(refused) = fx.announce() else {
        anyhow::bail!("the alert was recorded without what it needs");
    };
    insta::assert_snapshot!(refused.to_string(), @"cannot record feedback digest alert without a valid http(s) thread deep link from the runtime; restore the runtime link and retry `instrukt events alert --feedback-digest`");
    assert_eq!(fx.recorded_events()?, 0);
    fx.link_at("https://example.test/threads/curator")?;
    assert_eq!(fx.announce()?.1, AppendOutcome::Appended);
    Ok(())
}

#[test]
fn a_digest_announced_again_is_the_same_occurrence() -> anyhow::Result<()> {
    let fx = DigestReady::new("true", "https://example.test/threads/curator")?;
    let (first, _) = fx.announce()?;
    let (repeated, outcome) = fx.announce()?;
    assert_eq!(outcome, AppendOutcome::AlreadyLogged);
    assert_eq!(repeated, first);
    assert_eq!(fx.recorded_events()?, 1);
    Ok(())
}
