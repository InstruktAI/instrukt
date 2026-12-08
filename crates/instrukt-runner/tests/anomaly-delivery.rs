//! Focused integration proof for shell-command `runner.notify` delivery
//! (subprocess execution lives outside fast colocated module tests).

use instrukt_core::config::{Configuration, Env, GLOBAL_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_runner::anomaly::{DeliveryOutcome, OperatorAlert, deliver};
use instrukt_runner::standing::BindingHome;
use jiff::Timestamp;

#[test]
fn shell_command_delivery_passes_only_reference_and_link_never_summary()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let out_file = dir.path().join("args.txt");
    let script = dir.path().join("notify.sh");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n",
        out_file.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::atomic_write_with_permissions(
            &script,
            body.as_bytes(),
            std::fs::Permissions::from_mode(0o755),
        )?;
    }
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
