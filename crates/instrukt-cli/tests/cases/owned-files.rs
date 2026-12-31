#![allow(clippy::unwrap_used, reason = "test setup and assertions")]

use crate::common;
use crate::fixtures::event_transport as transport_support;
use common::TestEnv;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::home::Home;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

// spec: project/instrukt/spec/feature/configuration/owned-files UC-OF1
#[test]
fn protected_secrets_are_shared_by_commands_and_noninteractive_reads() {
    let mut computer = transport_support::Computer::new();
    let server = common::nats::NatsServer::new();
    computer.config(&server, None);
    let home = Home::at_user_home(computer.env.home().into());
    // The machine's key, stored through the secrets command.
    computer
        .env
        .instrukt(computer.env.home())
        .args(["secrets", "set", "INSTRUKT_NATS_SEED"])
        .write_stdin(nkeys::KeyPair::new_user().seed().unwrap())
        .assert()
        .success()
        .stdout("");
    computer
        .env
        .set_env("INSTRUKT_NATS_SEED", "environment-must-not-win");
    computer
        .project
        .write(".env", "INSTRUKT_NATS_SEED=project-must-not-win\n");
    computer.tick();
    computer.change();
    computer.tick();
    let published = || {
        server
            .messages(instrukt_runner::transport::EventScope::Local.stream())
            .len()
    };
    assert_eq!(published(), 1);
    computer.env.remove_env("INSTRUKT_NATS_SEED");
    computer.change();
    computer.tick();
    assert_eq!(published(), 2);
    assert_eq!(
        std::fs::metadata(home.secrets_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    std::fs::set_permissions(home.secrets_file(), std::fs::Permissions::from_mode(0o644)).unwrap();
    computer.env.run(computer.env.home(), ["tick"]).failure();
}

/// A test machine whose `PATH` holds the built `instrukt`, as an installed
/// one would: the hook sections call it by name.
fn machine() -> TestEnv {
    let mut env = TestEnv::new();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    env
}

// spec: project/instrukt/spec/feature/configuration/owned-files UC-OF2
#[test]
fn machine_configuration_converts_only_at_the_upgrade_boundary() {
    let env = machine();
    let repo = env.git_repo("migrating");
    let project = "# yaml-language-server: $schema=.instrukt/schemas/instrukt.schema.json\nschema_version: 9\nproject: migrating\nmodules: {todos: false}\n# who approves\napprovals: {prd: peer}\n";
    repo.write("instrukt.yaml", project)
        .write(
            "docs/project/index.yaml",
            "compression: off\nexpanded: [project/migrating/policy/kept]\n",
        )
        .write(
            "docs/project/policy/kept.md",
            "---\ndescription: A policy kept across the upgrade.\n---\n# Kept — Policy\n\n## Rules\n\n- Keep it.\n\n## Rationale\n\nIt holds.\n\n## Scope\n\nHere.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n",
        )
        .write(".gitignore", "/.instrukt/\n");
    repo.commit("adopt");
    env.run(repo.path(), ["sync"]).success();
    let global = env.instrukt_home().join("instrukt.yaml");
    let older = "schema_version: 17\nticks: off\nmodules: {history: false}\n";
    std::fs::write(&global, older).unwrap();
    let shown = |output: &std::process::Output| {
        String::from_utf8_lossy(&output.stderr).replace(global.to_str().unwrap(), "[GLOBAL]")
    };

    // Sync and a scheduled tick are refused, the machine layer left as found.
    let sync = env.run(repo.path(), ["sync"]).failure();
    insta::assert_snapshot!(shown(sync.get_output()), @"instrukt: [GLOBAL] has schema_version 17, older than the current 19; migrate it with `instrukt install`");
    let tick = env.run(repo.path(), ["tick"]).failure();
    insta::assert_snapshot!(shown(tick.get_output()), @"instrukt: [GLOBAL] has schema_version 17, older than the current 19; migrate it with `instrukt install`");
    assert_eq!(std::fs::read_to_string(&global).unwrap(), older);

    // Reading the configuration or the documentation is refused too.
    let read = env
        .run(repo.path(), ["config", "get", "ticks", "--global"])
        .failure();
    insta::assert_snapshot!(shown(read.get_output()), @"instrukt: [GLOBAL] has schema_version 17, older than the current 19; migrate it with `instrukt install`");
    let docs = env
        .run(
            repo.path(),
            ["docs", "get", "project/migrating/policy/kept"],
        )
        .failure();
    insta::assert_snapshot!(shown(docs.get_output()), @"instrukt: [GLOBAL] has schema_version 17, older than the current 19; migrate it with `instrukt install`");
    assert_eq!(std::fs::read_to_string(&global).unwrap(), older);

    // Validation reads it converted in memory and says what converts it.
    let validated = env
        .run(repo.path(), ["config", "validate", "--global"])
        .success();
    insta::assert_snapshot!(shown(validated.get_output()), @"instrukt: [GLOBAL]: schema_version 17 inspected as 19; `instrukt install` converts it");
    assert_eq!(std::fs::read_to_string(&global).unwrap(), older);

    // A company home also holds an older valid committed v7 company.yaml:
    // the upgrade boundary leaves committed repository config untouched.
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company_dir).unwrap();
    let company_yaml = company_dir.join("company.yaml");
    let older_company = "schema_version: 7\ncompany: acme\n";
    std::fs::write(&company_yaml, older_company).unwrap();
    std::fs::write(
        company_dir.join(".gitignore"),
        "/secrets.env\n/projects/\n/.instrukt/\n",
    )
    .unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", ".gitignore", "company.yaml"]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "v7 company"]);

    // The upgrade boundary converts the machine layer with every setting kept;
    // the committed project layer and company document stay as committed.
    env.upgrade().success();
    let converted: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
    assert_eq!(
        converted["schema_version"].as_u64(),
        Some(instrukt_core::config::GLOBAL_SCHEMA_VERSION)
    );
    insta::assert_snapshot!(converted["ticks"].as_str().unwrap(), @"off");
    assert_eq!(repo.read("instrukt.yaml"), project);
    assert_eq!(
        std::fs::read_to_string(&company_yaml).unwrap(),
        older_company
    );

    // Validation reads the older company document without rewriting it.
    let company_validated = env
        .run(repo.path(), ["config", "validate", "--company", "acme"])
        .success();
    let company_notice = String::from_utf8_lossy(&company_validated.get_output().stderr)
        .replace(company_yaml.to_str().unwrap(), "[COMPANY]");
    insta::assert_snapshot!(
        company_notice.trim_end(),
        @"instrukt: [COMPANY]: schema_version 7 inspected as 12; file migrates on the next writing command"
    );
    assert_eq!(
        std::fs::read_to_string(&company_yaml).unwrap(),
        older_company
    );

    // A machine layer this build cannot convert is left as found, with why.
    let unconvertible = "schema_version: 16\nticks: off\n";
    std::fs::write(&global, unconvertible).unwrap();
    let refused = env.upgrade().failure();
    insta::assert_snapshot!(shown(refused.get_output()), @"instrukt: the machine configuration [GLOBAL] cannot be read: its schema_version 16 is older than this instrukt can bring forward (17); run `instrukt config validate --global` to see what to fix");
    assert_eq!(std::fs::read_to_string(&global).unwrap(), unconvertible);
}

/// A checkout holding the development script, whose `cargo build` yields the
/// program at `built` as it is at that moment.
fn development_checkout(env: &mut TestEnv, built: &Path) -> crate::common::Repo {
    let repo = env.git_repo("development");
    repo.write(
        "scripts/dev-instrukt",
        include_str!("../../../../scripts/dev-instrukt"),
    )
    .write(
        "scripts/with-build-lock.sh",
        include_str!("../../../../scripts/with-build-lock.sh"),
    );
    let cargo = env.path("runtime-bin/cargo");
    std::fs::write(&cargo,"#!/usr/bin/env python3\nimport os,pathlib,sys\nif sys.argv[1]=='build':\n p=pathlib.Path(os.environ['CARGO_TARGET_DIR'])/'debug/instrukt'; p.parent.mkdir(parents=True,exist_ok=True)\n if not p.is_symlink(): p.symlink_to(os.environ['TEST_INSTRUKT_BINARY'])\n").unwrap();
    for script in [
        repo.path().join("scripts/dev-instrukt"),
        repo.path().join("scripts/with-build-lock.sh"),
        cargo,
    ] {
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    env.set_env("TEST_INSTRUKT_BINARY", built.to_str().unwrap());
    env.set_env(
        "CARGO_TARGET_DIR",
        env.path("build-target").to_str().unwrap(),
    );
    repo
}

/// A developer runs the program they just built, never the one before it, and
/// a command without a new build copies nothing.
#[test]
fn the_development_script_replaces_its_private_program_only_after_a_new_build() {
    use std::os::unix::fs::MetadataExt as _;
    let mut env = TestEnv::new();
    let built = env.path("built");
    let build = |answer: &str| {
        std::fs::write(&built, format!("#!/bin/sh\necho {answer}\n")).unwrap();
        std::fs::set_permissions(&built, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    build("one");
    let repo = development_checkout(&mut env, &built);
    let home = repo.path().join(".instrukt-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join(".seeded-v1"), "").unwrap();
    let run = || {
        let output = env
            .command(&repo.path().join("scripts/dev-instrukt"), repo.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let private = std::fs::metadata(home.join("bin/instrukt")).unwrap().ino();
        (String::from_utf8(output.stdout).unwrap(), private)
    };
    let first = run();
    assert_eq!(run(), first);
    // As long as the one before it, so only its time tells them apart.
    build("two");
    let rebuilt = run();
    insta::assert_snapshot!(format!("{}{}", first.0, rebuilt.0), @"
    one
    two
    ");
}

// spec: project/instrukt/spec/feature/configuration/owned-files UC-OF3
#[test]
fn the_development_script_seeds_each_worktrees_own_home_without_changing_the_machine() {
    use assert_cmd::assert::OutputAssertExt;
    let mut env = TestEnv::new();
    let repo = development_checkout(&mut env, Path::new(env!("CARGO_BIN_EXE_instrukt")));
    repo.write("instrukt.yaml",&format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: development\n"))
        .write("docs/system/index.yaml","expanded: []\n")
        .write("docs/system/concept/sample.md","---\ndescription: Development source.\n---\n# Sample — Concept\n\n## What\n\nFirst source.\n\n## Why\n\nIsolation.\n");
    repo.write(".gitignore", "/.instrukt-home/\n");
    repo.commit("first development source");
    let two = env.path("development-two");
    repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "second",
        two.to_str().unwrap(),
    ]);
    env.git(&two, ["config", "user.name", "Test Developer"]);
    env.git(&two, ["config", "user.email", "developer@example.test"]);
    std::fs::write(two.join("docs/system/concept/sample.md"),"---\ndescription: Development source.\n---\n# Sample — Concept\n\n## What\n\nSecond source.\n\n## Why\n\nIsolation.\n").unwrap();
    env.git(&two, ["add", "docs/system/concept/sample.md"]);
    env.git(
        &two,
        ["commit", "--quiet", "-m", "second development source"],
    );
    let normal = env.instrukt_home();
    std::fs::create_dir_all(&normal).unwrap();
    std::fs::write(
        normal.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nticks: off\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.instrukt(env.home())
        .args(["secrets", "set", "SHARED"])
        .write_stdin("machine-only")
        .assert()
        .success();
    let original_secrets = std::fs::read(normal.join("secrets.env")).unwrap();
    let machine_config = std::fs::read(normal.join("instrukt.yaml")).unwrap();
    for root in [repo.path(), two.as_path()] {
        env.command(&root.join("scripts/dev-instrukt"), root)
            .args(["config", "get", "ticks", "--global"])
            .output()
            .unwrap()
            .assert()
            .success();
        assert!(root.join(".instrukt-home/state/index.yaml").exists());
        assert!(root.join(".instrukt-home/bin/instrukt").exists());
        assert!(!root.join(".instrukt-home/secrets.env").exists());
    }
    assert_ne!(
        std::fs::read(
            repo.path()
                .join(".instrukt-home/docs/system/concept/sample.md")
        )
        .unwrap(),
        std::fs::read(two.join(".instrukt-home/docs/system/concept/sample.md")).unwrap()
    );
    let private_a = repo.path().join(".instrukt-home");
    let private_b = two.join(".instrukt-home");
    let a_before = std::fs::read(private_a.join("docs/system/concept/sample.md")).unwrap();
    let b_before = std::fs::read(private_b.join("docs/system/concept/sample.md")).unwrap();
    let b_index = std::fs::read(private_b.join("state/index.yaml")).unwrap();
    repo.write("docs/system/concept/sample.md","---\ndescription: Updated development source.\n---\n# Sample — Concept\n\n## What\n\nUpdated source.\n\n## Why\n\nIsolation.\n");
    repo.commit("update the first worktree source after seeding");
    env.command(&repo.path().join("scripts/dev-instrukt"), repo.path())
        .args(["sync"])
        .output()
        .unwrap()
        .assert()
        .success();
    let a_after = std::fs::read(private_a.join("docs/system/concept/sample.md")).unwrap();
    assert_ne!(a_after, a_before);
    assert_eq!(
        a_after,
        std::fs::read(repo.path().join("docs/system/concept/sample.md")).unwrap()
    );
    assert_eq!(
        std::fs::read(private_b.join("docs/system/concept/sample.md")).unwrap(),
        b_before
    );
    assert_eq!(
        std::fs::read(private_b.join("state/index.yaml")).unwrap(),
        b_index
    );
    assert_eq!(
        std::fs::read(normal.join("instrukt.yaml")).unwrap(),
        machine_config
    );
    assert!(!normal.join("state/index.yaml").exists());
    let revision = env
        .command(&repo.path().join("scripts/dev-instrukt"), repo.path())
        .args(["config", "get", "--revision", "--global"])
        .output()
        .unwrap();
    assert!(revision.status.success());
    let revision = String::from_utf8(revision.stdout).unwrap();
    env.command(&repo.path().join("scripts/dev-instrukt"), repo.path())
        .args([
            "config",
            "patch",
            "--global",
            "--revision",
            revision.trim(),
            "--yaml",
            "ticks: off",
        ])
        .output()
        .unwrap()
        .assert()
        .success();
    let edited = std::fs::read(private_a.join("instrukt.yaml")).unwrap();
    env.command(&repo.path().join("scripts/dev-instrukt"), repo.path())
        .args(["config", "get", "ticks", "--global"])
        .output()
        .unwrap()
        .assert()
        .success();
    assert_eq!(
        std::fs::read(private_a.join("instrukt.yaml")).unwrap(),
        edited
    );
    let second = std::fs::read(two.join(".instrukt-home/instrukt.yaml")).unwrap();
    env.command(&repo.path().join("scripts/dev-instrukt"), repo.path())
        .args(["secrets", "generate", "GENERATED"])
        .output()
        .unwrap()
        .assert()
        .success();
    assert_eq!(
        std::fs::read(two.join(".instrukt-home/instrukt.yaml")).unwrap(),
        second
    );
    assert_eq!(
        std::fs::read(normal.join("instrukt.yaml")).unwrap(),
        machine_config
    );
    assert!(!normal.join("state/index.yaml").exists());
    assert!(normal.join("secrets.env").exists());
    assert!(private_a.join("secrets.env").exists());
    assert!(
        std::fs::read(normal.join("secrets.env")).unwrap() == original_secrets,
        "machine secrets changed"
    );
    assert!(!private_b.join("secrets.env").exists());
}
