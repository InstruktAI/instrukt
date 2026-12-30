#![allow(clippy::unwrap_used, reason = "integration test setup")]
use crate::common;
use crate::fixtures::documented;
use common::TestEnv;

fn status(env: &TestEnv, dir: &std::path::Path) -> serde_json::Value {
    let result = env.run(dir, ["status", "--json"]).success();
    serde_json::from_slice(&result.get_output().stdout).unwrap()
}
// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS2
#[test]
fn fresh_status_is_complete_and_writes_nothing() {
    let env = TestEnv::new();
    let repo = env.git_repo("fresh");
    let before = filesystem(env.home());
    let report = status(&env, repo.path());
    assert_eq!(report["machine"]["configured"], false);
    assert_eq!(report["published"], serde_json::json!([]));
    assert_eq!(report["projects"], serde_json::json!([]));
    assert_eq!(report["modules"]["history"]["enabled"], true);
    // An unset runtime is the one compiled runtime.
    assert_eq!(report["runtime"]["selected"], "t3");
    insta::assert_json_snapshot!(report["repository"]["adoption"], @r#"
"not_adopted"
"#);
    assert_eq!(report["modules"]["todos"]["enabled"], false);
    assert!(report["modules"].get("events").is_none());
    assert!(report["modules"].get("blueprint").is_none());
    assert_eq!(report["instrukt"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(!env.instrukt_home().exists());
    assert!(!env.home().join(".local").exists());
    assert_eq!(before, filesystem(env.home()));
    let configured = env
        .run(env.home(), ["config", "get", "modules.history", "--json"])
        .success();
    let expected: serde_json::Value =
        serde_json::from_slice(&configured.get_output().stdout).unwrap();
    assert_eq!(report["modules"]["history"]["enabled"], expected);
}
#[test]
fn inspection_converts_old_config_in_memory_without_creating_locks_or_agents() {
    let env = TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    let file = env.instrukt_home().join("instrukt.yaml");
    let original = "schema_version: 17\nrunner: {runtime: t3}\nmodules: {history: false}\n";
    std::fs::write(&file, original).unwrap();
    let result = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert!(!report["findings"].as_array().unwrap().is_empty());
    let report = status(&env, env.home());
    assert_eq!(report["machine"]["schema_version"], 17);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert!(!env.instrukt_home().join("locks").exists());
    assert!(!env.instrukt_home().join("agents.yaml").exists());
}
// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS3
#[test]
fn status_uses_compiled_capabilities_and_recognizes_native_caller_without_runtime_io() {
    let mut env = TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.set_env("T3CODE_THREAD_ID", "caller");
    let report = status(&env, env.home());
    insta::assert_json_snapshot!(report["runtime"]["selected"], @r#"
"t3"
"#);
    insta::assert_json_snapshot!(report["runtime"]["caller"], @r#"
"t3:caller"
"#);
    assert_eq!(
        report["modules"]["features"]["standing_agents"]["available"],
        true
    );
    assert_eq!(
        report["modules"]["features"]["anomaly_notification"]["available"],
        false
    );
    insta::assert_json_snapshot!(report["modules"]["features"]["anomaly_notification"]["missing"], @r#"
[
  "notification"
]
"#);
    assert!(!env.instrukt_home().join("agents.yaml").exists());
}
// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS4
#[test]
fn status_reports_claim_owner_and_keeps_sections_when_configuration_is_broken() {
    let env = TestEnv::new();
    let owner = documented::project(
        &env,
        "owner",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &owner);
    let contender = documented::project(
        &env,
        "contender",
        &[(
            "docs/domain/ideas/concept/other.md",
            documented::snippet("concept", "Other", "Another idea.", "", &[], "A fact."),
        )],
    );
    let report = status(&env, contender.path());
    insta::assert_json_snapshot!(report["repository"]["positions"][0]["owner"], @r#"
"owner"
"#);
    assert_eq!(report["repository"]["positions"][0]["conflict"], true);
    // A project layer that cannot be read is reported in its section, the
    // others still reported; a machine layer that cannot be loaded stops
    // status as it stops every command.
    std::fs::write(contender.path().join("instrukt.yaml"), "broken: [").unwrap();
    let result = env.run(contender.path(), ["status", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert!(
        !report["repository"]["errors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(report["instrukt"]["version"], env!("CARGO_PKG_VERSION"));
    insta::assert_json_snapshot!(report["published"][0]["owner"], @r#"
"owner"
"#);
    assert!(report["modules"]["events"]["enabled"].is_null());
}
// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS1
#[test]
fn status_reports_adoption_publication_modules_and_other_projects_without_changes() {
    let env = TestEnv::new();
    crate::fixtures::t3::FakeT3::create(&env);
    common::t3_readiness::configure(
        &env,
        vec![
            common::t3_readiness::provider("codex", "codex", true),
            common::t3_readiness::provider("muse", "muse", true),
        ],
        serde_json::json!({}),
    );
    let first = documented::project(
        &env,
        "first",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    first
        .write("docs/system/index.yaml", "expanded: []\n")
        .write(
            "instrukt.yaml",
            &format!(
                "schema_version: {}\nproject: first\nmodules: {{todos: true}}\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .commit("publish system doctrine");
    documented::sync(&env, &first);
    let published_first = first.head();
    first.write("new", "new").commit("feat: another change");
    let second = documented::project(
        &env,
        "second",
        &[(
            "docs/domain/reviews/concept/review.md",
            documented::snippet("concept", "Review", "A review.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &second);
    env.run(first.path(), ["hooks", "install"]).success();
    env.run(second.path(), ["hooks", "install"]).success();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let before = filesystem(&env.instrukt_home());
    let checkout_files = || {
        [&first, &second].map(|repo| {
            (
                repo.read("instrukt.yaml"),
                filesystem(&repo.path().join(".git/hooks")),
            )
        })
    };
    let checkouts_before = checkout_files();
    let report = status(&env, first.path());
    assert_eq!(before, filesystem(&env.instrukt_home()));
    assert_eq!(checkouts_before, checkout_files());
    assert_eq!(report["instrukt"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["machine"]["configured"], true);
    insta::assert_json_snapshot!(report["runtime"]["selected"], @r#""t3""#);
    assert_eq!(
        report["runtime"]["capabilities"]["native"]["shared_delegation"],
        true
    );
    assert_eq!(report["modules"]["history"]["enabled"], true);
    assert_eq!(
        report["modules"]["features"]["standing_agents"]["available"],
        true
    );
    insta::assert_json_snapshot!(report["repository"]["adoption"], @r#"
"adopted"
"#);
    assert_eq!(report["repository"]["published_commit"], published_first);
    assert_eq!(report["repository"]["main_ahead"], true);
    assert_eq!(report["modules"]["todos"]["enabled"], true);
    insta::assert_json_snapshot!(report["modules"]["todos"]["layer"], @r#"
"project"
"#);
    insta::assert_json_snapshot!(report["projects"][0]["project"], @r#"
"second"
"#);
    let published = report["published"].as_array().unwrap();
    assert_eq!(published.len(), 3);
    insta::assert_json_snapshot!(published.iter().map(|p| (&p["position"], &p["owner"])).collect::<Vec<_>>(), @r#"
[
  [
    "ideas",
    "first"
  ],
  [
    "reviews",
    "second"
  ],
  [
    "system",
    "first"
  ]
]
"#);
    insta::assert_json_snapshot!(
        report["repository"]["positions"].as_array().unwrap()
            .iter().map(|p| &p["position"]).collect::<Vec<_>>(),
        @r#"
[
  "ideas",
  "system"
]
"#
    );
    assert_eq!(report["projects"].as_array().unwrap().len(), 1);
    assert_eq!(report["projects"][0]["commit"], second.head());
    let delivery: Vec<_> = report["runtime"]["agent_instructions"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|target| (&target["instance"], &target["outcome"], &target["reason"]))
        .collect();
    insta::assert_json_snapshot!(delivery, @r#"
    [
      [
        "codex",
        "file_present",
        null
      ],
      [
        "muse",
        "not_delivered",
        "mechanism_unestablished"
      ]
    ]
    "#);
}

fn filesystem(
    root: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, (u32, Option<std::time::SystemTime>, Vec<u8>)> {
    use std::os::unix::fs::PermissionsExt;
    if !root.exists() {
        return Default::default();
    }
    walkdir::WalkDir::new(root)
        .into_iter()
        .map(|entry| {
            let entry = entry.unwrap();
            let metadata = std::fs::symlink_metadata(entry.path()).unwrap();
            let bytes = if metadata.is_file() {
                std::fs::read(entry.path()).unwrap()
            } else if metadata.file_type().is_symlink() {
                std::fs::read_link(entry.path())
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            } else {
                vec![]
            };
            (
                entry.path().strip_prefix(root).unwrap().to_path_buf(),
                (
                    metadata.permissions().mode(),
                    metadata.modified().ok(),
                    bytes,
                ),
            )
        })
        .collect()
}
#[test]
fn strict_inspection_creates_no_files_in_home_or_log_destinations() {
    let mut env = TestEnv::new();
    env.set_env(
        "INSTRUKT_LOG_DIR",
        env.path("inspection-logs").to_str().unwrap(),
    );
    // No background infrastructure is demanded.
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let before = filesystem(&env.path(""));
    // Without platform docs published yet, `--check` reports them missing
    // while still creating zero files, locks, or logs.
    env.run(env.home(), ["install", "--check", "--json"])
        .failure();
    assert_eq!(before, filesystem(&env.path("")));
    status(&env, env.home());
    assert_eq!(before, filesystem(&env.path("")));
}
#[test]
fn admission_reads_existing_database_and_live_wal_without_creating_or_changing_files() {
    use instrukt_core::{
        home::Home,
        state_db::{StateDb, rusqlite::Connection},
    };
    let mut env = TestEnv::new();
    let home = Home::at_user_home(env.home().into());
    drop(StateDb::open(&home).unwrap());
    std::fs::write(
        home.global_config(),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.set_env("T3CODE_THREAD_ID", "caller");
    let before = common::Snapshot::over(vec![], vec![env.home().into()]);
    let db_bytes = std::fs::read(home.state_db_file()).unwrap();
    status(&env, env.home());
    let changed = before.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "status changed {changed:?}");
    assert_eq!(std::fs::read(home.state_db_file()).unwrap(), db_bytes);
    let writer = Connection::open(home.state_db_file()).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer.execute("INSERT INTO runtime_bindings(runtime,semantic_key,kind,subject,session,checkout,accepted) VALUES('t3','inspection-live-key','standing','subject','t3:caller',?1,1)",[env.home().to_str().unwrap()]).unwrap();
    let wal_path = home.state_db_file().with_file_name("instrukt.db-wal");
    let before = common::Snapshot::over(vec![], vec![env.home().into()]);
    let db_bytes = std::fs::read(home.state_db_file()).unwrap();
    let wal_bytes = std::fs::read(&wal_path).unwrap();
    assert!(!wal_bytes.is_empty());
    let result = env.run(env.home(), ["status", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let errors = serde_json::to_string_pretty(&report["runtime"]["errors"])
        .unwrap()
        .replace(env.path("").to_str().unwrap(), "[TMP]");
    insta::assert_snapshot!("live_wal_admission_errors", errors);
    let changed = before.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "live WAL status changed {changed:?}");
    assert_eq!(std::fs::read(home.state_db_file()).unwrap(), db_bytes);
    assert_eq!(std::fs::read(&wal_path).unwrap(), wal_bytes);
}
#[test]
fn foreign_checkout_edits_cannot_change_machine_status_or_its_exit_status() {
    let env = TestEnv::new();
    let foreign = documented::project(&env, "foreign", &[]);
    documented::sync(&env, &foreign);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let first = status(&env, env.home());
    assert!(first["repository"].is_null());
    foreign.write("instrukt.yaml", "broken: [");
    let second = status(&env, env.home());
    assert_eq!(first["machine"], second["machine"]);
}

// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS5
#[test]
fn status_reports_local_backup_standing_without_network_or_mutation() {
    let mut env = TestEnv::new();
    env.set_env("INSTRUKT_NOW", "2030-01-06T03:00:00Z");

    let before = filesystem(env.home());
    let unconf = status(&env, env.home());
    assert_eq!(unconf["backup"]["standing"], "unconfigured");
    assert_eq!(before, filesystem(env.home()));

    let recipient = age::x25519::Identity::generate().to_public().to_string();
    let home = env.instrukt_home();
    std::fs::create_dir_all(home.join("state")).unwrap();
    let yaml = [
        format!(
            "schema_version: {}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
        "runner: {runtime: t3}".to_owned(),
        "backup:".to_owned(),
        "  endpoint: https://s3.unreachable.invalid".to_owned(),
        "  region: auto".to_owned(),
        "  bucket: bkt".to_owned(),
        "  access_key_id: ${BK_KEY}".to_owned(),
        "  secret_access_key: ${BK_SECRET}".to_owned(),
        format!("  age_recipient: {recipient}"),
        String::new(),
    ]
    .join("\n");
    std::fs::write(home.join("instrukt.yaml"), yaml).unwrap();
    std::fs::write(home.join("secrets.env"), "BK_KEY=ak\nBK_SECRET=sk\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(
            home.join("secrets.env"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }

    let never = status(&env, env.home());
    assert_eq!(never["backup"]["standing"], "never_run");
    assert_eq!(never["backup"]["admitted"], true);

    let state_file = home.join("state/backup-state.json");
    std::fs::write(
        &state_file,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-06T03:00:00Z","last_outcome":"ok","last_success_at":"2030-01-06T03:00:00Z","last_generation":"m1/gen1.tar.zst.age","last_error":null}"#,
    )
    .unwrap();
    let ok_rep = status(&env, env.home());
    assert_eq!(ok_rep["backup"]["standing"], "ok");
    assert_eq!(ok_rep["backup"]["stale"], false);
    assert_eq!(ok_rep["backup"]["last_generation"], "m1/gen1.tar.zst.age");

    env.set_env("INSTRUKT_NOW", "2030-01-07T15:00:01Z");
    let stale_rep = status(&env, env.home());
    assert_eq!(stale_rep["backup"]["standing"], "stale");
    assert_eq!(stale_rep["backup"]["stale"], true);
    assert_eq!(stale_rep["backup"]["admitted"], true);

    std::fs::write(
        &state_file,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-07T15:00:00Z","last_outcome":"failed","last_success_at":"2030-01-06T03:00:00Z","last_generation":"m1/gen1.tar.zst.age","last_error":"storage failed: <redacted>"}"#,
    )
    .unwrap();
    let fail_rep = status(&env, env.home());
    assert_eq!(fail_rep["backup"]["standing"], "failed");
    assert_eq!(fail_rep["backup"]["stale"], true);
    assert_eq!(
        fail_rep["backup"]["last_error"],
        "storage failed: <redacted>"
    );

    std::fs::write(&state_file, "not-valid-json{").unwrap();
    let broken = env.run(env.home(), ["status", "--json"]).failure();
    let broken_json: serde_json::Value =
        serde_json::from_slice(&broken.get_output().stdout).unwrap();
    assert!(
        broken_json["backup"]["errors"]
            .as_array()
            .is_some_and(|errs| !errs.is_empty()),
        "{broken_json}"
    );
    assert!(broken_json["machine"].is_object());
    assert!(broken_json["runtime"].is_object());
}

// spec: project/instrukt/spec/feature/publication/instrukt-status UC-IS6
#[test]
fn status_reports_local_self_update_standing_without_network_or_mutation() {
    use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, ReleaseChannel};
    use instrukt_core::interfaces::{UpdateAssessment, UpdateStandingStatus};

    let env = TestEnv::new();
    let fake = env.with_fake_github();
    let home = env.instrukt_home();
    std::fs::create_dir_all(home.join("state")).unwrap();

    // Fresh global config (default stable, no bookkeeping): never_checked, zero writes, zero HTTP.
    let before = filesystem(env.home());
    let fresh = status(&env, env.home());
    assert_eq!(
        fresh["self_update"]["channel"],
        ReleaseChannel::Stable.as_str()
    );
    assert_eq!(
        fresh["self_update"]["active_release"],
        instrukt_core::BUILD_VERSION
    );
    assert_eq!(
        fresh["self_update"]["standing"],
        UpdateStandingStatus::NeverChecked.as_str()
    );
    assert_eq!(
        fresh["self_update"]["assessment"],
        UpdateAssessment::NotAssessed.as_str()
    );
    assert!(fresh["self_update"]["held_release"].is_null());
    assert_eq!(fresh["self_update"]["errors"], serde_json::json!([]));
    assert_eq!(before, filesystem(env.home()));
    assert!(fake.requests().unwrap().is_empty());

    // Configured edge + healthy local bookkeeping renders verbatim in JSON and text.
    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: {}\ngithub:\n  api_url: {}\n",
        ReleaseChannel::Edge.as_str(),
        fake.url()
    );
    std::fs::write(home.join("instrukt.yaml"), global_yaml).unwrap();
    let state_file = home.join("state/self-update.json");
    std::fs::write(
        &state_file,
        serde_json::json!({
            "schema_version": 1,
            "last_checked_at": "2030-01-06T03:00:00Z",
            "last_success_at": "2030-01-06T03:00:00Z",
            "last_assessed_at": "2030-01-06T03:00:00Z",
            "assessed_release": instrukt_core::BUILD_VERSION,
            "last_outcome": "ok",
            "assessment": "healthy",
        })
        .to_string(),
    )
    .unwrap();
    let healthy = status(&env, env.home());
    assert_eq!(
        healthy["self_update"]["channel"],
        ReleaseChannel::Edge.as_str()
    );
    assert_eq!(
        healthy["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        healthy["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert_eq!(
        healthy["self_update"]["assessed_release"],
        instrukt_core::BUILD_VERSION
    );
    // Human text mode also succeeds and remains strictly offline.
    env.run(env.home(), ["status"]).success();
    assert!(fake.requests().unwrap().is_empty());

    // Held breaking release on stable renders held_release details verbatim.
    let stable_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: {}\ngithub:\n  api_url: {}\n",
        ReleaseChannel::Stable.as_str(),
        fake.url()
    );
    let mut pkg_parts = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|s| s.parse::<u64>().unwrap());
    let (pkg_major, pkg_minor) = (pkg_parts.next().unwrap(), pkg_parts.next().unwrap());
    let held_version = if pkg_major == 0 {
        format!("0.{}.0", pkg_minor + 1)
    } else {
        format!("{}.0.0", pkg_major + 1)
    };
    let held_tag = format!("v{held_version}");
    std::fs::write(home.join("instrukt.yaml"), stable_yaml).unwrap();
    std::fs::write(
        &state_file,
        serde_json::json!({
            "schema_version": 1,
            "last_checked_at": "2030-01-06T04:00:00Z",
            "held_release": {
                "version": held_version,
                "tag": held_tag,
                "release_url": format!("https://github.com/InstruktAI/instrukt/releases/tag/{held_tag}"),
                "detected_at": "2030-01-06T04:00:00Z"
            }
        })
        .to_string(),
    )
    .unwrap();
    let held = status(&env, env.home());
    assert_eq!(
        held["self_update"]["standing"],
        UpdateStandingStatus::Held.as_str()
    );
    assert_eq!(held["self_update"]["held_release"]["version"], held_version);
    assert_eq!(held["self_update"]["held_release"]["tag"], held_tag);
    assert!(fake.requests().unwrap().is_empty());

    // Malformed bookkeeping fails status with structured error while sibling sections stay intact.
    std::fs::write(&state_file, "{not-valid-json").unwrap();
    let broken = env.run(env.home(), ["status", "--json"]).failure();
    let broken_json: serde_json::Value =
        serde_json::from_slice(&broken.get_output().stdout).unwrap();
    assert!(broken_json["self_update"]["standing"].is_null());
    assert!(
        broken_json["self_update"]["errors"]
            .as_array()
            .is_some_and(|errs| !errs.is_empty()),
        "{broken_json}"
    );
    assert!(broken_json["machine"].is_object());
    assert!(broken_json["runtime"].is_object());
    assert!(fake.requests().unwrap().is_empty());
}

#[test]
fn status_reports_local_outside_calls_standing_and_degrades_on_corrupt_state_db() {
    use instrukt_core::home::{Home, Opening};
    use instrukt_outside::{AllowanceMark, CallBucket, MeterSnapshot};
    use instrukt_runner::outside_calls::record_handover;

    let mut env = TestEnv::new();
    env.set_env("INSTRUKT_NOW", "2030-01-06T12:30:00Z");
    let now: jiff::Timestamp = "2030-01-06T12:30:00Z".parse().unwrap();

    // Fresh home with no state DB: empty standing, zero writes.
    let before = filesystem(env.home());
    let fresh = status(&env, env.home());
    assert_eq!(fresh["outside_calls"]["services"], serde_json::json!([]));
    assert_eq!(
        fresh["outside_calls"]["nearing_allowances"],
        serde_json::json!([])
    );
    assert_eq!(fresh["outside_calls"]["errors"], serde_json::json!([]));
    assert_eq!(before, filesystem(env.home()));

    // Populated state DB renders per-service/per-caller charged & uncharged counts and nearing allowance.
    let home = Home::at_user_home(env.home().to_path_buf()).opened(Opening::Write);
    std::fs::create_dir_all(home.state_dir()).unwrap();
    record_handover(
        &home,
        MeterSnapshot {
            counts: vec![
                CallBucket {
                    hour_utc: "2030-01-06T12:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: true,
                    count: 5,
                },
                CallBucket {
                    hour_utc: "2030-01-06T12:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: false,
                    count: 11,
                },
            ],
            allowances: vec![AllowanceMark {
                service: "github".into(),
                scope: "https://api.github.com".into(),
                resource: "core".into(),
                reset_at: "2030-01-06T13:00:00Z".into(),
                limit_total: 5000,
                remaining: 750,
                trigger_caller: "runner.ci".into(),
                marked_at: "2030-01-06T12:30:00Z".into(),
            }],
        },
        now,
    );

    let populated = status(&env, env.home());
    assert_eq!(
        populated["outside_calls"]["services"][0]["service"],
        "github"
    );
    assert_eq!(
        populated["outside_calls"]["services"][0]["last_hour_charged"],
        5
    );
    assert_eq!(
        populated["outside_calls"]["services"][0]["last_hour_uncharged"],
        11
    );
    assert_eq!(
        populated["outside_calls"]["services"][0]["top_callers"][0]["caller"],
        "runner.ci"
    );
    assert_eq!(
        populated["outside_calls"]["nearing_allowances"][0]["remaining"],
        750
    );
    assert_eq!(populated["outside_calls"]["errors"], serde_json::json!([]));
    env.run(env.home(), ["status"]).success();

    // Corrupt state DB surfaces a structured error on `outside_calls` while sibling sections stay intact.
    std::fs::write(home.state_db_file(), b"not-a-sqlite-db").unwrap();
    let broken = env.run(env.home(), ["status", "--json"]).failure();
    let broken_json: serde_json::Value =
        serde_json::from_slice(&broken.get_output().stdout).unwrap();
    assert!(
        broken_json["outside_calls"]["errors"]
            .as_array()
            .is_some_and(|errs| !errs.is_empty()),
        "{broken_json}"
    );
    assert!(broken_json["machine"].is_object());
    assert!(broken_json["runtime"].is_object());
}

#[test]
fn status_reports_a_refused_work_tree_at_the_recorded_checkout() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &repo);
    let subdir = repo.path().join("docs/domain/ideas");
    // Standing inside a healthy repository's .git directory stays outside a working tree.
    let in_git_dir = status(&env, &repo.path().join(".git"));
    assert!(in_git_dir["repository"].is_null());

    repo.git(["config", "core.bare", "true"]);

    for dir in [repo.path(), subdir.as_path()] {
        let failed = env.run(dir, ["status", "--json"]).failure();
        let report: serde_json::Value =
            serde_json::from_slice(&failed.get_output().stdout).unwrap();
        let errors = report["repository"]["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["path"], repo.path().display().to_string());
        insta::allow_duplicates! {
            insta::assert_snapshot!(
                errors[0]["reason"].as_str().unwrap(),
                @"git found a repository here but refused working-tree discovery"
            );
        }
        assert!(report["repository"].get("path").is_none());
        assert!(report["repository"].get("main_ahead").is_none());
        assert!(report["modules"]["todos"]["enabled"].is_null());
        assert_eq!(report["instrukt"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(report["machine"].is_object());
        assert!(report["runtime"].is_object());
        assert_eq!(report["published"][0]["owner"], "demo");
        env.run(dir, ["status"]).failure();
    }

    // A stale record for a directory that is no longer a Git repository stays outside Git.
    std::fs::remove_dir_all(repo.path().join(".git")).unwrap();
    for dir in [repo.path(), subdir.as_path()] {
        let outside = status(&env, dir);
        assert!(outside["repository"].is_null());
    }
}
