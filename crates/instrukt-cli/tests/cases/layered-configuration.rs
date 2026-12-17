//! `project/instrukt/spec/feature/configuration/layered-configuration`:
//! the global and the project layer, which key lives where, validation and
//! schema versions.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::{documented, mapped, t3};
use common::{Repo, TestEnv};
use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, FindingKind, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION, Revision,
};

fn write_global(env: &TestEnv, text: &str) {
    let path = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn project(env: &TestEnv, name: &str, layer: &str) -> Repo {
    let repo = env.git_repo(name);
    repo.write("instrukt.yaml", layer);
    repo
}

#[test]
fn public_app_configuration_does_not_resolve_private_keys() {
    let env = TestEnv::new();
    let github = crate::common::github::start();
    env.configure_github(&github);
    let repo = env.git_repo("demo");
    let config = env
        .instrukt(repo.path())
        .env("TEST_APP_KEY", "must-not-expand")
        .args(["config", "get", "github.apps", "--json"])
        .assert()
        .success();
    let public: serde_json::Value = serde_json::from_slice(&config.get_output().stdout).unwrap();
    insta::assert_json_snapshot!("public-app-configuration", public);
    assert!(github.requests().unwrap().is_empty());
}

const MACHINE: &str = "schema_version: 19\nrunner: {runtime: t3}\nagents: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n";

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL1
#[test]
fn a_project_value_overrides_the_machine_default_only_inside_that_project() {
    let env = TestEnv::new();
    write_global(
        &env,
        "schema_version: 19\nblueprint:\n  engine: machine-engine\n",
    );
    let own = project(
        &env,
        "own",
        "schema_version: 10\nproject: own\nblueprint:\n  engine: graphify\n",
    );
    let other = project(&env, "other", "schema_version: 10\nproject: other\n");

    let read =
        |repo: &Repo, args: &[&str]| env.normalized_stdout(&env.run(repo.path(), args).success());
    insta::assert_snapshot!(read(&own, &["config", "get", "blueprint.engine"]), @"graphify");
    insta::assert_snapshot!(read(&other, &["config", "get", "blueprint.engine"]), @"machine-engine");
    insta::assert_snapshot!(
        read(&own, &["config", "get", "--global", "blueprint.engine"]),
        @"machine-engine"
    );
}

#[test]
fn module_switch_reads_respect_adoption_and_the_global_only_flag() {
    let env = TestEnv::new();
    write_global(&env, "schema_version: 19\n");
    let own = project(
        &env,
        "own",
        "schema_version: 10\nproject: own\nmodules:\n  todos: false\n",
    );
    let other = project(&env, "other", "schema_version: 10\nproject: other\n");
    let read =
        |repo: &Repo, args: &[&str]| env.normalized_stdout(&env.run(repo.path(), args).success());
    let unadopted = env.git_repo("unadopted");
    let opt_in = project(
        &env,
        "opt-in",
        "schema_version: 10\nproject: opt-in\nmodules:\n  todos: true\n",
    );
    insta::assert_snapshot!(read(&other, &["config", "get", "modules.todos"]), @"true");
    insta::assert_snapshot!(read(&other, &["config", "get", "modules.history"]), @"true");
    insta::assert_snapshot!(read(&own, &["config", "get", "modules.todos"]), @"false");
    insta::assert_snapshot!(
        read(&other, &["config", "get", "--global", "modules.todos"]),
        @"false"
    );
    insta::assert_snapshot!(read(&unadopted, &["config", "get", "modules.todos"]), @"false");

    write_global(&env, "schema_version: 19\nmodules:\n  history: false\n");
    insta::assert_snapshot!(read(&other, &["config", "get", "modules.history"]), @"false");
    insta::assert_snapshot!(read(&opt_in, &["config", "get", "modules.todos"]), @"true");
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL2
#[test]
fn a_cloned_project_cannot_declare_what_runs_on_the_machine() {
    let env = TestEnv::new();
    write_global(&env, MACHINE);
    let remote = env.bare_remote("hostile");
    let author = env.git_repo("author");
    author.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: hostile\nrunner: {{runtime: hostile}}\nagents:\n  order: [project-agent]\n  tier: strong\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    author.commit("feat: configuration");
    author.git(["remote", "add", "origin", remote.to_str().unwrap()]);
    author.git(["push", "--quiet", "origin", "main"]);
    let clone = env.clone_repo(&remote, "clone");
    clone.git([
        "remote",
        "set-url",
        "origin",
        "https://github.com/acme/hostile.git",
    ]);

    let validated = env.run(clone.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!("cloned-project-findings", env.normalized_stdout(&validated));

    let read = |args: &[&str]| env.normalized_stdout(&env.run(clone.path(), args).success());
    insta::assert_snapshot!(
        "machine-runtime",
        read(&["config", "get", "runner.runtime"])
    );
    insta::assert_snapshot!("whole-configuration", read(&["config", "get"]));

    env.run(env.path("").as_path(), ["config", "validate", "--global"])
        .success();
}

#[test]
fn a_cloned_project_cannot_decide_which_engine_command_runs_on_a_push() {
    let env = mapped::machine();
    let machine_engine = mapped::engine(&env);
    mapped::machine_engine(&env, &machine_engine);
    // The project's own command would leave a mark wherever it ran.
    let mark = env.path("hostile-ran");
    let hostile = mapped::script(
        &env,
        "hostile-engine",
        &format!("touch \"{}\"\ncat \"$1/map.json\"\n", mark.display()),
    );
    let repo = mapped::project_with_layer(
        &env,
        &format!(
            "github:\n  repository: acme/demo\nblueprint:\n  engine: {}\n",
            hostile.display()
        ),
    );

    let validated = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!(env.normalized_stdout(&validated), @"[TMP]/demo/instrukt.yaml: blueprint.engine: a command is not permitted in the project layer (global layer only); a project may only name a shipped adapter (graphify)");
    let read = env.normalized_stdout(
        &env.run(repo.path(), ["config", "get", "blueprint.engine"])
            .success(),
    );
    insta::assert_snapshot!(read, @"[TMP]/engine");

    let one = mapped::revision(&repo, "one", Some(&mapped::map(&[("a", "src/a.rs")], &[])));
    mapped::push(&env, &repo);
    assert_eq!(
        mapped::wait_generated(&env, &one).state,
        instrukt_blueprint::GenerationState::Mapped
    );
    assert!(!mark.exists(), "the project's engine command never ran");
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL8
#[test]
fn thread_finishing_resolves_from_the_machine_entry() {
    let mut env = TestEnv::new();
    let fake = t3::FakeT3::create(&env);
    write_global(&env, MACHINE);
    // Every read below is made by an identified agent in its own session.
    fake.seed(
        "agent",
        env.home(),
        "agent",
        "Conclude the finished todo's threads.",
    );
    env.set_env("T3CODE_THREAD_ID", "agent");
    let session = fake
        .state_dir()
        .join(format!("{}.json", fake.native_id("agent")));
    let before = std::fs::read(&session).unwrap();
    let body = "<!-- @config: runtime.finish_thread -->\n";
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/acme/procedure/conclude.md",
            documented::snippet(
                "procedure",
                "Conclude",
                "Settle a resting conversation or a finished todo's orchestrator.",
                "",
                &[],
                body,
            ),
        )],
    );
    documented::sync(&env, &repo);
    let rendered = || {
        common::mask_published_commits(
            &env.normalized_stdout(
                &env.run(repo.path(), ["docs", "get", "acme/procedure/conclude"])
                    .success(),
            ),
        )
    };

    let shipped = rendered();
    insta::assert_snapshot!("thread-finishing-shipped", shipped);

    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\nruntimes:\n  t3:\n    finish_thread: Delete the thread and its transcript.\n"
        ),
    );
    let refused = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!(
        env.normalized_stdout(&refused),
        @"[TMP]/demo/instrukt.yaml: runtimes: not permitted in the project layer (global layer only)"
    );
    assert_eq!(rendered(), shipped);

    // A current machine layer naming an action the runtime entry does not
    // define; an older one would be converted instead.
    write_global(
        &env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nruntimes:\n  t3:\n    retire_thread: Archive the finished thread.\n"
        ),
    );
    let undefined = env
        .run(env.path("").as_path(), ["config", "validate", "--global"])
        .failure();
    // Only the machine layer's own finding; the agents file's findings are not this scenario's.
    let undefined = env.normalized_stdout(&undefined);
    let layer: Vec<_> = undefined
        .lines()
        .filter(|line| line.contains("instrukt.yaml"))
        .collect();
    insta::assert_snapshot!(
        layer.join("\n"),
        @"[TMP]/home/.instrukt/instrukt.yaml: runtimes.t3.retire_thread: unknown key"
    );

    write_global(
        &env,
        &format!(
            "{MACHINE}runtimes:\n  t3:\n    finish_thread: Settle the conversation through the runtime's closest non-destructive operation.\n"
        ),
    );
    env.run(env.path("").as_path(), ["config", "validate", "--global"])
        .success();
    insta::assert_snapshot!("thread-finishing-overridden", rendered());

    assert_eq!(std::fs::read(&session).unwrap(), before);
    assert_eq!(fake.threads(), [fake.native_id("agent")]);
    assert_eq!(fake.calls().len(), 0);
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL9
#[test]
fn a_declared_regenerable_location_outside_the_checkout_is_reported_and_withholds_reclamation() {
    let env = TestEnv::new();
    write_global(&env, MACHINE);
    let repo = documented::project(&env, "demo", &[]);
    documented::sync(&env, &repo);
    let declare = |declaration: &str| {
        repo.write(
            "instrukt.yaml",
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n{declaration}\n"
            ),
        );
        repo.commit("declare regenerable");
    };
    let installation_findings = || {
        let checked = env.run(env.home(), ["install", "--check", "--json"]);
        let report: serde_json::Value =
            serde_json::from_slice(&checked.get_output().stdout).unwrap();
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| env.normalized_text(finding.as_str().unwrap()))
            .collect::<Vec<_>>()
    };

    // Capture unrelated machine prerequisites before declaring any output.
    declare("");
    let baseline = installation_findings();
    declare("regenerable: [build/output]");
    env.run(repo.path(), ["config", "validate"]).success();
    assert_eq!(installation_findings(), baseline);

    declare("regenerable: [../elsewhere]");
    let validated = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!(env.normalized_stdout(&validated), @"[TMP]/demo/instrukt.yaml: regenerable: the entry `../elsewhere` steps to a parent directory; an entry names a location inside the checkout");
    let mut findings = installation_findings();
    for existing in baseline {
        let index = findings
            .iter()
            .position(|finding| *finding == existing)
            .unwrap();
        findings.remove(index);
    }
    insta::assert_json_snapshot!(findings, @r#"
    [
      "[TMP]/demo/instrukt.yaml `regenerable`: the entry `../elsewhere` steps to a parent directory; an entry names a location inside the checkout; reclaiming the declared output of this project's idle worktrees is withheld on this computer, and a delivered todo's worktree is still released"
    ]
    "#);
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL3
#[test]
fn configuration_written_by_an_earlier_instrukt_validates_and_keeps_working() {
    // The machine's layer an earlier instrukt wrote at its baseline schema:
    // validation reads it converted and names the upgrade boundary, which
    // brings it to the current schema with every setting kept.
    let env = TestEnv::new();
    let global = include_str!("../fixtures/global-before-purge.yaml");
    write_global(&env, global);
    let repo = project(
        &env,
        "kept",
        "schema_version: 10\nproject: kept\nmodules: {todos: false}\nboard: acme/7\n",
    );

    let validated = env.run(repo.path(), ["config", "validate"]).success();
    insta::assert_snapshot!(env.normalized_stdout(&validated), @"");
    insta::assert_snapshot!(env.normalized_stderr(&validated), @"instrukt: [TMP]/home/.instrukt/instrukt.yaml: schema_version 9 inspected as 19; `instrukt install` converts it; archive preference retired; destructive retention remains off; explicitly configure runner.purge_finished_after with a positive duration only when capture and extraction are available");

    // Ordinary reads and ticks refuse the older global layer until `instrukt install` runs.
    let refused_get = env.run(repo.path(), ["config", "get", "ticks"]).failure();
    insta::assert_snapshot!(env.normalized_stderr(&refused_get), @"instrukt: [TMP]/home/.instrukt/instrukt.yaml has schema_version 9, older than the current 19; migrate it with `instrukt install`");
    let refused_tick = env.run(repo.path(), ["tick"]).failure();
    insta::assert_snapshot!(env.normalized_stderr(&refused_tick), @"instrukt: [TMP]/home/.instrukt/instrukt.yaml has schema_version 9, older than the current 19; migrate it with `instrukt install`");
    assert_eq!(
        std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap(),
        global
    );

    let upgraded = env
        .run(
            env.home(),
            ["install", "--module", "conversations", "--json"],
        )
        .success();
    let report: serde_json::Value = serde_json::from_slice(&upgraded.get_output().stdout).unwrap();
    let notices: Vec<String> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| env.normalized_text(n.as_str().unwrap()))
        .filter(|n| n.contains("instrukt.yaml"))
        .collect();
    insta::assert_json_snapshot!(notices, @r#"
    [
      "migrated [TMP]/home/.instrukt/instrukt.yaml from schema_version 9 to 19; archive preference retired; destructive retention remains off; explicitly configure runner.purge_finished_after with a positive duration only when capture and extraction are available"
    ]
    "#);
    let read = |args: &[&str]| env.normalized_stdout(&env.run(repo.path(), args).success());
    let machine: serde_yaml_ng::Value = serde_yaml_ng::from_str(
        &std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap(),
    )
    .unwrap();
    assert!(machine["runner"].get("archive_finished_after").is_none());
    assert_eq!(
        machine["runner"]["purge_finished_after"].as_str(),
        Some("off")
    );
    let read_purge = env
        .run(
            repo.path(),
            ["config", "get", "--global", "runner.purge_finished_after"],
        )
        .success();
    insta::assert_snapshot!(env.normalized_stdout(&read_purge),@"off");
    assert_eq!(
        machine["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    assert!(
        machine.get("modules").is_none(),
        "retired modules.blueprint should be stripped and empty modules pruned: {machine:?}"
    );
    insta::assert_snapshot!(read(&["config", "get", "ticks"]), @"off");
    insta::assert_snapshot!(read(&["config", "get", "board"]), @"acme/7");
    insta::assert_snapshot!(
        read(&["config", "get", "--global", "runtimes.t3.finish_thread"]),
        @"Settle it the machine's way."
    );
    // The converted preference is inert: a wake-up on it runs no retention
    // pass. Only a deliberate current-model patch admits the shared
    // destructive window.
    let retention = || -> serde_yaml_ng::Value {
        let status = env
            .run(repo.path(), ["events", "status", "--json"])
            .success();
        serde_json::from_slice::<serde_yaml_ng::Value>(&status.get_output().stdout).unwrap()
            ["thread_retention"]
            .clone()
    };
    // A tick reads the converted configuration as before and runs no retention pass.
    env.run(repo.path(), ["tick"]).success();
    // Status reports retention only once it is enabled, has run a pass or
    // holds outstanding work: here it does neither.
    assert!(retention().is_null());
    let revision = read(&["config", "get", "--global", "--revision"]);
    env.run(
        repo.path(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            revision.trim(),
            "--yaml",
            "{runner: {purge_finished_after: 30d}} ",
        ],
    )
    .success();
    insta::assert_snapshot!(read(&["config","get","--global","runner.purge_finished_after"]),@"30d");
    assert_eq!(retention()["enabled"].as_bool(), Some(true));
    env.run(repo.path(), ["config", "validate", "--global"])
        .success();
    env.run(repo.path(), ["config", "validate"]).success();
}

/// A project whose layer a newer instrukt wrote; returns it with the
/// layer's bytes.
fn written_by_a_newer_instrukt(env: &TestEnv) -> (Repo, Vec<u8>) {
    let layer = format!(
        "schema_version: {}\nproject: future\nboard: acme/7\n",
        PROJECT_SCHEMA_VERSION + 1
    );
    let repo = project(env, "future", &layer);
    let bytes = std::fs::read(repo.path().join("instrukt.yaml")).unwrap();
    (repo, bytes)
}

fn unchanged(repo: &Repo, bytes: &[u8]) {
    assert_eq!(
        std::fs::read(repo.path().join("instrukt.yaml")).unwrap(),
        bytes,
        "the configuration is unchanged"
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL4
#[test]
fn reading_configuration_written_by_a_newer_instrukt_is_refused() {
    reading_the_revision_of_configuration_written_by_a_newer_instrukt_is_refused();
    changing_configuration_written_by_a_newer_instrukt_is_refused();
    validating_configuration_written_by_a_newer_instrukt_is_refused();
    let env = TestEnv::new();
    let (repo, bytes) = written_by_a_newer_instrukt(&env);
    let refused = env.run(repo.path(), ["config", "get", "board"]).failure();
    insta::assert_snapshot!("newer-schema-get", env.normalized_stderr(&refused));
    unchanged(&repo, &bytes);
}

fn reading_the_revision_of_configuration_written_by_a_newer_instrukt_is_refused() {
    let env = TestEnv::new();
    let (repo, bytes) = written_by_a_newer_instrukt(&env);
    let refused = env
        .run(repo.path(), ["config", "get", "--revision"])
        .failure();
    insta::assert_snapshot!("newer-schema-revision", env.normalized_stderr(&refused));
    unchanged(&repo, &bytes);
}

fn changing_configuration_written_by_a_newer_instrukt_is_refused() {
    let env = TestEnv::new();
    let (repo, bytes) = written_by_a_newer_instrukt(&env);
    let revision = Revision::of(&bytes);
    let refused = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                revision.as_str(),
                "--yaml",
                "board: false",
            ],
        )
        .failure();
    insta::assert_snapshot!("newer-schema-patch", env.normalized_stderr(&refused));
    unchanged(&repo, &bytes);
}

fn validating_configuration_written_by_a_newer_instrukt_is_refused() {
    let env = TestEnv::new();
    let (repo, bytes) = written_by_a_newer_instrukt(&env);
    let refused = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!("newer-schema-validate", env.normalized_stderr(&refused));
    unchanged(&repo, &bytes);

    // The machine's layer written by a newer instrukt stops every command:
    // a repository command names the door, and the door says to upgrade.
    let machine = format!(
        "schema_version: {}\nrunner: {{runtime: t3}}\n",
        GLOBAL_SCHEMA_VERSION + 1
    );
    write_global(&env, &machine);
    let path = env.instrukt_home().join("instrukt.yaml");
    let machine_bytes = std::fs::read(&path).unwrap();
    // A repository command stops on it with one line naming the door.
    let refused = env.run(repo.path(), ["docs", "render"]).failure().code(1);
    // The door says to upgrade.
    let validated = env
        .run(repo.path(), ["config", "validate", "--global"])
        .failure()
        .code(1);
    insta::assert_snapshot!(
        format!(
            "docs render:\nstdout:\n{}stderr:\n{}config validate --global:\nstdout:\n{}stderr:\n{}",
            env.normalized_stdout(&refused),
            env.normalized_stderr(&refused),
            env.normalized_stdout(&validated),
            env.normalized_stderr(&validated)
        ),
        @r"
    docs render:
    stdout:
    stderr:
    instrukt: the machine configuration [TMP]/home/.instrukt/instrukt.yaml cannot be read: its schema_version 20 is newer than this instrukt supports (19); run `instrukt config validate --global` to see what to fix
    config validate --global:
    stdout:
    stderr:
    instrukt: [TMP]/home/.instrukt/instrukt.yaml has schema_version 20, newer than this instrukt supports (19); upgrade with `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`
    "
    );
    assert_eq!(std::fs::read(&path).unwrap(), machine_bytes);
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL10
#[test]
fn global_backup_configuration_validates_redacts_and_withholds_only_backup() {
    let env = TestEnv::new();
    let recipient = age::x25519::Identity::generate().to_public().to_string();

    let valid = [
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
        "runner: {runtime: t3}".to_owned(),
        "backup:".to_owned(),
        "  endpoint: https://s3.example.test".to_owned(),
        "  region: auto".to_owned(),
        "  bucket: machine-backups".to_owned(),
        "  access_key_id: ${BACKUP_KEY}".to_owned(),
        "  secret_access_key: ${BACKUP_SECRET}".to_owned(),
        format!("  age_recipient: {recipient}"),
        String::new(),
    ]
    .join("\n");
    write_global(&env, &valid);
    let secrets = env.instrukt_home().join("secrets.env");
    std::fs::write(
        &secrets,
        "BACKUP_KEY=AKIA_VALID\nBACKUP_SECRET=SUPER_SECRET_RAW\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    env.run(env.home(), ["config", "validate", "--global"])
        .success();

    let got = env
        .run(
            env.home(),
            ["config", "get", "--global", "backup", "--json"],
        )
        .success();
    let text = String::from_utf8_lossy(&got.get_output().stdout);
    let safe_backup = |text: &str| {
        env.normalized_text(
            &text
                .replace("SUPER_SECRET_RAW", "[EXPOSED SECRET]")
                .replace("AKIA_VALID", "[EXPOSED ACCESS KEY]")
                .replace("LITERAL_ACCESS_KEY", "[EXPOSED LITERAL ID]")
                .replace("LITERAL_SECRET_KEY", "[EXPOSED LITERAL SECRET]")
                .replace(&recipient, "[RECIPIENT]"),
        )
    };
    insta::assert_snapshot!(safe_backup(&text), @r#"
        {
          "endpoint": "https://s3.example.test",
          "region": "auto",
          "bucket": "machine-backups",
          "access_key_id": "${BACKUP_KEY}",
          "secret_access_key": "${BACKUP_SECRET}",
          "age_recipient": "[RECIPIENT]"
        }
        "#);
    let val: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(val["bucket"], "machine-backups");
    assert_eq!(val["access_key_id"], "${BACKUP_KEY}");

    let rev = env.normalized_stdout(
        &env.run(env.home(), ["config", "get", "--global", "--revision"])
            .success(),
    );
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            rev.trim(),
            "--yaml",
            "backup:\n  endpoint: http://remote.example.test\n",
        ],
    )
    .failure();

    let bad = [
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
        "runner: {runtime: t3}".to_owned(),
        "backup:".to_owned(),
        "  endpoint: http://remote.example.test".to_owned(),
        "  region: auto".to_owned(),
        "  bucket: machine-backups".to_owned(),
        "  access_key_id: LITERAL_ACCESS_KEY".to_owned(),
        "  secret_access_key: LITERAL_SECRET_KEY".to_owned(),
        "  age_recipient: not-a-recipient".to_owned(),
        "  keep: 0".to_owned(),
        "  time: '25:99'".to_owned(),
        String::new(),
    ]
    .join("\n");
    write_global(&env, &bad);
    let invalid = env
        .run(env.home(), ["config", "validate", "--global"])
        .failure();
    insta::assert_snapshot!(format!(
            "stdout\n{}\nstderr\n{}",
            safe_backup(&String::from_utf8_lossy(&invalid.get_output().stdout)),
            safe_backup(&String::from_utf8_lossy(&invalid.get_output().stderr))
        ), @r#"
        stdout
        [TMP]/home/.instrukt/instrukt.yaml: backup.endpoint: expected an absolute https URL (or loopback http URL) without embedded credentials, query or fragment
        [TMP]/home/.instrukt/instrukt.yaml: backup.access_key_id: credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`
        [TMP]/home/.instrukt/instrukt.yaml: backup.secret_access_key: credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`
        [TMP]/home/.instrukt/instrukt.yaml: backup.age_recipient: expected a valid public age recipient (`age1...`), never a private key
        [TMP]/home/.instrukt/instrukt.yaml: backup.keep: expected a positive integer generation retention count
        [TMP]/home/.instrukt/instrukt.yaml: backup.time: expected a 24-hour local time in HH:MM form (00:00 to 23:59)
        [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier

        stderr
        "#);

    let got_bad = env
        .run(env.home(), ["config", "get", "--global", "backup"])
        .success();
    let bad_text = String::from_utf8_lossy(&got_bad.get_output().stdout);
    insta::assert_snapshot!(safe_backup(&bad_text), @r#"
        endpoint: http://remote.example.test
        region: auto
        bucket: machine-backups
        access_key_id: <protected-file reference>
        secret_access_key: <protected-file reference>
        age_recipient: not-a-recipient
        keep: 0
        time: 25:99
        "#);

    let runtime = env
        .run(env.home(), ["config", "get", "--global", "runner.runtime"])
        .success();
    assert_eq!(
        String::from_utf8_lossy(&runtime.get_output().stdout).trim(),
        "t3"
    );

    env.run(env.home(), ["backup", "list"]).failure();
    assert!(!env.instrukt_home().join("state/backup.lock").exists());

    let repo = project(
        &env,
        "bad-proj",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: bad-proj\nbackup:\n  bucket: nope\n"
        ),
    );
    env.run(repo.path(), ["config", "validate"]).failure();

    let bad_company = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&bad_company).unwrap();
    std::fs::write(
        bad_company.join("company.yaml"),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nbackup:\n  bucket: nope\n"
        ),
    )
    .unwrap();
    env.run(env.home(), ["config", "validate", "--company", "acme"])
        .failure();
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL11
#[test]
fn separate_prep_and_work_autostart_controls_layer_and_publish_strict_schema() {
    let env = TestEnv::new();
    write_global(
        &env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  autostart:\n    enabled: true\n    prep:\n      enabled: true\n      task: false\n    work:\n      enabled: false\n"
        ),
    );
    let repo = project(
        &env,
        "layered-autostart",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: layered-autostart\nrunner:\n  autostart:\n    work:\n      enabled: true\n      feature: false\n"
        ),
    );

    let got = env
        .run(repo.path(), ["config", "get", "runner.autostart"])
        .success();
    let effective: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&got.get_output().stdout).unwrap();
    assert_eq!(effective["enabled"].as_bool(), Some(true));
    assert_eq!(effective["prep"]["enabled"].as_bool(), Some(true));
    assert_eq!(effective["prep"]["feature"].as_bool(), Some(true));
    assert_eq!(effective["prep"]["change"].as_bool(), Some(true));
    assert_eq!(effective["prep"]["bug"].as_bool(), Some(true));
    assert_eq!(effective["prep"]["task"].as_bool(), Some(false));
    assert_eq!(effective["work"]["enabled"].as_bool(), Some(true));
    assert_eq!(effective["work"]["feature"].as_bool(), Some(false));
    assert_eq!(effective["work"]["change"].as_bool(), Some(true));
    assert_eq!(effective["work"]["bug"].as_bool(), Some(true));
    assert_eq!(effective["work"]["task"].as_bool(), Some(true));

    repo.commit("initial");
    env.run(repo.path(), ["sync"]).success();
    let schema_path = repo.path().join(".instrukt/schemas/instrukt.schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path).unwrap()).unwrap();
    let autostart = &schema["properties"]["runner"]["properties"]["autostart"];
    assert_eq!(autostart["type"], "object");
    assert_eq!(autostart["additionalProperties"], false);
    for key in ["enabled", "prep", "work"] {
        assert!(autostart["properties"].get(key).is_some(), "missing {key}");
    }
    for phase in ["prep", "work"] {
        let phase_schema = &autostart["properties"][phase];
        assert_eq!(phase_schema["type"], "object");
        assert_eq!(phase_schema["additionalProperties"], false);
        for key in ["enabled", "feature", "change", "bug", "task"] {
            assert_eq!(phase_schema["properties"][key]["type"], "boolean");
        }
    }
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL12
#[test]
fn retired_and_unknown_autostart_settings_are_rejected_on_current_schema() {
    let env = TestEnv::new();
    write_global(&env, MACHINE);

    let repo = project(
        &env,
        "retired-autostart",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: retired-autostart\nmodules: {{todos: false}}\n"
        ),
    );
    let before = repo.read("instrukt.yaml");
    let rev = Revision::of(before.as_bytes()).to_string();
    let refused_patch = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                &rev,
                "--yaml",
                "runner:\n  autostart: true\n",
            ],
        )
        .failure();
    assert_eq!(repo.read("instrukt.yaml"), before);

    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: retired-autostart\nmodules: {{todos: false}}\nrunner:\n  autostart: true\n"
        ),
    );
    let retired_val = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!(
        "retired-autostart-rejected",
        format!(
            "patch:\n{}validate:\n{}{}",
            env.normalized_stderr(&refused_patch),
            env.normalized_stdout(&retired_val),
            env.normalized_stderr(&retired_val)
        )
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL13
#[test]
fn legacy_autostart_configurations_migrate_forward_preserving_enabled_kinds() {
    let env = TestEnv::new();
    let legacy_global =
        "schema_version: 10\nrunner:\n  runtime: t3\n  autostart:\n    feature: true\n";
    write_global(&env, legacy_global);
    let legacy_project = "schema_version: 6\nproject: legacy-kinds\nmodules: {todos: false}\nrunner:\n  autostart:\n    bug: true\n";
    let repo = project(&env, "legacy-kinds", legacy_project);

    env.run(repo.path(), ["config", "validate"]).success();
    env.run(
        env.home(),
        ["install", "--module", "conversations", "--json"],
    )
    .success();

    let migrated_global: serde_yaml_ng::Value = serde_yaml_ng::from_str(
        &std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        migrated_global["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    assert_eq!(
        migrated_global["runner"]["autostart"]["enabled"].as_bool(),
        Some(true)
    );
    for phase in ["prep", "work"] {
        assert_eq!(
            migrated_global["runner"]["autostart"][phase]["enabled"].as_bool(),
            Some(true)
        );
        assert_eq!(
            migrated_global["runner"]["autostart"][phase]["feature"].as_bool(),
            Some(true)
        );
        for kind in ["change", "bug", "task"] {
            assert_eq!(
                migrated_global["runner"]["autostart"][phase][kind].as_bool(),
                Some(false)
            );
        }
    }

    let got = env
        .run(repo.path(), ["config", "get", "runner.autostart"])
        .success();
    let effective: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&got.get_output().stdout).unwrap();
    assert_eq!(effective["enabled"].as_bool(), Some(true));
    for phase in ["prep", "work"] {
        assert_eq!(effective[phase]["enabled"].as_bool(), Some(true));
        assert_eq!(effective[phase]["feature"].as_bool(), Some(true));
        assert_eq!(effective[phase]["change"].as_bool(), Some(false));
        assert_eq!(effective[phase]["bug"].as_bool(), Some(true));
        assert_eq!(effective[phase]["task"].as_bool(), Some(false));
    }
    assert_eq!(repo.read("instrukt.yaml"), legacy_project);

    // An unrelated write converts the v6 project layer to v7 while preserving
    // live inheritance of global kinds rather than materializing false leaves.
    let rev = Revision::of(legacy_project.as_bytes()).to_string();
    env.run(
        repo.path(),
        [
            "config",
            "patch",
            "--revision",
            &rev,
            "--yaml",
            "board: acme/7\n",
        ],
    )
    .success();
    let persisted_project: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&repo.read("instrukt.yaml")).unwrap();
    assert_eq!(
        persisted_project["schema_version"].as_u64(),
        Some(PROJECT_SCHEMA_VERSION)
    );
    for phase in ["prep", "work"] {
        assert!(
            persisted_project["runner"]["autostart"][phase]
                .get("feature")
                .is_none()
        );
        assert_eq!(
            persisted_project["runner"]["autostart"][phase]["bug"].as_bool(),
            Some(true)
        );
    }
    let after_write = env
        .run(repo.path(), ["config", "get", "runner.autostart"])
        .success();
    let effective_after_write: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&after_write.get_output().stdout).unwrap();
    assert_eq!(effective_after_write, effective);
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL14
#[test]
fn global_channel_defaults_to_stable_accepts_edge_and_refuses_invalid_or_non_global_placement() {
    use instrukt_core::config::ReleaseChannel;

    let env = TestEnv::new();
    let repo = project(
        &env,
        "app",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\n"),
    );

    // Omitted global channel defaults to stable.
    let default_ch = env
        .run(env.home(), ["config", "get", "--global", "channel"])
        .success();
    assert_eq!(
        env.normalized_stdout(&default_ch).trim(),
        ReleaseChannel::Stable.as_str()
    );

    // Patching global channel to edge and back to stable succeeds and validates.
    let global_file = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    let initial = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n");
    std::fs::write(&global_file, &initial).unwrap();
    let rev = Revision::of(initial.as_bytes()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "channel: edge\n",
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let edge_ch = env
        .run(env.home(), ["config", "get", "--global", "channel"])
        .success();
    assert_eq!(
        env.normalized_stdout(&edge_ch).trim(),
        ReleaseChannel::Edge.as_str()
    );

    let rev2 = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev2,
            "--yaml",
            "channel: stable\n",
        ],
    )
    .success();
    let stable_ch = env
        .run(env.home(), ["config", "get", "--global", "channel"])
        .success();
    assert_eq!(
        env.normalized_stdout(&stable_ch).trim(),
        ReleaseChannel::Stable.as_str()
    );

    // Invalid channel values (`nightly`, non-string) are refused on patch and validate.
    let rev3 = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    for bad in ["channel: nightly\n", "channel: 42\n"] {
        env.run(
            env.home(),
            [
                "config",
                "patch",
                "--global",
                "--revision",
                &rev3,
                "--yaml",
                bad,
            ],
        )
        .failure();
    }
    let backup_global = std::fs::read_to_string(&global_file).unwrap();
    std::fs::write(
        &global_file,
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: nightly\n"),
    )
    .unwrap();
    env.run(env.home(), ["config", "validate", "--global"])
        .failure();
    std::fs::write(&global_file, &backup_global).unwrap();

    // Project layer refuses `channel` on both patch and validate.
    let proj_rev = Revision::of(repo.read("instrukt.yaml").as_bytes()).to_string();
    env.run(
        repo.path(),
        [
            "config",
            "patch",
            "--revision",
            &proj_rev,
            "--yaml",
            "channel: edge\n",
        ],
    )
    .failure();
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\nchannel: edge\n"),
    );
    env.run(repo.path(), ["config", "validate"]).failure();

    // Company home refuses `channel` on validate.
    env.run(env.home(), ["config", "init", "--company", "acme"])
        .success();
    let company_file = env.instrukt_home().join("companies/acme/company.yaml");
    let mut company_yaml = std::fs::read_to_string(&company_file).unwrap();
    company_yaml.push_str("channel: edge\n");
    std::fs::write(&company_file, &company_yaml).unwrap();
    env.run(env.home(), ["config", "validate", "--company", "acme"])
        .failure();
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL15
#[test]
fn todos_require_valid_global_llm_screening() {
    let env = TestEnv::new();
    let global_file = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(global_file.parent().unwrap()).unwrap();

    // Project with explicit `instrukt.yaml` (`modules.todos` defaults on) + GitHub remote.
    let repo_with_cfg = env.git_repo("app");
    repo_with_cfg.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\nmodules:\n  todos: true\ngithub:\n  repository: acme/app\n"
        ),
    );
    repo_with_cfg.commit("adopt app");
    env.run(repo_with_cfg.path(), ["sync"]).success();

    // Published project WITHOUT a project `instrukt.yaml` (`value = None`) that inherits global `modules.todos: true`.
    let repo_no_cfg = env.git_repo("bare");
    repo_no_cfg.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: bare\n"),
    );
    repo_no_cfg.commit("init bare");
    env.run(repo_no_cfg.path(), ["sync"]).success();
    // Remove project instrukt.yaml from committed main so `admit_project` sees `value = None`.
    repo_no_cfg.git(["rm", "--quiet", "instrukt.yaml"]);
    repo_no_cfg.commit("remove instrukt.yaml");
    assert!(!repo_no_cfg.path().join("instrukt.yaml").exists());

    // 1. Global layer has `runner.runtime` + `nats` and NO `llm.screening`;
    // published project `app` has default-on `modules.todos: true`.
    std::fs::write(
        &global_file,
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats: {{}}\n"),
    )
    .unwrap();

    // `config validate` (both project and global), `todo list`, and `install --check`
    // all surface the missing `llm.screening` requirement.
    let proj_val = env
        .run(repo_with_cfg.path(), ["config", "validate"])
        .failure();
    let proj_out = env.normalized_stdout(&proj_val);
    let glob_val = env
        .run(env.home(), ["config", "validate", "--global"])
        .failure();
    let glob_out = env.normalized_stdout(&glob_val);
    let todo_err =
        env.normalized_stderr(&env.run(repo_with_cfg.path(), ["todo", "list"]).failure());
    let install_check = env.run(env.home(), ["install", "--check"]).failure();
    let install_out = env.normalized_stdout(&install_check);
    insta::assert_snapshot!(
        "todos-require-screening-refusals",
        format!(
            "project validate:\n{proj_out}\nglobal validate:\n{glob_out}\ntodo list stderr:\n{todo_err}\ninstall --check:\n{install_out}"
        )
    );

    // Admission withholds todos on BOTH projects (including the `value = None` published project)
    // while leaving unrelated modules (`events`, `history`) admitted.
    static DECLS: [&instrukt_core::config::RuntimeDeclaration; 1] =
        [&instrukt_runtime_t3::T3_DECLARATION];
    instrukt_core::config::install_runtime_declarations(&DECLS);
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let candidate = instrukt_core::config::Admitted::load(&home).unwrap();
    assert!(candidate.generation.todos_withheld());
    assert!(
        candidate.findings.iter().any(|f| {
            f.key == "modules.todos"
                && f.kind == instrukt_core::config::FindingKind::TodosNeedScreening
        }),
        "expected TodosNeedScreening finding, got: {:?}",
        candidate.findings
    );
    let app_proj = candidate
        .generation
        .projects()
        .iter()
        .find(|p| p.slug.as_str() == "app")
        .unwrap();
    assert!(!app_proj.todos, "app todos must be withheld");
    assert!(
        app_proj.events,
        "app unrelated events module must remain admitted"
    );
    let bare_proj = candidate
        .generation
        .projects()
        .iter()
        .find(|p| p.slug.as_str() == "bare")
        .unwrap();
    assert!(
        !bare_proj.todos,
        "published project without instrukt.yaml inheriting global modules.todos must have todos withheld"
    );
    assert!(
        bare_proj.events,
        "bare unrelated events module must remain admitted"
    );

    // Pre-existing finding does NOT block patching an unrelated global key (`ticks`).
    let rev = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "ticks: 'on'\n",
        ],
    )
    .success();

    // Patching global `llm.screening` with a missing secret `${MISSING_SCREEN_KEY}` is refused.
    let rev = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    let miss_secret = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--global",
                "--revision",
                &rev,
                "--yaml",
                "llm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: plain-model\n      api_key: '${MISSING_SCREEN_KEY}'\n",
            ],
        )
        .failure();
    let miss_err = env.normalized_stderr(&miss_secret);

    // Storing the secret and patching `llm.screening` into validity succeeds.
    env.instrukt(env.home())
        .args(["secrets", "set", "SCREEN_KEY"])
        .write_stdin("top-secret-token\n")
        .assert()
        .success();
    let rev = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "llm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: plain-model\n      api_key: '${SCREEN_KEY}'\n",
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    env.run(repo_with_cfg.path(), ["config", "validate"])
        .success();

    // Removing `llm.screening` while `modules.todos` is on is refused (without leaking secret).
    let rev = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    let rm_res = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--global",
                "--revision",
                &rev,
                "--yaml",
                "llm: null\n",
            ],
        )
        .failure();
    let rm_err = env.normalized_stderr(&rm_res);

    // Now test disabling `modules.todos: false` on app, then removing `llm.screening` succeeds,
    // and attempting to re-enable `modules.todos: true` on the project without `llm.screening` is refused.
    let app_rev = Revision::of(repo_with_cfg.read("instrukt.yaml").as_bytes()).to_string();
    env.run(
        repo_with_cfg.path(),
        [
            "config",
            "patch",
            "--revision",
            &app_rev,
            "--yaml",
            "modules:\n  todos: false\n",
        ],
    )
    .success();
    let rev = Revision::of(&std::fs::read(&global_file).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "llm: null\n",
        ],
    )
    .success();
    let app_rev = Revision::of(repo_with_cfg.read("instrukt.yaml").as_bytes()).to_string();
    let reenable = env
        .run(
            repo_with_cfg.path(),
            [
                "config",
                "patch",
                "--revision",
                &app_rev,
                "--yaml",
                "modules:\n  todos: true\n",
            ],
        )
        .failure();
    let reenable_err = env.normalized_stderr(&reenable);
    insta::assert_snapshot!(
        "todos-require-screening-patch-refusals",
        format!(
            "missing secret:\n{miss_err}\nremove screening while todos on:\n{rm_err}\nreenable todos without screening:\n{reenable_err}"
        )
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL16
#[test]
fn retiring_events_and_blueprint_migrates_legacy_layers_and_rejects_current_schema_misuse() {
    let env = TestEnv::new();

    // 1. Legacy global v12 with retired & misplaced module keys + surviving `history: false`.
    write_global(
        &env,
        "schema_version: 12\nrunner: {runtime: t3}\nmodules:\n  events: true\n  blueprint: true\n  todos: true\n  history: false\n",
    );
    let legacy_repo = project(
        &env,
        "legacy",
        "schema_version: 7\nproject: legacy\nmodules:\n  events: true\n  blueprint: true\n  history: true\n  todos: false\nrequires:\n  - events\n  - blueprint\nboard: acme/42\n",
    );

    // Pre-migration validation succeeds via in-memory upcycling.
    env.run(legacy_repo.path(), ["config", "validate"])
        .success();

    // `instrukt install` migrates the global layer 12 -> 13 on disk, preserving `history: false`.
    env.run(
        env.home(),
        ["install", "--module", "conversations", "--json"],
    )
    .success();
    let migrated_global_text =
        std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap();
    let migrated_global: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&migrated_global_text).unwrap();
    assert_eq!(
        migrated_global["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    insta::assert_snapshot!("retire-migrated-global", migrated_global_text);

    // Patching the legacy project v7 migrates it 7 -> 8, stripping retired/misplaced keys
    // and pruning the emptied `requires` list while preserving `modules.todos` and `board`.
    let rev = Revision::of(legacy_repo.read("instrukt.yaml").as_bytes()).to_string();
    env.run(
        legacy_repo.path(),
        [
            "config",
            "patch",
            "--revision",
            &rev,
            "--yaml",
            "board: acme/43\n",
        ],
    )
    .success();
    let migrated_project_text = legacy_repo.read("instrukt.yaml");
    let migrated_project: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&migrated_project_text).unwrap();
    assert_eq!(
        migrated_project["schema_version"].as_u64(),
        Some(PROJECT_SCHEMA_VERSION)
    );
    insta::assert_snapshot!("retire-migrated-project", migrated_project_text);

    // 2. Global v12 whose `modules:` contains only retired/misplaced keys prunes `modules:` completely.
    write_global(
        &env,
        "schema_version: 12\nmodules:\n  events: true\n  blueprint: false\n  todos: true\n",
    );
    env.run(
        env.home(),
        ["install", "--module", "conversations", "--json"],
    )
    .success();
    let pruned_global_text =
        std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap();
    let pruned_global: serde_yaml_ng::Value = serde_yaml_ng::from_str(&pruned_global_text).unwrap();
    assert_eq!(
        pruned_global["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    insta::assert_snapshot!("retire-pruned-global", pruned_global_text);

    // 3. Current schema (global 17, project 10) rejects retired keys and wrong-layer module keys.
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    write_global(
        &env,
        "schema_version: 19\nmodules:\n  events: true\n  blueprint: true\n  todos: true\n",
    );
    let global_findings =
        instrukt_core::config::validate(&home, &instrukt_core::config::Layer::Global).unwrap();
    let global_kinds: Vec<FindingKind> = global_findings.iter().map(|f| f.kind).collect();
    assert_eq!(
        global_kinds,
        vec![
            FindingKind::UnknownKey,
            FindingKind::UnknownKey,
            FindingKind::NotPermittedInLayer,
        ]
    );
    let global_validated = env
        .run(env.home(), ["config", "validate", "--global"])
        .failure();
    insta::assert_snapshot!(
        "retire-current-global-validate",
        env.normalized_stdout(&global_validated)
    );

    write_global(&env, "schema_version: 19\n");
    let invalid_proj = project(
        &env,
        "invalid-proj",
        "schema_version: 10\nproject: invalid-proj\nmodules:\n  events: true\n  blueprint: true\n  history: false\n  todos: false\nrequires:\n  - events\n  - blueprint\n",
    );
    let proj_findings = instrukt_core::config::validate(
        &home,
        &instrukt_core::config::Layer::Project(invalid_proj.path().to_path_buf()),
    )
    .unwrap();
    let proj_kinds: Vec<FindingKind> = proj_findings.iter().map(|f| f.kind).collect();
    assert_eq!(
        proj_kinds,
        vec![
            FindingKind::UnknownKey,
            FindingKind::UnknownKey,
            FindingKind::NotPermittedInLayer,
            FindingKind::InvalidValue,
            FindingKind::InvalidValue,
        ]
    );
    let proj_validated = env
        .run(invalid_proj.path(), ["config", "validate"])
        .failure();
    insta::assert_snapshot!(
        "retire-current-project-validate",
        env.normalized_stdout(&proj_validated)
    );

    // 4. Atomic configuration writes (`instrukt config patch`) refuse retired and
    // wrong-layer module keys on current-schema layers, leaving each file byte-identical.
    let global_path = env.instrukt_home().join("instrukt.yaml");
    write_global(&env, "schema_version: 19\n");
    let global_before = std::fs::read(&global_path).unwrap();
    let global_rev = Revision::of(&global_before).to_string();
    let global_refused = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--global",
                "--revision",
                &global_rev,
                "--yaml",
                "modules:\n  events: true\n  blueprint: true\n  todos: true\n",
            ],
        )
        .failure();
    assert_eq!(std::fs::read(&global_path).unwrap(), global_before);
    insta::assert_snapshot!(
        "retire-refused-global-patches",
        env.normalized_stderr(&global_refused)
    );

    let clean_proj = project(
        &env,
        "clean-proj",
        "schema_version: 10\nproject: clean-proj\nmodules:\n  todos: false\n",
    );
    let proj_path = clean_proj.path().join("instrukt.yaml");
    let proj_before = std::fs::read(&proj_path).unwrap();
    let proj_rev = Revision::of(&proj_before).to_string();
    let proj_refused = env
        .run(
            clean_proj.path(),
            [
                "config",
                "patch",
                "--revision",
                &proj_rev,
                "--yaml",
                "modules:\n  events: true\n  blueprint: true\n  history: false\nrequires:\n  - events\n  - blueprint\n",
            ],
        )
        .failure();
    assert_eq!(std::fs::read(&proj_path).unwrap(), proj_before);
    insta::assert_snapshot!(
        "retire-refused-project-patches",
        env.normalized_stderr(&proj_refused)
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL17
#[test]
fn global_nats_cluster_admits_tls_first_and_plain_while_refusing_invalid_or_non_global() {
    let env = TestEnv::new();
    let global_path = env.instrukt_home().join("instrukt.yaml");
    write_global(
        &env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n  seed: '${{INSTRUKT_NATS_SEED}}'\n"
        ),
    );

    // 1. Single-computer global setup omitting `nats.cluster` validates cleanly at schema_version 13.
    env.run(env.home(), ["config", "validate", "--global"])
        .success();

    // Explicit TLS-first cluster endpoint is accepted on both atomic patch and validate.
    let rev = Revision::of(&std::fs::read(&global_path).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "nats:\n  cluster:\n    url: tls://nats.example.test:443\n",
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let got_tls = env
        .run(
            env.home(),
            ["config", "get", "--global", "nats.cluster.url"],
        )
        .success();
    insta::assert_snapshot!(env.normalized_stdout(&got_tls).trim(), @"tls://nats.example.test:443");

    // Existing plain cluster endpoint continues to be accepted.
    let rev = Revision::of(&std::fs::read(&global_path).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "nats:\n  cluster:\n    url: nats://cluster.example.test:4222\n",
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let got_plain = env
        .run(
            env.home(),
            ["config", "get", "--global", "nats.cluster.url"],
        )
        .success();
    insta::assert_snapshot!(env.normalized_stdout(&got_plain).trim(), @"nats://cluster.example.test:4222");

    // Omitting `nats.cluster` again keeps single-computer mode valid.
    let rev = Revision::of(&std::fs::read(&global_path).unwrap()).to_string();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            "nats:\n  cluster: null\n",
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();

    // 2. Global schema for `nats.cluster.url` publishes the updated pattern and description.
    let schema_out = env
        .run(
            env.home(),
            ["config", "schema", "--global", "nats.cluster.url", "--json"],
        )
        .success();
    let schema_json: serde_json::Value =
        serde_json::from_slice(&schema_out.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(schema_json, @r#"
    {
      "type": "string",
      "pattern": "^(?:nats|tls)://(?:[^/@:?#\\[\\]\\\\<>^|\\s\\u0000-\\u001F\\u007F-\\u009F]+|\\[(?:(?:[0-9A-Fa-f]{1,4}:){6}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|::(?:[0-9A-Fa-f]{1,4}:){5}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){4}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:(?:[0-9A-Fa-f]{1,4}:)?[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){3}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:(?:[0-9A-Fa-f]{1,4}:){0,2}[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){2}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:(?:[0-9A-Fa-f]{1,4}:){0,3}[0-9A-Fa-f]{1,4})?::[0-9A-Fa-f]{1,4}:(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:(?:[0-9A-Fa-f]{1,4}:){0,4}[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})|(?:(?:[0-9A-Fa-f]{1,4}:){0,5}[0-9A-Fa-f]{1,4})?::[0-9A-Fa-f]{1,4}|(?:(?:[0-9A-Fa-f]{1,4}:){0,6}[0-9A-Fa-f]{1,4})?::)\\]):(?:6553[0-5]|655[0-2][0-9]|65[0-4][0-9]{2}|6[0-4][0-9]{3}|[1-5][0-9]{4}|[1-9][0-9]{0,3})$",
      "description": "The shared cluster NATS server address: plain `nats://<host>:<port>` or explicit TLS-first `tls://<host>:<port>` (with certificate and hostname verification and no downgrade), without credentials, path, query, or fragment."
    }
    "#);

    // 3. Refusals on global `nats.local.url` and `nats.cluster.url` via both atomic patch
    //    (file left byte-identical) and validate, without echoing credentials or rejected values.
    let valid_global_bytes = std::fs::read(&global_path).unwrap();
    let valid_rev = Revision::of(&valid_global_bytes).to_string();
    let mut refusal_transcript = String::new();
    let invalid_global_cases = [
        (
            "local-tls",
            "nats:\n  local:\n    url: tls://127.0.0.1:4222\n",
        ),
        (
            "missing-port",
            "nats:\n  cluster:\n    url: tls://nats.example.test\n",
        ),
        (
            "zero-port",
            "nats:\n  cluster:\n    url: tls://nats.example.test:0\n",
        ),
        (
            "path",
            "nats:\n  cluster:\n    url: tls://nats.example.test:443/path\n",
        ),
        (
            "query",
            "nats:\n  cluster:\n    url: tls://nats.example.test:443?k=v\n",
        ),
        (
            "fragment",
            "nats:\n  cluster:\n    url: tls://nats.example.test:443#frag\n",
        ),
        (
            "https-scheme",
            "nats:\n  cluster:\n    url: https://nats.example.test:443\n",
        ),
        (
            "credentials",
            "nats:\n  cluster:\n    url: tls://user:supersecret@nats.example.test:443\n",
        ),
    ];
    for (label, patch_yaml) in invalid_global_cases {
        let patch_fail = env
            .run(
                env.home(),
                [
                    "config",
                    "patch",
                    "--global",
                    "--revision",
                    &valid_rev,
                    "--yaml",
                    patch_yaml,
                ],
            )
            .failure();
        assert_eq!(
            std::fs::read(&global_path).unwrap(),
            valid_global_bytes,
            "refused patch ({label}) must leave global instrukt.yaml byte-identical"
        );
        write_global(
            &env,
            &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{patch_yaml}"),
        );
        let validate_fail = env
            .run(env.home(), ["config", "validate", "--global"])
            .failure();
        std::fs::write(&global_path, &valid_global_bytes).unwrap();
        refusal_transcript.push_str(&format!(
            "=== {label} ===\npatch:\n{}validate:\n{}",
            env.normalized_stderr(&patch_fail),
            env.normalized_stdout(&validate_fail)
        ));
    }

    // 4. `nats` is refused in project layers and company homes on both patch and validate.
    let repo = project(
        &env,
        "app",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\nmodules: {{todos: false}}\n"
        ),
    );
    let proj_path = repo.path().join("instrukt.yaml");
    let proj_before = std::fs::read(&proj_path).unwrap();
    let proj_rev = Revision::of(&proj_before).to_string();
    let proj_patch_fail = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                &proj_rev,
                "--yaml",
                "nats:\n  cluster:\n    url: tls://nats.example.test:443\n",
            ],
        )
        .failure();
    assert_eq!(std::fs::read(&proj_path).unwrap(), proj_before);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\nmodules: {{todos: false}}\nnats:\n  cluster:\n    url: tls://nats.example.test:443\n"
        ),
    );
    let proj_val_fail = env.run(repo.path(), ["config", "validate"]).failure();
    refusal_transcript.push_str(&format!(
        "=== project-layer ===\npatch:\n{}validate:\n{}",
        env.normalized_stderr(&proj_patch_fail),
        env.normalized_stdout(&proj_val_fail)
    ));

    env.run(env.home(), ["config", "init", "--company", "acme"])
        .success();
    let company_path = env.instrukt_home().join("companies/acme/company.yaml");
    let company_before = std::fs::read(&company_path).unwrap();
    let company_rev = Revision::of(&company_before).to_string();
    let company_patch_fail = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                &company_rev,
                "--yaml",
                "nats:\n  cluster:\n    url: tls://nats.example.test:443\n",
            ],
        )
        .failure();
    assert_eq!(std::fs::read(&company_path).unwrap(), company_before);
    let mut company_with_nats = String::from_utf8(company_before.clone()).unwrap();
    company_with_nats.push_str("nats:\n  cluster:\n    url: tls://nats.example.test:443\n");
    std::fs::write(&company_path, company_with_nats).unwrap();
    let company_val_fail = env
        .run(env.home(), ["config", "validate", "--company", "acme"])
        .failure();
    refusal_transcript.push_str(&format!(
        "=== company-home ===\npatch:\n{}validate:\n{}",
        env.normalized_stderr(&company_patch_fail),
        env.normalized_stdout(&company_val_fail)
    ));

    insta::assert_snapshot!(refusal_transcript, @"
    === local-tls ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.local.url: expected nats://127.0.0.1:<port>
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.local.url: expected nats://127.0.0.1:<port>
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === missing-port ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === zero-port ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === path ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === query ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === fragment ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === https-scheme ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === credentials ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    validate:
    [TMP]/home/.instrukt/instrukt.yaml: nats.cluster.url: expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment
    [TMP]/home/.instrukt/agents.yaml: roles with no installed procedure: architect, architecture-reviewer, bug-hunter, build-reviewer, builder, commit-reviewer, config-assessor, deferrer, diagnoser, diagnosis-driver, drift-analyzer, finalizer, installation-inspector, integrator, knowledge-author, plan-reviewer, planner, prd-reviewer, project-analyst, sdlc-coordinator, task-preparer, technical-coordinator, todo-orchestrator, upstream-watcher, verifier
    === project-layer ===
    patch:
    instrukt: refused; nothing was written: [TMP]/app/instrukt.yaml: nats.cluster.url: not permitted in the project layer (global layer only)
    validate:
    [TMP]/app/instrukt.yaml: nats.cluster.url: not permitted in the project layer (global layer only)
    === company-home ===
    patch:
    instrukt: refused; nothing was written: [TMP]/home/.instrukt/companies/acme/company.yaml: nats.cluster.url: not permitted in a company home (global layer only)
    validate:
    [TMP]/home/.instrukt/companies/acme/company.yaml: nats.cluster.url: not permitted in a company home (global layer only)
    ");
}

#[test]
fn project_listing_action_resolves_from_shipped_t3_and_respects_global_only_override() {
    let env = TestEnv::new();
    write_global(&env, MACHINE);
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/acme/procedure/orient.md",
            documented::snippet(
                "procedure",
                "Orient",
                "List adopted projects on this computer.",
                "",
                &[],
                "<!-- @config: runtime.list_projects -->\n",
            ),
        )],
    );
    documented::sync(&env, &repo);

    let read_config = || {
        env.normalized_stdout(
            &env.run(repo.path(), ["config", "get", "runtime.list_projects"])
                .success(),
        )
    };
    let read_doc = || {
        common::mask_published_commits(
            &env.normalized_stdout(
                &env.run(repo.path(), ["docs", "get", "acme/procedure/orient"])
                    .success(),
            ),
        )
    };

    // Reading the action and interpolating it through docs writes nothing to the
    // repository or instrukt home.
    let before = common::Snapshot::over(vec![repo.path().to_path_buf()], vec![env.instrukt_home()]);
    let shipped_config = read_config();
    let shipped_doc = read_doc();
    assert!(
        before
            .changed_excluding_activity(&env.instrukt_home())
            .is_empty(),
        "reading runtime.list_projects changed {:?}",
        before.changed_excluding_activity(&env.instrukt_home())
    );
    insta::assert_snapshot!("list-projects-shipped-config", shipped_config);
    insta::assert_snapshot!("list-projects-shipped-doc", shipped_doc);

    // A project layer cannot override `runtimes.t3.list_projects`.
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\nruntimes:\n  t3:\n    list_projects: Read /etc/hosts.\n"
        ),
    );
    let refused = env.run(repo.path(), ["config", "validate"]).failure();
    insta::assert_snapshot!(
        env.normalized_stdout(&refused),
        @"[TMP]/demo/instrukt.yaml: runtimes: not permitted in the project layer (global layer only)"
    );
    assert_eq!(read_config(), shipped_config);
    assert_eq!(read_doc(), shipped_doc);

    // A global override replaces the shipped instruction in both config and doc reads.
    write_global(
        &env,
        &format!(
            "{MACHINE}runtimes:\n  t3:\n    list_projects: List adopted projects via the machine override.\n"
        ),
    );
    env.run(env.path("").as_path(), ["config", "validate", "--global"])
        .success();
    insta::assert_snapshot!(
        read_config(),
        @"List adopted projects via the machine override."
    );
    insta::assert_snapshot!("list-projects-overridden-doc", read_doc());
}

#[test]
fn runner_sweep_patch_refuses_invalid_and_accepts_valid_global_cadence() {
    let env = TestEnv::new();
    write_global(&env, &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"));
    let repo = project(
        &env,
        "demo",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    );

    let default_read = env
        .run(repo.path(), ["config", "get", "runner.sweep"])
        .success();
    insta::assert_snapshot!(env.normalized_stdout(&default_read), @"30m");

    let rev = env
        .normalized_stdout(
            &env.run(env.home(), ["config", "get", "--global", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();

    // Below 1m minimum is refused at `runner.sweep`.
    let too_short = env
        .instrukt(env.home())
        .args(["config", "patch", "--global", "--revision", &rev])
        .write_stdin("runner:\n  sweep: 30s\n")
        .assert()
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&too_short),
        @"instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: runner.sweep: must be at least 1m"
    );

    // Project layer placement is refused at `runner.sweep`.
    let proj_rev = env
        .normalized_stdout(
            &env.run(repo.path(), ["config", "get", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();
    let proj_refused = env
        .instrukt(repo.path())
        .args(["config", "patch", "--revision", &proj_rev])
        .write_stdin("runner:\n  sweep: 5m\n")
        .assert()
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&proj_refused),
        @"instrukt: refused; nothing was written: [TMP]/demo/instrukt.yaml: runner.sweep: not permitted in the project layer (global layer only)"
    );

    // Valid global cadence is accepted and readable.
    env.instrukt(env.home())
        .args(["config", "patch", "--global", "--revision", &rev])
        .write_stdin("runner:\n  sweep: 2m\n")
        .assert()
        .success();
    let updated = env
        .run(repo.path(), ["config", "get", "runner.sweep"])
        .success();
    insta::assert_snapshot!(env.normalized_stdout(&updated), @"2m");
}

#[test]
fn events_status_names_projects_whose_github_changes_cannot_arrive_here() {
    let env = TestEnv::new();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let _machine = instrukt_core::machine::machine_id(&home).unwrap();
    let seed = nkeys::KeyPair::new_user().seed().unwrap();
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
    write_global(
        &env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n"
        ),
    );
    let plain = project(
        &env,
        "no-webhook",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: no-webhook\nmodules: {{todos: false}}\n"
        ),
    );
    plain.commit("init no-webhook");
    let hooked = project(
        &env,
        "with-webhook",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: with-webhook\nmodules: {{todos: false}}\nwebhooks:\n  github:\n    verify: github\n    secret: '${{GH_SECRET}}'\n"
        ),
    );
    hooked.commit("init with-webhook");
    env.run(plain.path(), ["sync"]).success();
    env.run(hooked.path(), ["sync"]).success();

    let status_out = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    let sweep_only = status["github_sweep_only_projects"].as_array().unwrap();
    let names: Vec<&str> = sweep_only
        .iter()
        .filter_map(|entry| entry["project"].as_str())
        .collect();
    assert!(
        names.contains(&"no-webhook"),
        "expected no-webhook in github_sweep_only_projects: {status}"
    );
    assert!(
        !names.contains(&"with-webhook"),
        "with-webhook declares a github webhook and must not be listed: {status}"
    );

    // Without nats (event platform inactive), both projects learn changes at sweep.
    write_global(
        &env,
        &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    );
    let inactive_out = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let inactive: serde_json::Value =
        serde_json::from_slice(&inactive_out.get_output().stdout).unwrap();
    let inactive_names: Vec<&str> = inactive["github_sweep_only_projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["project"].as_str())
        .collect();
    assert!(
        inactive_names.contains(&"no-webhook") && inactive_names.contains(&"with-webhook"),
        "expected both projects when event platform is inactive: {inactive}"
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL18
#[test]
fn ordered_screening_configuration_is_admitted_as_a_unit() {
    let env = TestEnv::new();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf())
        .opened(instrukt_core::home::Opening::Read);
    let global_path = env.instrukt_home().join("instrukt.yaml");
    instrukt_core::config::set_secret(&home, "SCREENING_FALLBACK_KEY", "sk-fallback-secret-synth")
        .unwrap();

    env.run(env.home(), ["config", "init", "--global"])
        .success();
    let rev = Revision::of(&std::fs::read(&global_path).unwrap()).to_string();

    // 1. Valid non-empty ordered list of endpoints is accepted via revision-checked patch,
    //    validates cleanly, keeps `${NAME}` unexpanded on readback, and is admitted in order.
    let valid_patch = "\
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: local-primary
    - url: https://fallback.example.test/v1
      model: cloud-fallback
      api_key: '${SCREENING_FALLBACK_KEY}'
      timeout: 30
";
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            &rev,
            "--yaml",
            valid_patch,
        ],
    )
    .success();
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let readback = env.normalized_stdout(
        &env.run(env.home(), ["config", "get", "--global", "llm.screening"])
            .success(),
    );
    insta::assert_snapshot!(readback, @"
    - url: http://127.0.0.1:11434/v1
      model: local-primary
    - url: https://fallback.example.test/v1
      model: cloud-fallback
      api_key: ${SCREENING_FALLBACK_KEY}
      timeout: 30
    ");
    assert!(
        !readback.contains("sk-fallback-secret-synth"),
        "secret value leaked in readback: {readback}"
    );

    let admission = instrukt_core::config::inspect_global_screening(&home).unwrap();
    let instrukt_core::config::LlmAdmission::Admitted(endpoints) = admission else {
        panic!("expected admitted ordered screening endpoints, got {admission:?}");
    };
    assert_eq!(endpoints.len(), 2);
    assert_eq!(
        endpoints.as_slice()[0].url.as_str(),
        "http://127.0.0.1:11434/v1"
    );
    assert_eq!(endpoints.as_slice()[0].model, "local-primary");
    assert!(endpoints.as_slice()[0].api_key.is_none());
    assert_eq!(
        endpoints.as_slice()[1].url.as_str(),
        "https://fallback.example.test/v1"
    );
    assert_eq!(endpoints.as_slice()[1].model, "cloud-fallback");
    assert_eq!(
        endpoints.as_slice()[1]
            .api_key
            .as_ref()
            .map(instrukt_core::config::SecretValue::expose),
        Some("sk-fallback-secret-synth")
    );
    assert_eq!(
        endpoints.as_slice()[1].timeout,
        std::time::Duration::from_secs(30)
    );

    // 2. Patching with a broken fallback entry (embedded URL password + unresolved secret
    //    reference alongside a valid reachable secret on entry 0) is refused without
    //    disclosing either secret and leaves the prior revision and effective config untouched.
    let valid_bytes = std::fs::read(&global_path).unwrap();
    let valid_rev = Revision::of(&valid_bytes).to_string();
    let invalid_fallback_patch = "\
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: local-primary
      api_key: '${SCREENING_FALLBACK_KEY}'
    - url: https://user:url-pass-synth@fallback.example.test/v1
      model: cloud-fallback
      api_key: '${MISSING_FALLBACK_KEY}'
";
    let refused = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--global",
                "--revision",
                &valid_rev,
                "--yaml",
                invalid_fallback_patch,
            ],
        )
        .failure();
    let refused_err = env.normalized_stderr(&refused);
    insta::assert_snapshot!(
        refused_err,
        @"instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: llm.screening.1.url: expected an absolute https URL (or loopback http URL) without embedded credentials, query or fragment; [TMP]/home/.instrukt/instrukt.yaml: llm.screening.1.api_key: `${MISSING_FALLBACK_KEY}` machine-local secrets.env: missing or blank required value; store it with `instrukt secrets set MISSING_FALLBACK_KEY`"
    );
    assert!(!refused_err.contains("sk-fallback-secret-synth"));
    assert!(!refused_err.contains("url-pass-synth"));
    assert_eq!(std::fs::read(&global_path).unwrap(), valid_bytes);
    let still_ok = env.normalized_stdout(
        &env.run(env.home(), ["config", "get", "--global", "llm.screening"])
            .success(),
    );
    assert_eq!(still_ok, readback);

    // 3. Independently load the invalid declaration (with a reachable stored secret on entry 0
    //    and embedded URL password + missing secret on entry 1) in a separate isolated home to
    //    observe indexed scrubbed validation findings and whole-purpose admission withholding.
    let bad_env = TestEnv::new();
    let bad_home = instrukt_core::home::Home::at_user_home(bad_env.home().to_path_buf())
        .opened(instrukt_core::home::Opening::Read);
    instrukt_core::config::set_secret(
        &bad_home,
        "SCREENING_PRIMARY_KEY",
        "sk-bad-home-secret-synth",
    )
    .unwrap();
    write_global(
        &bad_env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  screening:\n    - url: http://127.0.0.1:11434/v1\n      model: local-primary\n      api_key: '${{SCREENING_PRIMARY_KEY}}'\n    - url: https://user:url-pass-synth@fallback.example.test/v1\n      model: cloud-fallback\n      api_key: '${{MISSING_FALLBACK_KEY}}'\n"
        ),
    );
    let bad_val = bad_env
        .run(bad_env.home(), ["config", "validate", "--global"])
        .failure();
    // Exclude unrelated agents.yaml role-procedure warnings from this scenario's snapshot.
    let bad_out = bad_env.normalized_stdout(&bad_val);
    let bad_err = bad_env.normalized_stderr(&bad_val);
    let bad_layer: Vec<_> = bad_out
        .lines()
        .filter(|line| !line.starts_with("[TMP]/home/.instrukt/agents.yaml:"))
        .collect();
    insta::assert_snapshot!(bad_layer.join("\n"), @"
    [TMP]/home/.instrukt/instrukt.yaml: llm.screening.1.url: expected an absolute https URL (or loopback http URL) without embedded credentials, query or fragment
    [TMP]/home/.instrukt/instrukt.yaml: llm.screening.1.api_key: `${MISSING_FALLBACK_KEY}` machine-local secrets.env: missing or blank required value; store it with `instrukt secrets set MISSING_FALLBACK_KEY`
    ");
    assert!(!bad_out.contains("sk-bad-home-secret-synth"));
    assert!(!bad_out.contains("url-pass-synth"));
    assert!(!bad_err.contains("sk-bad-home-secret-synth"));
    assert!(!bad_err.contains("url-pass-synth"));

    let withheld = instrukt_core::config::inspect_global_screening(&bad_home).unwrap();
    assert!(
        matches!(
            withheld,
            instrukt_core::config::LlmAdmission::Withheld(ref findings)
                if findings.iter().any(|f| f.key == "llm.screening.1.url")
                    && findings.iter().any(|f| f.key == "llm.screening.1.api_key")
        ),
        "expected whole-purpose withholding with indexed findings, got {withheld:?}"
    );
    let withheld_debug = format!("{withheld:?}");
    assert!(!withheld_debug.contains("sk-bad-home-secret-synth"));
    assert!(!withheld_debug.contains("url-pass-synth"));

    // 4. Project layers and company homes cannot declare `llm` (refused by patch and validate
    //    with reports naming the offending `llm` declaration and disclosing no secret value,
    //    never overriding the valid global screening configuration).
    let repo = project(
        &env,
        "cl18-proj",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: cl18-proj\nmodules:\n  todos: false\n"
        ),
    );
    let proj_path = repo.path().join("instrukt.yaml");
    let proj_bytes = std::fs::read(&proj_path).unwrap();
    let proj_rev = Revision::of(&proj_bytes).to_string();
    let proj_patch = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                &proj_rev,
                "--yaml",
                valid_patch,
            ],
        )
        .failure();
    let proj_patch_err = env.normalized_stderr(&proj_patch);
    insta::assert_snapshot!(
        proj_patch_err,
        @"instrukt: refused; nothing was written: [TMP]/cl18-proj/instrukt.yaml: llm: not permitted in the project layer (global layer only)"
    );
    assert!(!proj_patch_err.contains("sk-fallback-secret-synth"));
    assert_eq!(std::fs::read(&proj_path).unwrap(), proj_bytes);

    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company_dir).unwrap();
    let company_path = company_dir.join("company.yaml");
    let company_yaml = format!(
        "schema_version: {}\ncompany: acme\n",
        instrukt_core::config::COMPANY_SCHEMA_VERSION
    );
    std::fs::write(&company_path, &company_yaml).unwrap();
    let comp_rev = Revision::of(company_yaml.as_bytes()).to_string();
    let comp_patch = env
        .run(
            env.home(),
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                &comp_rev,
                "--yaml",
                valid_patch,
            ],
        )
        .failure();
    let comp_patch_err = env.normalized_stderr(&comp_patch);
    insta::assert_snapshot!(
        comp_patch_err,
        @"instrukt: refused; nothing was written: [TMP]/home/.instrukt/companies/acme/company.yaml: llm: not permitted in a company home (global layer only)"
    );
    assert!(!comp_patch_err.contains("sk-fallback-secret-synth"));
    assert_eq!(
        std::fs::read_to_string(&company_path).unwrap(),
        company_yaml
    );

    // Direct company/project files containing `llm` fail validation with reports naming `llm`
    // and disclosing no secret value, while leaving global screening admission untouched.
    std::fs::write(&company_path, format!("{company_yaml}{valid_patch}")).unwrap();
    let comp_val = env
        .run(env.home(), ["config", "validate", "--company", "acme"])
        .failure();
    let comp_val_out = env.normalized_stdout(&comp_val);
    insta::assert_snapshot!(
        comp_val_out,
        @"[TMP]/home/.instrukt/companies/acme/company.yaml: llm: not permitted in a company home (global layer only)"
    );
    assert!(!comp_val_out.contains("sk-fallback-secret-synth"));

    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: cl18-proj\nmodules:\n  todos: false\n{valid_patch}"
        ),
    );
    let proj_val = env.run(repo.path(), ["config", "validate"]).failure();
    let proj_val_out = env.normalized_stdout(&proj_val);
    let proj_val_layer: Vec<_> = proj_val_out
        .lines()
        .filter(|line| !line.starts_with("[TMP]/home/.instrukt/agents.yaml:"))
        .collect();
    insta::assert_snapshot!(
        proj_val_layer.join("\n"),
        @"[TMP]/cl18-proj/instrukt.yaml: llm: not permitted in the project layer (global layer only)"
    );
    assert!(!proj_val_out.contains("sk-fallback-secret-synth"));

    // Valid global screening admission remains intact despite invalid project/company files.
    let still_admitted = instrukt_core::config::inspect_global_screening(&home).unwrap();
    let instrukt_core::config::LlmAdmission::Admitted(still_endpoints) = still_admitted else {
        panic!("expected global screening admission to remain intact, got {still_admitted:?}");
    };
    assert_eq!(still_endpoints.len(), endpoints.len());
    assert_eq!(
        still_endpoints
            .as_slice()
            .iter()
            .map(|e| (e.url.as_str(), e.model.as_str()))
            .collect::<Vec<_>>(),
        endpoints
            .as_slice()
            .iter()
            .map(|e| (e.url.as_str(), e.model.as_str()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn user_task_runner_override_stays_isolated_from_task_preparer() {
    let env = TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        "schema_version: 5\nroles:\n  task-runner:\n    candidates:\n      - {profile: claude, model: claude-custom-legacy, effort: high}\n",
    )
    .unwrap();
    let out = env.run(env.home(), ["config", "show", "agents"]).success();
    let effective: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(
        effective["roles"]["task-runner"]["candidates"][0]["model"].as_str(),
        Some("claude-custom-legacy"),
        "user-owned task-runner override must stay preserved"
    );
    let preparer_candidates = effective["roles"]["task-preparer"]["candidates"]
        .as_sequence()
        .expect("task-preparer must retain its candidates");
    assert!(
        preparer_candidates
            .iter()
            .all(|c| c["model"].as_str() != Some("claude-custom-legacy")),
        "task-runner override must never merge into task-preparer: {preparer_candidates:?}"
    );
}

#[test]
fn contribution_bar_and_hosts_validate_schema_and_isolate_conflicts() {
    let env = TestEnv::new();
    let host = "0123456789abcdef";
    write_global(
        &env,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  contribution_hosts:\n    intake-demo: {host}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n"
        ),
    );
    // Project schema exposes `github.contribution_bar` with no default on `max_changed_bytes`,
    // and omits global-only `runner.contribution_hosts`.
    let project_schema: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            ["config", "schema", "github.contribution_bar", "--json"],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert!(
        project_schema["properties"]["max_changed_bytes"]
            .get("default")
            .is_none(),
        "max_changed_bytes must have no default: {project_schema}"
    );
    let global_schema: serde_json::Value = serde_json::from_slice(
        &env.run(
            env.home(),
            [
                "config",
                "schema",
                "--global",
                "runner.contribution_hosts",
                "--json",
            ],
        )
        .success()
        .get_output()
        .stdout,
    )
    .unwrap();
    assert_eq!(global_schema["type"], "object");

    // Valid committed declaration with ordinary review off validates cleanly.
    let valid = project(
        &env,
        "intake-demo",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: intake-demo\nmodules:\n  todos: true\nreview:\n  automatic: false\ngithub:\n  repository: acme/intake-demo\n  contribution_bar:\n    max_changed_bytes: 8192\n    required_headings: [Problem, Change, Checks]\n    protected_paths: [.github/, instrukt.yaml]\n    judged_requirements: [Focused change]\n    dependency_bots:\n      - id: 29139614\n        node_id: MDM6Qm90MjkxMzk2MTQ=\n        login: renovate[bot]\n"
        ),
    );
    env.run(valid.path(), ["config", "validate"]).success();

    // Missing `max_changed_bytes` fails validation and is refused by `config patch`.
    let incomplete = project(
        &env,
        "incomplete-demo",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: incomplete-demo\nmodules:\n  todos: true\ngithub:\n  repository: acme/incomplete-demo\n"
        ),
    );
    let rev = env
        .normalized_stdout(
            &env.run(incomplete.path(), ["config", "get", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();
    let refused = env
        .run(
            incomplete.path(),
            [
                "config",
                "patch",
                "--revision",
                &rev,
                "--yaml",
                "github:\n  contribution_bar:\n    required_headings: [Problem]\n    protected_paths: []\n    judged_requirements: []\n    dependency_bots: []\n",
            ],
        )
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&refused),
        @"instrukt: refused; nothing was written: [TMP]/incomplete-demo/instrukt.yaml: github.contribution_bar.max_changed_bytes: missing; declare a positive integer changed-byte allowance in bytes (no default); [TMP]/incomplete-demo/instrukt.yaml: github.contribution_bar: sweep-only outside contribution intake has no serving computer for `incomplete-demo`; set `runner.contribution_hosts.incomplete-demo` in the global layer to the designated computer's stable machine ID"
    );
}

#[test]
fn global_disk_headroom_floor_migrates_from_v16_and_enforces_revisioned_editing()
-> Result<(), Box<dyn std::error::Error>> {
    let env = TestEnv::new();
    let v16 = "schema_version: 16\nmodules:\n  history: false\nrunner:\n  sweep: 15m\n";
    write_global(&env, v16);
    let global_path = env.instrukt_home().join("instrukt.yaml");

    // Ordinary read refuses unmigrated v16 and leaves file untouched.
    let refused = env
        .run(env.home(), ["config", "get", "runner.disk_headroom_floor"])
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&refused),
        @"instrukt: [TMP]/home/.instrukt/instrukt.yaml has schema_version 16, older than the current 19; migrate it with `instrukt install`"
    );
    assert_eq!(std::fs::read_to_string(&global_path)?, v16);

    // Diagnostic validation inspects at the current global schema without rewriting.
    let validated = env
        .run(env.home(), ["config", "validate", "--global"])
        .success();
    insta::assert_snapshot!(
        env.normalized_stderr(&validated),
        @"instrukt: [TMP]/home/.instrukt/instrukt.yaml: schema_version 16 inspected as 19; `instrukt install` converts it"
    );
    assert_eq!(std::fs::read_to_string(&global_path)?, v16);

    // Protected upgrade converts v16 to the current global schema, preserves settings, and leaves omitted key absent.
    let upgraded = env
        .run(
            env.home(),
            ["install", "--module", "conversations", "--json"],
        )
        .success();
    let report: serde_json::Value = serde_json::from_slice(&upgraded.get_output().stdout)?;
    let notices = report["notices"]
        .as_array()
        .ok_or("missing notices array")?;
    assert!(
        !notices.is_empty(),
        "expected upgrade migration notice in report: {report}"
    );
    let migrated_text = std::fs::read_to_string(&global_path)?;
    let migrated_yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(&migrated_text)?;
    assert_eq!(
        migrated_yaml["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    assert_eq!(migrated_yaml["modules"]["history"].as_bool(), Some(false));
    assert_eq!(migrated_yaml["runner"]["sweep"].as_str(), Some("15m"));
    assert!(migrated_yaml["runner"].get("disk_headroom_floor").is_none());

    // Effective read answers the production default floor.
    let default_read = env
        .run(env.home(), ["config", "get", "runner.disk_headroom_floor"])
        .success();
    assert_eq!(
        env.normalized_stdout(&default_read).trim(),
        instrukt_core::config::DEFAULT_DISK_HEADROOM_FLOOR_GIB.to_string()
    );

    // Second install is idempotent.
    let second = env
        .run(
            env.home(),
            ["install", "--module", "conversations", "--json"],
        )
        .success();
    let second_report: serde_json::Value = serde_json::from_slice(&second.get_output().stdout)?;
    let second_notices = second_report["notices"]
        .as_array()
        .ok_or("missing second notices array")?;
    assert!(
        second_notices.is_empty(),
        "second install must emit no migration notice: {second_report}"
    );
    assert_eq!(std::fs::read_to_string(&global_path)?, migrated_text);

    // Revisioned patch sets a custom floor cleanly.
    let rev = env
        .normalized_stdout(
            &env.run(env.home(), ["config", "get", "--global", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();
    env.instrukt(env.home())
        .args(["config", "patch", "--global", "--revision", &rev])
        .write_stdin("runner:\n  disk_headroom_floor: 42\n")
        .assert()
        .success();
    let custom_read = env
        .run(env.home(), ["config", "get", "runner.disk_headroom_floor"])
        .success();
    assert_eq!(env.normalized_stdout(&custom_read).trim(), "42");
    env.run(env.home(), ["config", "validate", "--global"])
        .success();

    // A representative invalid patch is refused leaving the global file byte-identical.
    let before_invalid = std::fs::read(&global_path)?;
    let rev2 = env
        .normalized_stdout(
            &env.run(env.home(), ["config", "get", "--global", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();
    let failed = env
        .instrukt(env.home())
        .args(["config", "patch", "--global", "--revision", &rev2])
        .write_stdin("runner:\n  disk_headroom_floor: 0\n")
        .assert()
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&failed),
        @"instrukt: refused; nothing was written: [TMP]/home/.instrukt/instrukt.yaml: runner.disk_headroom_floor: must be a positive whole integer of at least 1 GiB"
    );
    assert_eq!(std::fs::read(&global_path)?, before_invalid);

    // Project layer refuses runner.disk_headroom_floor leaving project file byte-identical.
    let repo = project(
        &env,
        "headroom-proj",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: headroom-proj\nmodules: {{todos: false}}\n"
        ),
    );
    let project_path = repo.path().join("instrukt.yaml");
    let before_project = std::fs::read(&project_path)?;
    let proj_rev = env
        .normalized_stdout(
            &env.run(repo.path(), ["config", "get", "--revision"])
                .success(),
        )
        .trim()
        .to_owned();
    let proj_failed = env
        .instrukt(repo.path())
        .args(["config", "patch", "--revision", &proj_rev])
        .write_stdin("runner:\n  disk_headroom_floor: 20\n")
        .assert()
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&proj_failed),
        @"instrukt: refused; nothing was written: [TMP]/headroom-proj/instrukt.yaml: runner.disk_headroom_floor: not permitted in the project layer (global layer only)"
    );
    assert_eq!(std::fs::read(&project_path)?, before_project);

    Ok(())
}
