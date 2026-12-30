//! `project/instrukt/spec/feature/configuration/configuration-editing`:
//! `instrukt config init|get|patch` — revision checks, whole-document
//! validation and atomic writes — and `instrukt config schema`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use std::path::Path;

use assert_cmd::assert::Assert;
use common::{Repo, TestEnv};
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION, SHIPPED_AGENTS};
use serde_yaml_ng::Value;

fn revision(env: &TestEnv, cwd: &Path) -> String {
    let out = env.run(cwd, ["config", "get", "--revision"]).success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let revision = text.trim().to_owned();
    assert!(!revision.is_empty(), "a revision is printed");
    revision
}

fn layer(repo: &Repo) -> Value {
    serde_yaml_ng::from_str(&repo.read("instrukt.yaml")).unwrap()
}

fn initialized(env: &TestEnv, name: &str) -> Repo {
    let repo = env.git_repo(name);
    env.run(repo.path(), ["config", "init"]).success();
    repo
}

fn patch(env: &TestEnv, repo: &Repo, revision: &str, yaml: &str) -> Assert {
    env.run(
        repo.path(),
        ["config", "patch", "--revision", revision, "--yaml", yaml],
    )
}

// spec: project/instrukt/spec/feature/configuration/configuration-editing UC-CE1
#[test]
fn a_revision_checked_patch_preserves_settings_and_refuses_stale_or_invalid_changes() {
    let env = TestEnv::new();
    let repo = initialized(&env, "demo");
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  approvers: [owner]\n"),
    );
    let before = revision(&env, repo.path());
    assert_eq!(
        revision(&env, repo.path()),
        before,
        "stable while unchanged"
    );
    let untouched = layer(&repo);

    let patched = patch(
        &env,
        &repo,
        &before,
        "board: acme/7\ngithub:\n  repository: '{project}/{runtime.session_id}'\n",
    )
    .success();
    assert!(
        patched.get_output().stdout.is_empty(),
        "a patch prints nothing"
    );

    let after = revision(&env, repo.path());
    assert_ne!(after, before);
    let changed = layer(&repo);
    let mut expected = untouched;
    expected["board"] = Value::String("acme/7".into());
    expected["github"]["repository"] = Value::String("{project}/{runtime.session_id}".into());
    assert_eq!(changed, expected);

    // Another writer using the revision it originally read must read again.
    let content = repo.read("instrukt.yaml");
    let refused = patch(&env, &repo, &before, "board: acme/8").failure();
    let diagnostic = env
        .normalized_stderr(&refused)
        .replace(&before, "[ORIGINAL]")
        .replace(&after, "[CURRENT]");
    insta::assert_snapshot!("stale-revision", diagnostic);
    assert_eq!(repo.read("instrukt.yaml"), content);

    // A current revision does not authorize an invalid resulting document.
    let refused = patch(
        &env,
        &repo,
        &after,
        "runtimes: []\nboard: maybe\nactions:\n  echo: {command: echo, takes_files: not-a-bool}\n",
    )
    .failure();
    insta::assert_snapshot!("invalid-patch", env.normalized_stderr(&refused));
    assert_eq!(repo.read("instrukt.yaml"), content);
    assert_eq!(revision(&env, repo.path()), after);

    let not_a_mapping = patch(&env, &repo, &after, "- a list").failure();
    insta::assert_snapshot!(env.normalized_stderr(&not_a_mapping), @"instrukt: the patch is not a YAML mapping");
    assert_eq!(repo.read("instrukt.yaml"), content);

    // A null removes a key; the patch may come from a file or standard input.
    let file = env.path("patch.yaml");
    std::fs::write(&file, "board: ~\n").unwrap();
    env.run(
        repo.path(),
        [
            "config",
            "patch",
            "--revision",
            &after,
            "--from-file",
            file.to_str().unwrap(),
        ],
    )
    .success();
    expected.as_mapping_mut().unwrap().remove("board");
    assert_eq!(layer(&repo), expected);
    let third = revision(&env, repo.path());
    env.instrukt(repo.path())
        .args(["config", "patch", "--revision", &third])
        .write_stdin("github:\n  approvers: [maintainer]\n")
        .assert()
        .success();
    let approvers: Value = serde_yaml_ng::from_str("[maintainer]").unwrap();
    expected["github"]["approvers"] = approvers;
    assert_eq!(layer(&repo), expected);
}

// spec: project/instrukt/spec/feature/configuration/configuration-editing UC-CE2
#[test]
fn a_machine_and_its_projects_are_initialized_and_existing_configuration_is_respected() {
    let env = TestEnv::new();
    let outside = env.path("");
    let before = env
        .run(
            &outside,
            [
                "config",
                "patch",
                "--global",
                "--revision",
                "r",
                "--yaml",
                "ticks: 'off'",
            ],
        )
        .failure();
    insta::assert_snapshot!("global-patch-before-init", env.normalized_stderr(&before));

    env.run(&outside, ["config", "init", "--global"]).success();
    let global: Value = serde_yaml_ng::from_str(
        &std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap(),
    )
    .unwrap();
    assert_eq!(global["schema_version"], Value::from(GLOBAL_SCHEMA_VERSION));
    assert!(
        global.get("project").is_none(),
        "a machine needs no project identity"
    );
    env.run(&outside, ["config", "validate", "--global"])
        .success();
    // Configure global `llm.screening` so default-on `modules.todos` validates cleanly for the adopted project below.
    let global_rev = common::stdout(
        &env.run(&outside, ["config", "get", "--global", "--revision"])
            .success(),
    );
    env.run(
        &outside,
        [
            "config",
            "patch",
            "--global",
            "--revision",
            global_rev.trim(),
            "--yaml",
            "llm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
        ],
    )
    .success();

    let global_path = env.instrukt_home().join("instrukt.yaml");
    let configured = std::fs::read(&global_path).unwrap();
    env.run(&outside, ["config", "init", "--global"]).success();
    assert_eq!(std::fs::read(&global_path).unwrap(), configured);

    // A project is named after its folder.
    let repo = env.git_repo("My Project_v2");
    repo.git([
        "remote",
        "add",
        "origin",
        "https://github.com/acme/my-project-v2.git",
    ]);
    repo.git(["config", "branch.main.remote", "origin"]);
    let before = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                "r",
                "--yaml",
                "board: acme/7",
            ],
        )
        .failure();
    insta::assert_snapshot!("project-patch-before-init", env.normalized_stderr(&before));
    env.run(repo.path(), ["config", "init"]).success();
    assert_eq!(
        repo.read("instrukt.yaml"),
        format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: my-project-v2\n")
    );
    env.run(repo.path(), ["config", "validate"]).success();

    // Existing configuration at the current schema is kept as it was.
    let current = format!(
        "# my notes\nschema_version: {PROJECT_SCHEMA_VERSION}\nproject: chosen\nboard: acme/7\n"
    );
    repo.write("instrukt.yaml", &current);
    env.run(repo.path(), ["config", "init"]).success();
    assert_eq!(repo.read("instrukt.yaml"), current);

    // An older project is migrated without losing settings.
    let legacy = format!(
        "schema_version: {}\nproject: chosen\nboard: acme/7\n",
        PROJECT_SCHEMA_VERSION - 1
    );
    repo.write("instrukt.yaml", &legacy);
    env.run(repo.path(), ["config", "init"]).success();
    let mut migrated: Value = serde_yaml_ng::from_str(&legacy).unwrap();
    migrated["schema_version"] = Value::from(PROJECT_SCHEMA_VERSION);
    assert_eq!(layer(&repo), migrated);

    // Configuration of a newer schema is refused and left alone.
    let newer = format!(
        "schema_version: {}\nproject: newer\n",
        PROJECT_SCHEMA_VERSION + 1
    );
    let newer_repo = env.git_repo("newer");
    newer_repo.write("instrukt.yaml", &newer);
    let refused = env.run(newer_repo.path(), ["config", "init"]).failure();
    insta::assert_snapshot!("newer-schema", env.normalized_stderr(&refused));
    assert_eq!(newer_repo.read("instrukt.yaml"), newer);

    // A linked worktree is named after the primary worktree.
    let primary = env.git_repo("primary-checkout");
    primary.write("README.md", "x\n");
    primary.commit("feat: start");
    let linked = env.path("linked-elsewhere");
    primary.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "side",
        linked.to_str().unwrap(),
    ]);
    env.run(&linked, ["config", "init"]).success();
    assert_eq!(
        std::fs::read_to_string(linked.join("instrukt.yaml")).unwrap(),
        format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: primary-checkout\n")
    );

    // A folder that normalizes to no identity is refused.
    let unnamed = env.git_repo("___");
    let refused = env.run(unnamed.path(), ["config", "init"]).failure();
    insta::assert_snapshot!("empty-slug", env.normalized_stderr(&refused));
    assert!(!unnamed.path().join("instrukt.yaml").exists());

    // Machine-owned migration belongs to install, not config init.
    let file = env.instrukt_home().join("instrukt.yaml");
    let original = "schema_version: 17\n";
    std::fs::write(&file, original).unwrap();
    let refused = env.run(&outside, ["config", "init", "--global"]).failure();
    insta::assert_snapshot!(String::from_utf8_lossy(&refused.get_output().stderr).replace(file.to_str().unwrap(), "[GLOBAL]"), @"instrukt: [GLOBAL] has schema_version 17, older than the current 19; migrate it with `instrukt install`");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

/// The Slack app manifest `project/instrukt/spec/feature/company/slack-connector`
/// gives in full (`### The Slack app`).
const SPECIFIED_SLACK_MANIFEST: &str = r#"display_information:
  name: office
  description: The company's agent. Tag it in a channel or message it directly.
features:
  app_home:
    home_tab_enabled: false
    messages_tab_enabled: true
    messages_tab_read_only_enabled: false
  bot_user:
    display_name: office
    always_online: true
oauth_config:
  scopes:
    bot:
      - app_mentions:read
      - chat:write
      - channels:history
      - channels:join
      - channels:manage
      - channels:read
      - files:read
      - groups:history
      - groups:read
      - im:history
      - im:read
      - reactions:write
      - users:read
      - users:read.email
settings:
  event_subscriptions:
    bot_events:
      - app_mention
      - message.channels
      - message.groups
      - message.im
      - team_join
  interactivity:
    is_enabled: false
  org_deploy_enabled: false
  socket_mode_enabled: true
  token_rotation_enabled: false
"#;

// spec: project/instrukt/spec/feature/configuration/configuration-editing UC-CE4
#[test]
fn an_operators_agent_learns_from_the_program_what_a_company_home_can_declare() {
    let env = TestEnv::new();
    let here = env.path("");
    let schema = |path: &[&str]| {
        let mut args = vec!["config", "schema", "--company", "acme"];
        args.extend_from_slice(path);
        env.run(&here, args)
    };

    // The help of the configuration command names the verb.
    insta::assert_snapshot!(
        "config-help",
        common::stdout(&env.run(&here, ["config", "-h"]).success())
    );

    // Every key of a company home, its connector kinds' setup and its
    // services' fields, with no company home on the computer.
    let whole = common::stdout(&schema(&[]).success());
    insta::assert_snapshot!("company-home-schema", whole);
    assert!(
        !env.instrukt_home().join("companies/acme").exists(),
        "asking reads no home and creates none"
    );

    // A path shows that key and what lies under it.
    insta::assert_snapshot!(
        "company-connectors-schema",
        common::stdout(&schema(&["connectors"]).success())
    );
    insta::assert_snapshot!(
        "company-slack-connector-schema",
        common::stdout(&schema(&["connectors.slack"]).success())
    );
    insta::assert_snapshot!(
        "company-teams-connector-schema",
        common::stdout(&schema(&["connectors.teams"]).success())
    );

    // The JSON Schema carries the same setup, the specification's manifest in
    // full, and the token fields a Slack entry requires.
    let json: serde_json::Value = serde_json::from_str(&common::stdout(
        &schema(&["--json", "connectors.slack"]).success(),
    ))
    .unwrap();
    let setup = json["description"].as_str().unwrap();
    let (_, manifest) = setup.split_once("\nManifest:\n").unwrap();
    assert_eq!(
        serde_yaml_ng::from_str::<Value>(manifest).unwrap(),
        serde_yaml_ng::from_str::<Value>(SPECIFIED_SLACK_MANIFEST).unwrap()
    );
    assert_eq!(
        json["required"],
        serde_json::json!(["handle", "app_token", "bot_token"])
    );
    let teams_json: serde_json::Value = serde_json::from_str(&common::stdout(
        &schema(&["--json", "connectors.teams"]).success(),
    ))
    .unwrap();
    let teams_setup = teams_json["description"].as_str().unwrap();
    let (_, teams_manifest) = teams_setup.split_once("\nManifest:\n").unwrap();
    let parsed_teams_manifest: serde_json::Value = serde_json::from_str(teams_manifest).unwrap();
    assert_eq!(parsed_teams_manifest["bots"][0]["supportsFiles"], true);
    assert_eq!(
        teams_json["required"],
        serde_json::json!(["handle", "tenant_id", "app_id", "app_secret"])
    );
    let whole_json: serde_json::Value =
        serde_json::from_str(&common::stdout(&schema(&["--json"]).success())).unwrap();
    assert_eq!(
        whole_json["properties"]["connectors"]["properties"]["slack"],
        json
    );
    assert_eq!(
        whole_json["properties"]["connectors"]["properties"]["teams"],
        teams_json
    );
    let whatsapp_json: serde_json::Value = serde_json::from_str(&common::stdout(
        &schema(&["--json", "connectors.whatsapp"]).success(),
    ))
    .unwrap();
    let whatsapp_setup = whatsapp_json["description"].as_str().unwrap();
    assert!(whatsapp_setup.contains("phone_number_id"));
    assert!(whatsapp_setup.contains("admit: public_visitors"));
    assert_eq!(
        whatsapp_json["required"],
        serde_json::json!([
            "handle",
            "phone_number_id",
            "access_token",
            "app_secret",
            "verify_token"
        ])
    );
    assert_eq!(
        whole_json["properties"]["connectors"]["properties"]["whatsapp"],
        whatsapp_json
    );
    assert_eq!(
        whatsapp_json["properties"]["phone_number_id"]["pattern"],
        serde_json::json!("^[0-9]{1,32}$")
    );
    assert_eq!(
        whatsapp_json["properties"]["api_version"]["pattern"],
        serde_json::json!("^v[0-9]{1,3}\\.[0-9]{1,3}$")
    );
    // And a member entry as validation reads it.
    let members: serde_json::Value =
        serde_json::from_str(&common::stdout(&schema(&["--json", "members"]).success())).unwrap();
    assert_eq!(whole_json["properties"]["members"], members);
    let entry = &members["additionalProperties"];
    assert_eq!(entry["required"], serde_json::json!(["email"]));
    assert_eq!(entry["additionalProperties"], serde_json::json!(false));

    // What it shows is what validation admits: a Slack entry with exactly the
    // fields shown is accepted, and one the entry cannot take is refused.
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    let company_patch = |yaml: &str| {
        let revision = common::stdout(
            &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
                .success(),
        );
        env.run(
            &here,
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                revision.trim(),
                "--yaml",
                yaml,
            ],
        )
    };
    // The token fields' values are written as the schema says they are.
    for name in [
        "SLACK_APP_TOKEN",
        "SLACK_BOT_TOKEN",
        "TEAMS_APP_SECRET",
        "TEAMS_SUPPORT_SECRET",
    ] {
        env.instrukt(&here)
            .args(["secrets", "set", name, "--company", "acme"])
            .write_stdin("token")
            .assert()
            .success();
    }
    company_patch(
        "connectors: {slack: {handle: '@acme', app_token: '${SLACK_APP_TOKEN}', bot_token: '${SLACK_BOT_TOKEN}', context_messages: 10}, teams: {handle: '@office', tenant_id: '11111111-1111-1111-1111-111111111111', app_id: '22222222-2222-2222-2222-222222222222', app_secret: '${TEAMS_APP_SECRET}', admin_group_ids: ['33333333-3333-3333-3333-333333333333'], context_messages: 20}, support: {kind: teams, handle: '@support', tenant_id: '11111111-1111-1111-1111-111111111111', app_id: '44444444-4444-4444-4444-444444444444', app_secret: '${TEAMS_SUPPORT_SECRET}'}}",
    )
    .success();
    let validation =
        env.normalized_stdout(&env.run(&here, ["config", "validate", "--company", "acme"]));
    insta::assert_snapshot!("company-connectors-validate", validation);
    company_patch("connectors: {teams: {unknown_field: 'x'}}").failure();
    company_patch(
        "connectors: {whatsapp: {handle: '@wa', phone_number_id: 'not-a-number-123', access_token: '${WA_TOKEN}', app_secret: '${WA_SECRET}', verify_token: '${WA_VERIFY}'}}",
    )
    .failure();
    company_patch(
        "connectors: {whatsapp: {handle: '@wa', phone_number_id: '15550001111', api_version: 'v22.0/../evil', access_token: '${WA_TOKEN}', app_secret: '${WA_SECRET}', verify_token: '${WA_VERIFY}'}}",
    )
    .failure();
    company_patch(
        "connectors: {whatsapp: {handle: '@wa', phone_number_id: '15550001111', api_version: '22.0', access_token: '${WA_TOKEN}', app_secret: '${WA_SECRET}', verify_token: '${WA_VERIFY}'}}",
    )
    .failure();
    let refused =
        company_patch("connectors: {slack: {signing_secret: '${SLACK_SIGNING}'}}").failure();
    insta::assert_snapshot!(
        "company-undeclarable-connector-field",
        env.normalized_stderr(&refused)
    );

    // A key a company home cannot declare names the keys it can declare there.
    let unknown = schema(&["board"]).failure();
    insta::assert_snapshot!(
        "company-schema-undeclarable-key",
        env.normalized_stderr(&unknown)
    );
}

// Smoke/wiring: `config get|patch --agents` reaches the real CLI in a bound
// agent session without pre-patch entry convergence or caller-load migration.
#[test]
fn config_agents_reads_and_patches_a_full_copy_in_a_bound_session() {
    let yaml = |text: &str| serde_yaml_ng::from_str::<Value>(text).unwrap();
    let handler = crate::fixtures::handler::Handler::activate(None, |_| {});
    let mut full = yaml(SHIPPED_AGENTS);
    let (other_role, reversed_order) = full["roles"]
        .as_mapping()
        .unwrap()
        .iter()
        .find_map(|(name, entry)| {
            let role = name.as_str()?;
            if matches!(role, "builder" | "plan-reviewer") {
                return None;
            }
            let order = entry.get("candidates")?.as_sequence()?;
            if order.len() < 2 {
                return None;
            }
            let mut reversed = order.clone();
            reversed.reverse();
            Some((role.to_owned(), reversed))
        })
        .expect("shipped agents defines a multi-profile role besides builder and plan-reviewer");
    full["roles"][other_role.as_str()]["candidates"] = Value::Sequence(reversed_order.clone());
    let agents_path = handler.computer.env.instrukt_home().join("agents.yaml");
    std::fs::write(&agents_path, serde_yaml_ng::to_string(&full).unwrap()).unwrap();

    let agents_rev = common::stdout(
        &handler
            .call(&["config", "get", "--agents", "--revision"])
            .assert()
            .success(),
    );
    let plan_reviewer_before = common::stdout(
        &handler
            .call(&["config", "get", "--agents", "roles.plan-reviewer", "--json"])
            .assert()
            .success(),
    );
    let patched = handler
        .call(&[
            "config",
            "patch",
            "--agents",
            "--revision",
            agents_rev.trim(),
            "--yaml",
            "roles: {builder: {candidates: [{profile: codex, model: 'gpt-{project}', effort: high}]}}\n",
        ])
        .assert()
        .success();
    assert!(
        patched.get_output().stdout.is_empty(),
        "an agents patch prints nothing"
    );

    let mut expected_stored = yaml(
        "schema_version: 5\nroles: {builder: {candidates: [{profile: codex, model: 'gpt-{project}', effort: high}]}}\n",
    );
    expected_stored["roles"][other_role.as_str()] = yaml("{}");
    expected_stored["roles"][other_role.as_str()]["candidates"] = Value::Sequence(reversed_order);
    assert_eq!(
        yaml(&std::fs::read_to_string(&agents_path).unwrap()),
        expected_stored
    );
    assert_eq!(
        common::stdout(
            &handler
                .call(&["config", "get", "--agents", "roles.plan-reviewer", "--json"])
                .assert()
                .success(),
        ),
        plan_reviewer_before
    );
    insta::assert_snapshot!(
        common::stdout(
            &handler
                .call(&["config", "get", "--agents", "roles.builder.candidates.0.model"])
                .assert()
                .success(),
        ),
        @"gpt-{project}\n"
    );
}

// spec: project/instrukt/spec/feature/configuration/configuration-editing UC-CE5
#[test]
fn company_config_commands_address_linked_worktree_while_reading_home_secrets() {
    let env = TestEnv::new();
    let outside = env.path("");

    // Set up global NATS declaration and `company-agent` procedure so
    // `config validate --company acme` evaluates connector prerequisites cleanly.
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nnats: {{}}\n"),
    )
    .unwrap();
    crate::fixtures::conversing::publish_company_procedure(&env);

    // Set up primary company home `acme` as a git repository with protected
    // secrets on disk and a minimal project index for `AGENTS.md` rendering.
    env.run(&outside, ["config", "init", "--company", "acme"])
        .success();
    for (name, val) in [
        ("SLACK_APP_TOKEN", "xapp-home-secret"),
        ("SLACK_BOT_TOKEN", "xoxb-home-secret"),
    ] {
        env.instrukt(&outside)
            .args(["secrets", "set", name, "--company", "acme"])
            .write_stdin(val)
            .assert()
            .success();
    }
    let company_home = env.instrukt_home().join("companies/acme");
    std::fs::write(
        company_home.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(company_home.join("docs/project")).unwrap();
    std::fs::write(
        company_home.join("docs/project/index.yaml"),
        "expanded: []\n",
    )
    .unwrap();
    env.git(&company_home, ["init", "--quiet", "--initial-branch=main"]);
    env.run(&company_home, ["docs", "render"]).success();
    env.git(&company_home, ["add", "-A"]);
    env.git(&company_home, ["commit", "--quiet", "-m", "init acme"]);
    let primary_before = std::fs::read(company_home.join("company.yaml")).unwrap();

    // Create a linked worktree of `company-acme` and place a decoy
    // `secrets.env` in it to prove secrets always resolve from `~/.instrukt/companies/acme/secrets.env`.
    let worktree = env.path("acme-worktree");
    env.git(
        &company_home,
        [
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feat/company-edit",
            worktree.to_str().unwrap(),
        ],
    );
    let wt_subdir = worktree.join("docs/project");
    std::fs::write(worktree.join("secrets.env"), "OTHER_ONLY=decoy\n").unwrap();

    // `config get --company acme` and `--revision` inside the linked worktree
    // address `<worktree>/company.yaml`.
    let wt_rev = common::stdout(
        &env.run(
            &wt_subdir,
            ["config", "get", "--company", "acme", "--revision"],
        )
        .success(),
    );
    let wt_rev = wt_rev.trim();

    // `config patch --company acme` patches `<worktree>/company.yaml` and validates
    // `${SLACK_APP_TOKEN}` / `${SLACK_BOT_TOKEN}` against `~/.instrukt/companies/acme/secrets.env`,
    // leaving `~/.instrukt/companies/acme/company.yaml` untouched.
    env.run(
        &wt_subdir,
        [
            "config",
            "patch",
            "--company",
            "acme",
            "--revision",
            wt_rev,
            "--yaml",
            "connectors:\n  slack:\n    handle: '@acme'\n    app_token: '${SLACK_APP_TOKEN}'\n    bot_token: '${SLACK_BOT_TOKEN}'\n",
        ],
    )
    .success();
    assert_eq!(
        std::fs::read(company_home.join("company.yaml")).unwrap(),
        primary_before,
        "patching in linked worktree must leave primary company home untouched"
    );
    let got_handle = env
        .run(
            &wt_subdir,
            [
                "config",
                "get",
                "--company",
                "acme",
                "connectors.slack.handle",
            ],
        )
        .success();
    insta::assert_snapshot!(common::stdout(&got_handle), @"@acme");

    // Outside the worktree, `get --company acme` still sees the primary checkout without `connectors`.
    let outside_connectors = env
        .run(
            &outside,
            ["config", "get", "--company", "acme", "connectors"],
        )
        .failure();
    insta::assert_snapshot!(
        env.normalized_stderr(&outside_connectors),
        @"instrukt: `connectors` does not exist: no `connectors` in the configuration"
    );

    // `config validate --company acme` inside the worktree validates `<worktree>/company.yaml`
    // and checks `AGENTS.md` rendering against `<worktree>` (reporting an `AGENTS.override.md`
    // placed in `<worktree>` while leaving primary clean).
    std::fs::write(worktree.join("AGENTS.override.md"), "override\n").unwrap();
    let override_validate = env
        .run(&wt_subdir, ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        common::stdout(&override_validate),
        @"AGENTS.override.md: Codex reads it in place of AGENTS.md, so it hides every committed update; instrukt never deletes it, so remove it unless it is your own"
    );
    std::fs::remove_file(worktree.join("AGENTS.override.md")).unwrap();
    env.run(&worktree, ["docs", "render"]).success();
    env.run(&wt_subdir, ["config", "validate", "--company", "acme"])
        .success();

    // `config init --company acme` inside a worktree where `company.yaml` is absent
    // creates `<worktree>/company.yaml` without altering primary.
    std::fs::remove_file(worktree.join("company.yaml")).unwrap();
    env.run(&wt_subdir, ["config", "init", "--company", "acme"])
        .success();
    assert!(worktree.join("company.yaml").is_file());
    assert_eq!(
        std::fs::read(company_home.join("company.yaml")).unwrap(),
        primary_before
    );
}

#[test]
fn global_schema_text_shows_screening_array_item_fields_and_timeout() {
    let env = TestEnv::new();
    let readable = env.normalized_stdout(
        &env.run(
            env.home(),
            ["config", "schema", "--global", "llm.screening"],
        )
        .success(),
    );
    insta::assert_snapshot!(readable, @"
    llm.screening (list of object, optional) — Non-empty ordered failover list of OpenAI-compatible chat-completions endpoints used by capability-free calls and `instrukt is-safe` (a single endpoint is a one-entry list; every configured entry may receive complete prompts).
    llm.screening.<index>.api_key (${NAME} secret reference, optional) — Optional API key for this screening endpoint (omit for local servers that need no key); an exact ${NAME} reference into the machine's secrets file `~/.instrukt/secrets.env`, its value written with `instrukt secrets set <NAME>`
    llm.screening.<index>.model (string, required) — Non-empty model identifier served by the endpoint. Bring a plain model with no built-in search or browsing; instrukt performs no runtime check on which model is configured.
    llm.screening.<index>.timeout (integer, optional, default 45) — Per-request HTTP timeout in whole seconds.
    llm.screening.<index>.url (string, required) — Base URL of an OpenAI-compatible chat-completions service (`https://...`, or loopback `http://...`) with no embedded credentials, query, or fragment.
    ");
}
