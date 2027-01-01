//! Company homes through the real binary: their documents, their own
//! secrets and the receiver resolving each company's signing value from its
//! own home alone.
#![allow(clippy::unwrap_used, reason = "test setup and assertions")]

use crate::common;
use crate::fixtures::event_transport::Computer;
use crate::fixtures::webhooks::{self as hooks, BODY, Receiver, SECRET, declare};
use common::TestEnv;
use common::nats::NatsServer;

/// Creates the company home `name` through `config init --company` and
/// applies `settings` to it with a revision-checked patch.
fn company(env: &TestEnv, name: &str, settings: Option<&str>) {
    let here = env.path("");
    env.run(&here, ["config", "init", "--company", name])
        .success();
    if let Some(settings) = settings {
        let revision = crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", name, "--revision"])
                .success(),
        );
        env.run(
            &here,
            [
                "config",
                "patch",
                "--company",
                name,
                "--revision",
                revision.trim(),
                "--yaml",
                settings,
            ],
        )
        .success();
    }
}

fn secret(env: &TestEnv, company: &str, name: &str, value: &str) {
    env.instrukt(&env.path(""))
        .args(["secrets", "set", name, "--company", company])
        .write_stdin(value)
        .assert()
        .success();
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH1
#[test]
fn a_company_is_added_beside_the_others_and_a_misnamed_folder_is_no_company() {
    let env = TestEnv::new();
    let here = env.path("");
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    company(
        &env,
        "northwind",
        Some("{webhooks: {erp: {verify: native, secret: '${NORTHWIND_HOOK}'}}}"),
    );
    let northwind = env.instrukt_home().join("companies/northwind/company.yaml");
    let before = std::fs::read(&northwind).unwrap();

    company(
        &env,
        "acme",
        Some("{webhooks: {erp: {verify: native, secret: '${ACME_HOOK}'}}}"),
    );
    // The company's settings read back by its name, its reference unexpanded.
    insta::assert_snapshot!(
        "company-settings",
        crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", "acme"])
                .success()
        )
    );
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();
    // A repeated init keeps the home as it is.
    let acme = env.instrukt_home().join("companies/acme/company.yaml");
    let created = std::fs::read(&acme).unwrap();
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    assert_eq!(std::fs::read(&acme).unwrap(), created);
    assert_eq!(std::fs::read(&northwind).unwrap(), before);

    let misnamed = env.instrukt_home().join("companies/misnamed");
    std::fs::create_dir_all(&misnamed).unwrap();
    std::fs::write(
        misnamed.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let home = env.instrukt_home().display().to_string();
    let findings = env
        .run(&here, ["config", "validate", "--company", "misnamed"])
        .failure();
    insta::assert_snapshot!(
        "misnamed-company-findings",
        crate::common::lossy_stdout(&findings).replace(&home, "[INSTRUKT_HOME]")
    );
    let read = env
        .run(&here, ["config", "get", "--company", "misnamed"])
        .failure();
    let refusal =
        String::from_utf8_lossy(&read.get_output().stderr).replace(&home, "[INSTRUKT_HOME]");
    insta::assert_snapshot!("misnamed-company-read", refusal);
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH2
#[test]
fn each_company_resolves_its_own_secret_and_never_the_machines_or_anothers() {
    let computer = Computer::new();
    let nats = NatsServer::new();
    // The machine's file holds HOOK_KEY too; the companies reuse the name.
    declare(&computer, "{erp: {verify: native, secret: '${HOOK_KEY}'}}");
    let receiver = Receiver::start(&computer, &nats);
    let env = &computer.env;
    let values = [
        ("acme", "acme-signing-value"),
        ("northwind", "northwind-signing-value"),
    ];
    for (name, value) in values {
        env.run(&env.path(""), ["config", "init", "--company", name])
            .success();
        secret(env, name, "HOOK_KEY", value);
        company(
            env,
            name,
            Some("{webhooks: {erp: {verify: native, secret: '${HOOK_KEY}'}}}"),
        );
    }
    // A home whose own file lacks the value gets none from the machine.
    company(env, "bare", None);
    secret(env, "bare", "OTHER", "unrelated-value");
    std::fs::write(
        env.instrukt_home().join("companies/bare/company.yaml"),
        format!(
            "schema_version: {}\ncompany: bare\nwebhooks: {{erp: {{verify: native, secret: '${{HOOK_KEY}}'}}}}\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();

    let route = |name: &str| format!("/hooks/inbound/company/{name}/erp");
    receiver.stores_signed(&route("acme"), BODY, values[0].1);
    receiver.stores_signed(&route("northwind"), BODY, values[1].1);
    for wrong in [values[1].1, SECRET] {
        receiver.stores_signed(&route("acme"), BODY, wrong);
    }
    receiver.stores_signed(&route("bare"), BODY, SECRET);
    hooks::react(env);
    assert_eq!(hooks::events(&nats).len(), 2);
    assert_eq!(
        hooks::refusals(&computer),
        ["company/acme/erp unauthenticated 2"]
    );
    assert_eq!(hooks::waiting(&nats), 1);

    // Reads and the finding name references and homes, never a value.
    let home = env.instrukt_home().display().to_string();
    let mut output = String::new();
    for name in ["acme", "northwind", "bare"] {
        output.push_str(&crate::common::lossy_stdout(
            &env.run(
                &env.path(""),
                ["config", "get", "--company", name, "--json"],
            )
            .success(),
        ));
    }
    let validated = env
        .run(&env.path(""), ["config", "validate", "--company", "bare"])
        .failure();
    output.push_str(&crate::common::lossy_stdout(&validated));
    output.push_str(&String::from_utf8_lossy(&validated.get_output().stderr));
    insta::assert_snapshot!(
        "company-secrets-undisclosed",
        output.replace(&home, "[INSTRUKT_HOME]")
    );
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH3
#[test]
fn members_are_listed_with_their_addresses_and_logins_as_references_and_a_shared_address_is_refused()
 {
    let env = TestEnv::new();
    let here = env.path("");
    company(
        &env,
        "acme",
        Some(
            "{members: {steven: {name: Steven Example, email: steven@example.com, credentials: {erpnext: '${STEVEN_ERPNEXT_LOGIN}'}}, anna: {email: anna@example.com}}}",
        ),
    );
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();
    insta::assert_snapshot!(
        "company-members",
        crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", "acme", "members"])
                .success()
        )
    );
    // A second member listing the same address, written in other case, is
    // refused, naming both.
    let revision = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
            .success(),
    );
    let refused = env
        .run(
            &here,
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                revision.trim(),
                "--yaml",
                "{members: {bram: {email: Steven@Example.com, credentials: {erpnext: plain-password}}}}",
            ],
        )
        .failure();
    let home = env.instrukt_home().display().to_string();
    insta::assert_snapshot!(
        "company-members-refused",
        String::from_utf8_lossy(&refused.get_output().stderr).replace(&home, "[INSTRUKT_HOME]")
    );
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH4
#[test]
fn a_companys_secrets_stay_out_of_its_repository() {
    let env = TestEnv::new();
    company(&env, "acme", None);
    secret(&env, "acme", "ERP_TOKEN", "erp-token-value");
    let dir = env.instrukt_home().join("companies/acme");
    // A home set up before its ignore lines were written: an existing
    // settings document in a git repository whose .gitignore holds only the
    // operator's own line.
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    std::fs::create_dir_all(dir.join("projects/erp")).unwrap();
    std::fs::write(dir.join("projects/erp/README.md"), "a checkout\n").unwrap();
    std::fs::create_dir_all(dir.join(".instrukt")).unwrap();
    std::fs::write(dir.join(".instrukt/state"), "local\n").unwrap();
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs/index.yaml"), "expanded: []\n").unwrap();
    env.git(&dir, ["init", "--quiet", "--initial-branch=main"]);
    env.run(&env.path(""), ["config", "init", "--company", "acme"])
        .success();
    insta::assert_snapshot!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), @r"
    *.log
    /secrets.env
    /projects/
    /.instrukt/
    ");
    // Before company.yaml is tracked in git, validating the company flags it.
    let untracked = env
        .run(&env.path(""), ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        env.normalized_stdout(&untracked),
        @"[TMP]/home/.instrukt/companies/acme/company.yaml: repository: the home's repository does not track it; stage `company.yaml` and commit"
    );
    env.git(&dir, ["add", "-A"]);
    insta::assert_snapshot!(env.git(&dir, ["diff", "--cached", "--name-only"]), @r"
    .gitignore
    company.yaml
    docs/index.yaml
    ");
    env.run(&env.path(""), ["config", "validate", "--company", "acme"])
        .success();
    // The secrets file tracked anyway: validating the company names it.
    env.git(&dir, ["add", "-f", "secrets.env"]);
    let validated = env
        .run(&env.path(""), ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        env.normalized_stdout(&validated),
        @"[TMP]/home/.instrukt/companies/acme/secrets.env: repository: the home's repository tracks it; it stays on this computer, so untrack it with `git rm -r --cached` and commit"
    );
    // Untracking secrets.env and re-ignoring company.yaml still flags
    // company.yaml even though it is already tracked (`--no-index`).
    env.git(&dir, ["rm", "--cached", "--quiet", "secrets.env"]);
    let ignore_before = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
    std::fs::write(
        dir.join(".gitignore"),
        format!("{ignore_before}/company.yaml\n"),
    )
    .unwrap();
    let ignored = env
        .run(&env.path(""), ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        env.normalized_stdout(&ignored),
        @"[TMP]/home/.instrukt/companies/acme/company.yaml: repository: the home's repository ignores it in `.gitignore`; remove `/company.yaml` from `.gitignore` and commit"
    );
    std::fs::write(dir.join(".gitignore"), &ignore_before).unwrap();
    env.run(&env.path(""), ["config", "validate", "--company", "acme"])
        .success();
}

/// A computer whose fake GitHub serves the owning organisation `homes`, the
/// project App installed on it with repository administration, and
/// `acme-admin`, a person's account; git reaches the fake's repositories in
/// the test's `remotes/` folder; instrukt's hook sections find the built
/// binary.
fn company_computer() -> (TestEnv, common::github::FakeGitHub, std::path::PathBuf) {
    let mut env = TestEnv::new();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    let github = env.with_fake_github();
    github
        .set_installation_permissions(
            1,
            serde_json::json!({"issues":"write","contents":"write","pull_requests":"write","checks":"read","statuses":"read","metadata":"read","organization_projects":"write","administration":"write"}),
        ).unwrap()
        .install_on_org("homes").unwrap()
        .set_account("homes", "Organization").unwrap()
        .set_account("acme-admin", "User").unwrap()
        .set_account("ana", "User").unwrap();
    let remotes = env.route_github_remotes(&github.url());
    github.serve_remotes(&remotes).unwrap();
    (env, github, remotes)
}

/// Declares `org` as the owning organisation through a revision-checked
/// global patch.
fn declare_owner(env: &TestEnv, org: &str) {
    let here = env.path("");
    let revision = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--global", "--revision"])
            .success(),
    );
    env.run(
        &here,
        [
            "config",
            "patch",
            "--global",
            "--revision",
            revision.trim(),
            "--yaml",
            &format!("{{github: {{org: {org}}}}}"),
        ],
    )
    .success();
}

/// The GitHub calls the fake recorded that change something.
fn writes(github: &common::github::FakeGitHub) -> Vec<String> {
    github
        .requests()
        .unwrap()
        .into_iter()
        .filter(|request| request.method != "GET" && !request.issues_token())
        .filter(|request| request.path != "/graphql")
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// Every file the commit `main` of the bare repository `remote` holds.
fn files_on_main(env: &TestEnv, remote: &std::path::Path) -> Vec<String> {
    env.git(remote, ["ls-tree", "-r", "--name-only", "main"])
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

/// The text `main` of the bare repository `remote` holds at `path`.
fn on_main(env: &TestEnv, remote: &std::path::Path, path: &str) -> String {
    env.git(remote, ["show", &format!("main:{path}")])
}

/// `text` with the test's own temporary folder, as written and as resolved,
/// replaced by one placeholder, so a snapshot holds no machine path.
fn scrubbed(env: &TestEnv, text: &str) -> String {
    let base = env.path("");
    let base = base.to_str().unwrap().trim_end_matches('/');
    let resolved = std::fs::canonicalize(base).unwrap();
    env.normalized_text(&text.replace(resolved.to_str().unwrap(), "[TMP]"))
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH5
#[test]
fn adding_a_company_generates_its_home_the_same_as_every_other() {
    let (env, github, remotes) = company_computer();
    let add = [
        "init",
        "--company",
        "acme",
        "--name",
        "Acme",
        "--admin",
        "acme-admin",
    ];
    let acme_home = env.instrukt_home().join("companies/acme");

    // No organisation is declared: nothing is created, and the operator is
    // told the organisation is a prerequisite.
    let refused = env.run(&env.path(""), add).failure();
    insta::assert_snapshot!(
        "no-owner-refused",
        scrubbed(&env, &crate::common::lossy_stderr(&refused))
    );
    // The declared owner is a person's account: refused the same way.
    let machine = env.instrukt_home().join("instrukt.yaml");
    let declared = std::fs::read_to_string(&machine).unwrap();
    let mut layer: serde_yaml_ng::Value = serde_yaml_ng::from_str(&declared).unwrap();
    layer["github"]["org"] = "ana".into();
    std::fs::write(&machine, serde_yaml_ng::to_string(&layer).unwrap()).unwrap();
    let refused = env.run(&env.path(""), add).failure();
    insta::assert_snapshot!(
        "personal-owner-refused",
        scrubbed(&env, &crate::common::lossy_stderr(&refused))
    );
    std::fs::write(&machine, &declared).unwrap();
    assert_eq!(writes(&github), Vec::<String>::new());
    assert!(!acme_home.exists());
    assert!(!remotes.join("homes").exists());

    // The operator declares the owning organisation; their agent adds the
    // company from a working directory inside another company's home, in a
    // repository whose configuration cannot be read, which refuses no one.
    declare_owner(&env, "homes");
    let elsewhere = env
        .instrukt_home()
        .join("companies/globex-old/projects/tool");
    std::fs::create_dir_all(&elsewhere).unwrap();
    env.git(&elsewhere, ["init", "--quiet"]);
    std::fs::write(elsewhere.join("instrukt.yaml"), "schema_version: [\n").unwrap();
    let added = env.run(&elsewhere, add).success();
    insta::assert_snapshot!(
        "company-created",
        scrubbed(&env, &crate::common::lossy_stdout(&added))
    );

    // The organisation holds the company's private repository, named after
    // its key, holding the company skeleton.
    let remote = remotes.join("homes/company-acme.git");
    // Each file of the skeleton is committed on main as the company receives
    // it, and nothing else is.
    let committed = [
        ("skeleton-layer", "instrukt.yaml"),
        ("skeleton-company", "company.yaml"),
        ("skeleton-ignore", ".gitignore"),
        ("skeleton-index", "docs/project/index.yaml"),
        ("skeleton-overview", "docs/project/concept/company.md"),
        ("skeleton-instructions", "AGENTS.md"),
    ];
    for (snapshot, path) in committed {
        insta::assert_snapshot!(snapshot, on_main(&env, &remote, path));
    }
    let skeleton = files_on_main(&env, &remote);
    assert_eq!(skeleton.len(), committed.len());
    assert_eq!(github.is_private("homes/company-acme").unwrap(), Some(true));
    // The company's GitHub administrator is an administrator of it, and its
    // default branch is set.
    insta::assert_debug_snapshot!(
        "company-created-github",
        (
            github.collaborators("homes/company-acme").unwrap(),
            github.default_branch("homes/company-acme").unwrap(),
        )
    );

    // The computer holds the home as the checkout of that repository, ready
    // as a project like any other with no step taken by hand.
    assert_eq!(
        env.git(&acme_home, ["rev-parse", "HEAD"]),
        env.git(&remote, ["rev-parse", "main"])
    );
    assert!(acme_home.join("company.yaml").is_file());
    assert!(env.git(&acme_home, ["status", "--porcelain"]).is_empty());
    env.run(&env.path(""), ["config", "validate", "--company", "acme"])
        .success();
    let hooks = crate::common::lossy_stdout(&env.run(&acme_home, ["hooks", "status"]).success());
    insta::assert_snapshot!("home-hooks", scrubbed(&env, &hooks));
    assert!(
        env.instrukt_home()
            .join("state/publication/company-acme.yaml")
            .is_file()
    );
    // The company's knowledge is committed on main as ordinary project
    // snippets: the commit carries the AGENTS.md rendered from them, and the
    // home publishes as every project does.
    let planning = "---\ndescription: How Acme plans its week.\n---\n\n# Planning — Concept\n\n## What\n\nAcme plans on Mondays.\n\n## Why\n\nSo the week starts known.\n";
    std::fs::create_dir_all(acme_home.join("docs/project/concept")).unwrap();
    std::fs::write(acme_home.join("docs/project/concept/planning.md"), planning).unwrap();
    std::fs::write(
        acme_home.join("docs/project/index.yaml"),
        "compression: off\nexpanded:\n  - project/company-acme/concept/company\nlisted:\n  - project/company-acme/concept/planning\n",
    )
    .unwrap();
    env.git(&acme_home, ["add", "docs"]);
    env.git(&acme_home, ["commit", "--quiet", "-m", "How Acme plans"]);
    env.finished_hook_run(&acme_home, instrukt_core::repository::Hook::PostCommit);
    insta::assert_snapshot!(
        "home-commit-instructions",
        env.git(&acme_home, ["show", "HEAD:AGENTS.md"])
    );
    env.run(&acme_home, ["sync"]).success();

    // A second company's home holds the same skeleton, differing only where
    // its identity enters it.
    env.run(
        &env.path(""),
        [
            "init",
            "--company",
            "globex",
            "--name",
            "Globex",
            "--admin",
            "acme-admin",
        ],
    )
    .success();
    let globex_remote = remotes.join("homes/company-globex.git");
    assert_eq!(
        github.is_private("homes/company-globex").unwrap(),
        Some(true)
    );
    let identity = |text: String| text.replace("acme", "globex").replace("Acme", "Globex");
    assert_eq!(
        files_on_main(&env, &globex_remote),
        skeleton
            .iter()
            .map(|file| identity(file.clone()))
            .collect::<Vec<_>>()
    );
    for file in &skeleton {
        assert_eq!(
            on_main(&env, &globex_remote, &identity(file.clone())),
            identity(on_main(&env, &remote, file)),
            "{file}"
        );
    }

    // The company already has a home: nothing of it is changed, and the
    // operator is told the home exists.
    let before = common::Snapshot::over(vec![], vec![acme_home.clone()]);
    let recorded = writes(&github).len();
    let refused = env.run(&env.path(""), add).failure();
    insta::assert_snapshot!(
        "existing-home-refused",
        scrubbed(&env, &crate::common::lossy_stderr(&refused))
    );
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(writes(&github).len(), recorded);
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH6
#[test]
fn another_computer_gets_an_existing_companys_home() {
    // The company's repository exists in the owning organisation: another
    // computer created it.
    let (first, _first_github, first_remotes) = company_computer();
    declare_owner(&first, "homes");
    first
        .run(
            &first.path(""),
            [
                "init",
                "--company",
                "acme",
                "--name",
                "Acme",
                "--admin",
                "acme-admin",
            ],
        )
        .success();
    let (env, github, remotes) = company_computer();
    declare_owner(&env, "homes");
    std::fs::create_dir_all(remotes.join("homes")).unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-R")
        .arg(first_remotes.join("homes/company-acme.git"))
        .arg(remotes.join("homes/"))
        .status()
        .unwrap();
    assert!(copied.success());
    let remote = remotes.join("homes/company-acme.git");
    let refs = env.git(&remote, ["for-each-ref"]);
    let home = env.instrukt_home().join("companies/acme");
    assert!(!home.exists());

    // Their agent adds the company by its key.
    let added = env
        .run(&env.path(""), ["init", "--company", "acme"])
        .success();
    insta::assert_snapshot!(
        "company-checked-out",
        scrubbed(&env, &crate::common::lossy_stdout(&added))
    );

    // The computer holds the home as the checkout of that repository, ready
    // as a project like any other.
    assert_eq!(
        env.git(&home, ["rev-parse", "HEAD"]),
        env.git(&remote, ["rev-parse", "main"])
    );
    assert!(home.join("company.yaml").is_file());
    assert_eq!(
        std::fs::read_to_string(home.join("company.yaml"))
            .unwrap()
            .trim_end(),
        on_main(&env, &remote, "company.yaml")
    );
    env.run(&env.path(""), ["config", "validate", "--company", "acme"])
        .success();
    let hooks = crate::common::lossy_stdout(&env.run(&home, ["hooks", "status"]).success());
    insta::assert_snapshot!("other-computer-hooks", scrubbed(&env, &hooks));
    assert!(
        env.instrukt_home()
            .join("state/publication/company-acme.yaml")
            .is_file()
    );
    // Nothing of the repository on GitHub is changed.
    assert_eq!(writes(&github), Vec::<String>::new());
    assert_eq!(env.git(&remote, ["for-each-ref"]), refs);
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH7
#[test]
fn connectors_require_a_single_line_handle_and_accept_an_optional_purpose() {
    let env = TestEnv::new();
    let here = env.path("");
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    crate::fixtures::conversing::publish_company_procedure(&env);
    company(&env, "acme", None);
    secret(&env, "acme", "SLACK_APP_TOKEN", "xapp-test");
    secret(&env, "acme", "SLACK_BOT_TOKEN", "xoxb-test");

    // The company schema describes both `handle` and `purpose` under `connectors`.
    let schema = crate::common::lossy_stdout(
        &env.run(
            &here,
            ["config", "schema", "--company", "acme", "connectors"],
        )
        .success(),
    );
    insta::assert_snapshot!("company-ch7-connectors-schema", schema);

    let patch = |yaml: &str| {
        let rev = crate::common::lossy_stdout(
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
                rev.trim(),
                "--yaml",
                yaml,
            ],
        )
    };

    // Valid connector with handle only, then with handle and purpose.
    patch(
        "connectors: {slack: {handle: '@acme', app_token: '${SLACK_APP_TOKEN}', bot_token: '${SLACK_BOT_TOKEN}'}}",
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();

    patch(
        "connectors: {slack: {handle: '@acme', purpose: 'General team assistant', app_token: '${SLACK_APP_TOKEN}', bot_token: '${SLACK_BOT_TOKEN}'}}",
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();
    let read = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "connectors"])
            .success(),
    );
    insta::assert_snapshot!(read, @r"
    slack:
      handle: '@acme'
      app_token: ${SLACK_APP_TOKEN}
      bot_token: ${SLACK_BOT_TOKEN}
      purpose: General team assistant
    ");

    // Refused via `config patch`: missing handle, blank handle, multiline handle, blank purpose.
    let home = env.instrukt_home().display().to_string();
    let missing_handle = patch(
        "connectors: {ops: {kind: slack, app_token: '${SLACK_APP_TOKEN}', bot_token: '${SLACK_BOT_TOKEN}'}}",
    )
    .failure();
    insta::assert_snapshot!(
        crate::common::lossy_stderr(&missing_handle).replace(&home, "[INSTRUKT_HOME]"),
        @"instrukt: refused; nothing was written: [INSTRUKT_HOME]/companies/acme/company.yaml: connectors.ops.handle: missing; the channel handle people address for this connector (for example `@office`)"
    );
    let blank_handle = patch("connectors: {slack: {handle: '   '}}").failure();
    insta::assert_snapshot!(
        crate::common::lossy_stderr(&blank_handle).replace(&home, "[INSTRUKT_HOME]"),
        @"instrukt: refused; nothing was written: [INSTRUKT_HOME]/companies/acme/company.yaml: connectors.slack.handle: expected a non-blank single-line channel handle"
    );
    let multiline_handle = patch("connectors: {slack: {handle: \"@acme\\n@other\"}}").failure();
    insta::assert_snapshot!(
        crate::common::lossy_stderr(&multiline_handle).replace(&home, "[INSTRUKT_HOME]"),
        @"instrukt: refused; nothing was written: [INSTRUKT_HOME]/companies/acme/company.yaml: connectors.slack.handle: expected a non-blank single-line channel handle"
    );
    let blank_purpose = patch("connectors: {slack: {purpose: '   '}}").failure();
    insta::assert_snapshot!(
        crate::common::lossy_stderr(&blank_purpose).replace(&home, "[INSTRUKT_HOME]"),
        @"instrukt: refused; nothing was written: [INSTRUKT_HOME]/companies/acme/company.yaml: connectors.slack.purpose: expected a non-blank description of what this agent handles"
    );

    // Direct invalid write to `company.yaml`: `config validate --company` reports the
    // finding once (not duplicated by publication's AGENTS.md check).
    let dir = env.instrukt_home().join("companies/acme");
    std::fs::write(
        dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\nconnectors:\n  slack:\n    app_token: '${{SLACK_APP_TOKEN}}'\n    bot_token: '${{SLACK_BOT_TOKEN}}'\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let validated = env
        .run(&here, ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        crate::common::lossy_stdout(&validated).replace(&home, "[INSTRUKT_HOME]"),
        @"[INSTRUKT_HOME]/companies/acme/company.yaml: connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)"
    );
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH8
#[test]
fn operator_lists_valid_companies_on_this_computer_without_changing_anything() {
    let env = TestEnv::new();
    let here = env.path("");
    let home = env.instrukt_home().display().to_string();

    // Populate two valid companies plus non-company folders of each excluded kind.
    company(&env, "northwind", None);
    company(&env, "acme", None);

    let companies_dir = env.instrukt_home().join("companies");
    std::fs::create_dir_all(companies_dir.join("empty")).unwrap();
    let wrong = companies_dir.join("wrong");
    std::fs::create_dir_all(&wrong).unwrap();
    std::fs::write(
        wrong.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::create_dir_all(companies_dir.join("Not_A_Slug")).unwrap();
    #[cfg(unix)]
    {
        let linked = companies_dir.join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        let outside = env.path("outside-company.yaml");
        std::fs::write(
            &outside,
            format!(
                "schema_version: {}\ncompany: linked\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, linked.join("company.yaml")).unwrap();
    }

    let unrelated = env.git_repo("unrelated");

    let before = common::Snapshot::over(
        vec![unrelated.path().to_path_buf()],
        vec![env.instrukt_home(), env.log_dir()],
    );
    let text_from_here =
        crate::common::lossy_stdout(&env.run(&here, ["company", "list"]).success());
    let text_from_repo =
        crate::common::lossy_stdout(&env.run(unrelated.path(), ["company", "list"]).success());
    let json_from_here =
        crate::common::lossy_stdout(&env.run(&here, ["company", "list", "--json"]).success());
    let json_from_repo = crate::common::lossy_stdout(
        &env.run(unrelated.path(), ["company", "list", "--json"])
            .success(),
    );
    assert!(
        before.changed().is_empty(),
        "company list changed {:?}",
        before.changed()
    );
    assert_eq!(text_from_here, text_from_repo);
    assert_eq!(json_from_here, json_from_repo);

    insta::assert_snapshot!(
        "company-list-text",
        text_from_here.replace(&home, "[INSTRUKT_HOME]")
    );
    insta::assert_snapshot!(
        "company-list-json",
        json_from_here.replace(&home, "[INSTRUKT_HOME]")
    );
}

#[test]
fn company_list_succeeds_empty_without_writes_when_computer_has_no_companies() {
    let env = TestEnv::new();
    let here = env.path("");

    let before_empty = common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let empty_text = crate::common::lossy_stdout(&env.run(&here, ["company", "list"]).success());
    let empty_json =
        crate::common::lossy_stdout(&env.run(&here, ["company", "list", "--json"]).success());
    assert!(
        before_empty.changed().is_empty(),
        "empty company list changed {:?}",
        before_empty.changed()
    );
    insta::assert_snapshot!(empty_text, @"(none)");
    insta::assert_snapshot!(empty_json, @"[]");
}

#[test]
fn company_list_converts_older_committed_company_yaml_in_memory_and_refuses_newer_schema() {
    let env = TestEnv::new();
    let here = env.path("");
    let home = env.instrukt_home().display().to_string();

    let acme_dir = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&acme_dir).unwrap();
    let older = format!(
        "schema_version: {}\ncompany: acme\n",
        instrukt_core::config::LayerKind::Company.baseline_schema_version()
    );
    std::fs::write(acme_dir.join("company.yaml"), &older).unwrap();

    let before_older = common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let older_text = crate::common::lossy_stdout(&env.run(&here, ["company", "list"]).success());
    let older_json =
        crate::common::lossy_stdout(&env.run(&here, ["company", "list", "--json"]).success());
    assert!(
        before_older.changed().is_empty(),
        "company list on older committed company.yaml changed {:?}",
        before_older.changed()
    );
    insta::assert_snapshot!(
        older_text.replace(&home, "[INSTRUKT_HOME]"),
        @"acme	[INSTRUKT_HOME]/companies/acme"
    );
    insta::assert_snapshot!(
        older_json.replace(&home, "[INSTRUKT_HOME]"),
        @r#"
    [
      {
        "company": "acme",
        "home": "[INSTRUKT_HOME]/companies/acme"
      }
    ]
    "#
    );

    let future_dir = env.instrukt_home().join("companies/future");
    std::fs::create_dir_all(&future_dir).unwrap();
    std::fs::write(
        future_dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: future\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION + 1
        ),
    )
    .unwrap();

    let before_newer = common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let refused = env.run(&here, ["company", "list"]).failure();
    assert!(
        before_newer.changed().is_empty(),
        "company list refusal changed {:?}",
        before_newer.changed()
    );
    insta::assert_snapshot!(
        "company-list-newer-schema-refusal",
        crate::common::lossy_stderr(&refused).replace(&home, "[INSTRUKT_HOME]")
    );
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH9
#[test]
fn runner_admits_only_committed_default_branch_company_configuration_with_local_secrets() {
    let env = TestEnv::new();
    let here = env.path("");
    let nats = NatsServer::new();
    let slack = crate::fixtures::slack::FakeSlack::start();
    let mut env = env;
    env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
    let _store = crate::fixtures::history::T3Store::create(&env);
    let _rt = crate::fixtures::runtime::FakeRuntime::new(&env, "rt", false);

    let nats_decl = nats.declaration(&env, None);
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    crate::fixtures::conversing::publish_company_procedure(&env);

    // Initialize company repo with committed `company.yaml` and `instrukt.yaml` on `main`,
    // keeping secrets strictly on disk in `~/.instrukt/companies/acme/secrets.env`.
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    env.place_company_project("acme");
    secret(
        &env,
        "acme",
        "SLACK_APP_TOKEN",
        crate::fixtures::slack::APP_TOKEN,
    );
    secret(
        &env,
        "acme",
        "SLACK_BOT_TOKEN",
        crate::fixtures::slack::BOT_TOKEN,
    );

    let company_dir = env.instrukt_home().join("companies/acme");
    let company_yaml_path = company_dir.join("company.yaml");
    let project_yaml_path = company_dir.join("instrukt.yaml");
    let valid_company_yaml = std::fs::read_to_string(&company_yaml_path).unwrap();
    let valid_project_yaml = format!(
        "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
        instrukt_core::config::PROJECT_SCHEMA_VERSION
    );
    std::fs::write(&project_yaml_path, &valid_project_yaml).unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(
        &company_dir,
        ["add", ".gitignore", "company.yaml", "instrukt.yaml"],
    );
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

    // 1. Uncommitted invalid edits on disk are ignored by runner admission.
    std::fs::write(&company_yaml_path, "schema_version: [\n").unwrap();
    std::fs::write(&project_yaml_path, "schema_version: [\n").unwrap();
    env.run(&here, ["tick"]).success();
    let status: serde_json::Value = serde_json::from_slice(
        &env.run(&here, ["events", "status", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(status["admission"]["error"], serde_json::Value::Null);
    assert_eq!(status["admission"]["findings"], serde_json::json!([]));

    // 2. Restore working tree and commit a Slack connector referencing local `secrets.env`.
    std::fs::write(&company_yaml_path, &valid_company_yaml).unwrap();
    std::fs::write(&project_yaml_path, &valid_project_yaml).unwrap();
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "connectors:\n  slack:\n    handle: '@acme'\n    app_token: '${SLACK_APP_TOKEN}'\n    bot_token: '${SLACK_BOT_TOKEN}'\n",
        ],
    )
    .success();
    env.git(&company_dir, ["add", "company.yaml"]);
    env.git(
        &company_dir,
        ["commit", "--quiet", "-m", "add slack connector"],
    );

    let runner = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(&here)
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
    crate::fixtures::conversing::wait("committed company connector admission", || {
        slack.connections() > 0
    });
    drop(runner);

    // 3. Committed symlinked `company.yaml` on `main` is refused fail-closed.
    #[cfg(unix)]
    {
        let outside = env.path("outside-company.yaml");
        std::fs::write(&outside, &valid_company_yaml).unwrap();
        std::fs::remove_file(&company_yaml_path).unwrap();
        std::os::unix::fs::symlink(&outside, &company_yaml_path).unwrap();
        env.git(&company_dir, ["add", "company.yaml"]);
        env.git(
            &company_dir,
            ["commit", "--quiet", "-m", "symlink company.yaml"],
        );

        let refused_status: serde_json::Value = serde_json::from_slice(
            &env.run(&here, ["events", "status", "--json"])
                .success()
                .get_output()
                .stdout,
        )
        .unwrap();
        assert_eq!(
            refused_status["admission"]["error"],
            serde_json::Value::Null
        );
        let findings = refused_status["admission"]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(
            findings[0]["document"],
            serde_json::json!(company_yaml_path)
        );
        assert_eq!(findings[0]["key"], serde_json::json!(""));
        let company_raw = company_yaml_path.display().to_string();
        let company_canonical = company_dir
            .canonicalize()
            .unwrap_or_else(|_| company_dir.clone())
            .join("company.yaml")
            .display()
            .to_string();
        let redacted_message = findings[0]["message"]
            .as_str()
            .unwrap()
            .replace(&company_canonical, "[COMPANY_YAML]")
            .replace(&company_raw, "[COMPANY_YAML]");
        insta::assert_snapshot!(
            redacted_message,
            @"[COMPANY_YAML] is a symbolic link, and a company home's settings document is never read through one; replace it with the regular file itself, then run the command again"
        );
    }
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH10
#[test]
fn company_timezone_is_validated_and_restricted_to_company_layer() {
    let env = TestEnv::new();
    let here = env.path("");

    // Pure schema inspection works before any company home exists.
    let schema = crate::common::lossy_stdout(
        &env.run(&here, ["config", "schema", "--company", "acme", "timezone"])
            .success(),
    );
    assert!(schema.contains("timezone"), "{schema}");
    assert!(schema.contains("IANA"), "{schema}");

    // Initialize and commit a clean company home.
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    let company_dir = env.instrukt_home().join("companies/acme");
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", ".gitignore", "company.yaml"]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

    // Valid IANA timezone is accepted by patch and validate.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "timezone: Europe/Lisbon\n",
        ],
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();
    assert_eq!(
        crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", "acme", "timezone"])
                .success()
        )
        .trim(),
        "Europe/Lisbon"
    );

    // Omitting timezone (clearing with null) is accepted.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "timezone: null\n",
        ],
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();

    // Blank and unrecognized timezones are refused by patch and flagged by validate.
    let rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
            .success(),
    );
    for bad in ["timezone: '   '\n", "timezone: Mars/Olympus\n"] {
        let failed = env
            .run(
                &here,
                [
                    "config",
                    "patch",
                    "--company",
                    "acme",
                    "--revision",
                    rev.trim(),
                    "--yaml",
                    bad,
                ],
            )
            .failure();
        let stderr = crate::common::lossy_stderr(&failed);
        assert!(stderr.contains("timezone"), "{bad}: {stderr}");
    }

    // Declaring timezone in global or project layer is refused.
    env.run(&here, ["config", "init", "--global"]).success();
    let global_rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--global", "--revision"])
            .success(),
    );
    let global_bad = env
        .run(
            &here,
            [
                "config",
                "patch",
                "--global",
                "--revision",
                global_rev.trim(),
                "--yaml",
                "timezone: Europe/Lisbon\n",
            ],
        )
        .failure();
    assert!(
        crate::common::lossy_stderr(&global_bad).contains("timezone"),
        "{}",
        crate::common::lossy_stderr(&global_bad)
    );

    let repo = env.git_repo("demo");
    env.run(repo.path(), ["config", "init"]).success();
    let proj_rev = crate::common::lossy_stdout(
        &env.run(repo.path(), ["config", "get", "--revision"])
            .success(),
    );
    let proj_bad = env
        .run(
            repo.path(),
            [
                "config",
                "patch",
                "--revision",
                proj_rev.trim(),
                "--yaml",
                "timezone: Europe/Lisbon\n",
            ],
        )
        .failure();
    assert!(
        crate::common::lossy_stderr(&proj_bad).contains("timezone"),
        "{}",
        crate::common::lossy_stderr(&proj_bad)
    );
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH11
#[test]
fn company_scheduled_procedures_validate_patch_pause_override_and_project_capabilities() {
    let env = TestEnv::new();
    let here = env.path("");

    // Schema documents procedures without reading any home and points to docs index.
    let schema = crate::common::lossy_stdout(
        &env.run(
            &here,
            ["config", "schema", "--company", "acme", "procedures"],
        )
        .success(),
    );
    assert!(
        schema.contains("instrukt docs index --areas procedure"),
        "{schema}"
    );
    assert!(schema.contains("procedures.<name>.schedule"), "{schema}");
    assert!(schema.contains("procedures.<name>.enabled"), "{schema}");

    // Publish an upstream domain procedure with advisory default_schedule/default_catch_up,
    // a foreign project procedure, and the company's own visibility: local override procedure.
    let domain_repo = env.git_repo("erpnext-ops");
    domain_repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: erpnext-ops\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    domain_repo.write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\n",
    );
    domain_repo.write(
        "docs/domain/erpnext/procedure/overdue-digest.md",
        "---\ndescription: Weekly overdue invoice digest.\ndefault_schedule: '0 9 * * 1'\ndefault_catch_up: once\n---\n\n# Overdue Digest — Procedure\n\n## Goal\n\nSummarize overdue invoices.\n\n## Preconditions\n\nERPNext is connected.\n\n## Steps\n\n1. Read unpaid invoices.\n\n## Outputs\n\nDigest posted.\n\n## Recovery\n\nReport connection errors.\n",
    );
    domain_repo.commit("seed erpnext domain");
    env.run(domain_repo.path(), ["sync"]).success();

    let other_repo = env.git_repo("other");
    other_repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: other\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    other_repo.write(
        "docs/project/procedure/foreign.md",
        "---\ndescription: Foreign routine.\n---\n\n# Foreign — Procedure\n\n## Goal\n\nOther project work.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Run.\n\n## Outputs\n\nDone.\n\n## Recovery\n\nNone.\n",
    );
    other_repo.commit("seed foreign project");
    env.run(other_repo.path(), ["sync"]).success();

    // `docs index --areas procedure` deterministically displays advisory defaults.
    let index_out = crate::common::lossy_stdout(
        &env.run(
            &here,
            [
                "docs",
                "index",
                "--areas",
                "procedure",
                "--domain",
                "erpnext",
            ],
        )
        .success(),
    );
    assert!(
        index_out.contains(
            "erpnext/procedure/overdue-digest: Weekly overdue invoice digest. (default schedule: 0 9 * * 1, catch_up: once)"
        ),
        "{index_out}"
    );

    // Initialize company home + company repo with a visibility: local override procedure.
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::create_dir_all(company_dir.join("docs/project/procedure")).unwrap();
    std::fs::write(
        company_dir.join("docs/project/index.yaml"),
        "listed:\n  - project/company-acme/procedure/custom-digest\n",
    )
    .unwrap();
    std::fs::write(
        company_dir.join("docs/project/procedure/custom-digest.md"),
        "---\ndescription: Acme custom overdue digest.\nvisibility: local\n---\n\n# Custom Digest — Procedure\n\n## Required reads\n\n- erpnext/procedure/overdue-digest\n\n## Goal\n\nSummarize overdue invoices with Acme thresholds.\n\n## Preconditions\n\nERPNext is connected.\n\n## Steps\n\n1. Apply Acme filters.\n\n## Outputs\n\nDigest posted.\n\n## Recovery\n\nReport errors.\n",
    )
    .unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", "."]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);
    env.run(&company_dir, ["sync"]).success();

    // Patch valid timezone and domain scheduled procedure.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "timezone: Europe/Lisbon\nprocedures:\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    catch_up: once\n    enabled: true\n    role: event-handler\n",
        ],
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();

    // Patching only `enabled: false` preserves all other fields.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "procedures:\n  overdue:\n    enabled: false\n",
        ],
    )
    .success();
    let after_pause = crate::common::lossy_stdout(
        &env.run(
            &here,
            ["config", "get", "--company", "acme", "procedures.overdue"],
        )
        .success(),
    );
    assert!(
        after_pause.contains("erpnext/procedure/overdue-digest"),
        "{after_pause}"
    );
    assert!(after_pause.contains("0 9 * * 1"), "{after_pause}");
    assert!(after_pause.contains("enabled: false"), "{after_pause}");

    // Patching only `procedure` swaps to the company's own override procedure cleanly.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "procedures:\n  overdue:\n    procedure: project/company-acme/procedure/custom-digest\n",
        ],
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();

    // Commit company.yaml and render AGENTS.md: Company Capabilities projects Scheduled Procedures
    // and timezone while omitting internal role.
    env.git(&company_dir, ["add", "company.yaml"]);
    env.git(
        &company_dir,
        ["commit", "--quiet", "-m", "configure routine"],
    );
    env.run(&company_dir, ["docs", "render"]).success();
    let agents_md = std::fs::read_to_string(company_dir.join("AGENTS.md")).unwrap();
    assert!(agents_md.contains("## Company Capabilities"), "{agents_md}");
    assert!(
        agents_md.contains("### Configured Procedures"),
        "{agents_md}"
    );
    assert!(
        agents_md.contains("Timezone: `Europe/Lisbon`"),
        "{agents_md}"
    );
    assert!(
        agents_md.contains(
            "- `overdue` — `project/company-acme/procedure/custom-digest` (`0 9 * * 1`, catch_up `once`, paused)"
        ),
        "{agents_md}"
    );
    assert!(
        !agents_md.contains("event-handler"),
        "internal role must be excluded from Company Capabilities: {agents_md}"
    );

    // Every invalid entry form is refused by config patch.
    let rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
            .success(),
    );
    for bad in [
        "procedures:\n  bad:\n    procedure: system/procedure/x\n    schedule: '0 9 * * 1'\n",
        "procedures:\n  bad:\n    procedure: project/other/procedure/foreign\n    schedule: '0 9 * * 1'\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/does-not-exist\n    schedule: '0 9 * * 1'\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '99 9 * * 1'\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    catch_up: always\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    enabled: 'yes'\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    extra: 1\n",
    ] {
        env.run(
            &here,
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                rev.trim(),
                "--yaml",
                bad,
            ],
        )
        .failure();
    }

    // Declaring `procedures` in global or project layer is refused.
    env.run(&here, ["config", "init", "--global"]).success();
    let global_rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--global", "--revision"])
            .success(),
    );
    env.run(
        &here,
        [
            "config",
            "patch",
            "--global",
            "--revision",
            global_rev.trim(),
            "--yaml",
            "procedures:\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n",
        ],
    )
    .failure();

    let dev_repo = env.git_repo("dev");
    env.run(dev_repo.path(), ["config", "init"]).success();
    let proj_rev = crate::common::lossy_stdout(
        &env.run(dev_repo.path(), ["config", "get", "--revision"])
            .success(),
    );
    env.run(
        dev_repo.path(),
        [
            "config",
            "patch",
            "--revision",
            proj_rev.trim(),
            "--yaml",
            "procedures:\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n",
        ],
    )
    .failure();
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH12
#[test]
fn company_event_subscribed_and_hybrid_procedures_validate_patch_pause_and_override() {
    let env = TestEnv::new();
    let here = env.path("");

    // Schema documents subscriptions alongside schedule without reading any home.
    let schema = crate::common::lossy_stdout(
        &env.run(
            &here,
            ["config", "schema", "--company", "acme", "procedures"],
        )
        .success(),
    );
    assert!(
        schema.contains("procedures.<name>.subscriptions"),
        "{schema}"
    );
    assert!(
        schema.contains("instrukt docs index --areas procedure"),
        "{schema}"
    );

    // Publish an upstream domain procedure and a company-owned override procedure.
    let domain_repo = env.git_repo("erpnext-ops");
    domain_repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: erpnext-ops\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    domain_repo.write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\n",
    );
    domain_repo.write(
        "docs/domain/erpnext/procedure/invoice-alert.md",
        "---\ndescription: Alert on overdue invoices.\ndefault_subscriptions:\n  - erpnext.invoice.*\n---\n\n# Invoice Alert — Procedure\n\n## Goal\n\nHandle overdue invoice events.\n\n## Preconditions\n\nERPNext is connected.\n\n## Steps\n\n1. Inspect invoice.\n\n## Outputs\n\nAlert posted.\n\n## Recovery\n\nReport errors.\n",
    );
    domain_repo.commit("seed erpnext domain");
    env.run(domain_repo.path(), ["sync"]).success();

    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::create_dir_all(company_dir.join("docs/project/procedure")).unwrap();
    std::fs::write(company_dir.join("docs/project/index.yaml"), "listed: []\n").unwrap();
    std::fs::write(
        company_dir.join("docs/project/procedure/custom-alert.md"),
        "---\ndescription: Acme custom invoice alert.\nvisibility: local\n---\n\n# Custom Alert — Procedure\n\n## Required reads\n\n- erpnext/procedure/invoice-alert\n\n## Goal\n\nApply Acme escalation thresholds.\n\n## Preconditions\n\nERPNext is connected.\n\n## Steps\n\n1. Escalate.\n\n## Outputs\n\nAlert posted.\n\n## Recovery\n\nReport errors.\n",
    )
    .unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", "."]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);
    env.run(&company_dir, ["sync"]).success();

    // Configure subscription-only and hybrid scheduled+subscribed entries.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "procedures:\n  invoice-events:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions:\n      - erpnext.invoice.*\n      - erpnext.payment.received\n  hybrid-sync:\n    procedure: erpnext/procedure/invoice-alert\n    schedule: '0 8 * * 1-5'\n    catch_up: skip\n    subscriptions:\n      - erpnext.sales_order.*\n",
        ],
    )
    .success();
    env.run(&here, ["config", "validate", "--company", "acme"])
        .success();

    // Patching only `enabled: false`, `subscriptions`, or `procedure` preserves other fields.
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "procedures:\n  invoice-events:\n    enabled: false\n",
        ],
    )
    .success();
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "procedures:\n  invoice-events:\n    procedure: project/company-acme/procedure/custom-alert\n",
        ],
    )
    .success();
    let entry = crate::common::lossy_stdout(
        &env.run(
            &here,
            [
                "config",
                "get",
                "--company",
                "acme",
                "procedures.invoice-events",
            ],
        )
        .success(),
    );
    assert!(
        entry.contains("project/company-acme/procedure/custom-alert"),
        "{entry}"
    );
    assert!(entry.contains("erpnext.invoice.*"), "{entry}");
    assert!(entry.contains("enabled: false"), "{entry}");

    // Refuse missing trigger, catch_up without schedule, empty subscriptions, and malformed patterns.
    let rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
            .success(),
    );
    for bad in [
        "procedures:\n  bad:\n    procedure: erpnext/procedure/invoice-alert\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions: ['erpnext.*']\n    catch_up: once\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions: []\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions: ['erpnext*bad']\n",
        "procedures:\n  bad:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions: 'erpnext.*'\n",
    ] {
        env.run(
            &here,
            [
                "config",
                "patch",
                "--company",
                "acme",
                "--revision",
                rev.trim(),
                "--yaml",
                bad,
            ],
        )
        .failure();
    }
}

// spec: project/instrukt/spec/feature/configuration/company-homes UC-CH13
#[test]
fn company_outbound_email_validates_patches_isolates_secrets_and_withholds_independently() {
    let env = TestEnv::new();
    let here = env.path("");

    // 1. Schema documents company-only `email` without requiring an existing home.
    let schema = crate::common::lossy_stdout(
        &env.run(&here, ["config", "schema", "--company", "acme", "email"])
            .success(),
    );
    for key in [
        "host", "port", "tls", "username", "password", "from", "reply_to",
    ] {
        assert!(schema.contains(key), "missing `{key}` in schema: {schema}");
    }

    // 2. Global and project layers refuse `email`.
    env.run(&here, ["config", "init", "--global"]).success();
    let global_rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--global", "--revision"])
            .success(),
    );
    env.run(
        &here,
        [
            "config",
            "patch",
            "--global",
            "--revision",
            global_rev.trim(),
            "--yaml",
            "email:\n  host: smtp-relay.brevo.com\n  port: 587\n  username: u\n  password: '${BREVO_SMTP_KEY}'\n  from: 'a@instrukt.ai'\n",
        ],
    )
    .failure();

    let project = env.git_repo("demo");
    project.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    project.commit("init project");
    let proj_rev = crate::common::lossy_stdout(
        &env.run(project.path(), ["config", "get", "--revision"])
            .success(),
    );
    env.run(
        project.path(),
        [
            "config",
            "patch",
            "--revision",
            proj_rev.trim(),
            "--yaml",
            "email:\n  host: smtp-relay.brevo.com\n  port: 587\n  username: u\n  password: '${BREVO_SMTP_KEY}'\n  from: 'a@instrukt.ai'\n",
        ],
    )
    .failure();

    // 3. Initialize two companies (`acme` and `beta`), each with its own committed repo
    //    and its own `secrets.env` using the SAME `${BREVO_SMTP_KEY}` reference name.
    for (slug, title, key_val, sender) in [
        (
            "acme",
            "Acme",
            "xsmtpsib-acme-trial-secret-111",
            "Acme via Instrukt <acme@instrukt.ai>",
        ),
        (
            "beta",
            "Beta",
            "xsmtpsib-beta-trial-secret-222",
            "Beta via Instrukt <beta@instrukt.ai>",
        ),
    ] {
        env.run(&here, ["config", "init", "--company", slug])
            .success();
        let company_dir = env.instrukt_home().join(format!("companies/{slug}"));
        std::fs::write(
            company_dir.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: company-{slug}\ncompany_repository: true\ncompany_name: {title}\nmodules: {{todos: false}}\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
        env.git(&company_dir, ["add", "."]);
        env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf())
            .opened(instrukt_core::home::Opening::Diagnostic);
        let company_slug = instrukt_core::ids::ProjectSlug::parse(slug).unwrap();
        instrukt_core::config::set_secret_in(
            &home,
            &instrukt_core::config::SecretSource::Company(company_slug),
            "BREVO_SMTP_KEY",
            key_val,
        )
        .unwrap();

        let rev = crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", slug, "--revision"])
                .success(),
        );
        env.run(
            &here,
            [
                "config",
                "patch",
                "--company",
                slug,
                "--revision",
                rev.trim(),
                "--yaml",
                &format!(
                    "email:\n  host: smtp-relay.brevo.com\n  port: 587\n  tls: starttls\n  username: {slug}@smtp-brevo.example\n  password: '${{BREVO_SMTP_KEY}}'\n  from: '{sender}'\n"
                ),
            ],
        )
        .success();
        env.run(&here, ["config", "validate", "--company", slug])
            .success();
        env.git(&company_dir, ["add", "company.yaml"]);
        env.git(&company_dir, ["commit", "--quiet", "-m", "configure email"]);
    }

    // `config get` preserves the `${BREVO_SMTP_KEY}` reference without expanding env vars.
    let shown_pass = crate::common::lossy_stdout(
        &env.run(
            &here,
            ["config", "get", "--company", "acme", "email.password"],
        )
        .success(),
    );
    assert_eq!(shown_pass.trim(), "${BREVO_SMTP_KEY}");

    // 4. Swapping `acme` to its graduated SMTP relay & secret leaves `beta` untouched.
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf())
        .opened(instrukt_core::home::Opening::Diagnostic);
    let acme_slug = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
    let beta_slug = instrukt_core::ids::ProjectSlug::parse("beta").unwrap();
    instrukt_core::config::set_secret_in(
        &home,
        &instrukt_core::config::SecretSource::Company(acme_slug.clone()),
        "ACME_SMTP_KEY",
        "graduated-acme-secret-333",
    )
    .unwrap();
    let rev = crate::common::lossy_stdout(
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
            rev.trim(),
            "--yaml",
            "email:\n  host: smtp.gmail.com\n  port: 465\n  tls: implicit\n  username: support@acme.example\n  password: '${ACME_SMTP_KEY}'\n  from: 'Acme Support <support@acme.example>'\n  reply_to: 'reply@acme.example'\n",
        ],
    )
    .success();
    let acme_dir = env.instrukt_home().join("companies/acme");
    env.git(&acme_dir, ["add", "company.yaml"]);
    env.git(&acme_dir, ["commit", "--quiet", "-m", "graduate email"]);

    let admitted = instrukt_core::config::Admitted::load(&home).unwrap();
    assert!(admitted.complete, "{:?}", admitted.findings);
    let acme_cfg = match &admitted.generation.company(&acme_slug).unwrap().email {
        instrukt_core::config::EmailAdmission::Admitted(cfg) => cfg,
        other => panic!("expected admitted acme email, got {other:?}"),
    };
    let beta_cfg = match &admitted.generation.company(&beta_slug).unwrap().email {
        instrukt_core::config::EmailAdmission::Admitted(cfg) => cfg,
        other => panic!("expected admitted beta email, got {other:?}"),
    };
    assert_eq!(acme_cfg.host, "smtp.gmail.com");
    assert_eq!(acme_cfg.port, 465);
    assert_eq!(acme_cfg.tls, instrukt_core::config::EmailTlsMode::Implicit);
    assert_eq!(acme_cfg.password.expose(), "graduated-acme-secret-333");
    assert_eq!(beta_cfg.host, "smtp-relay.brevo.com");
    assert_eq!(beta_cfg.password.expose(), "xsmtpsib-beta-trial-secret-222");

    // 5. Invalid patches are refused without disclosing secrets.
    let rev = crate::common::lossy_stdout(
        &env.run(&here, ["config", "get", "--company", "acme", "--revision"])
            .success(),
    );
    let sentinel_literal = "SUPER-LITERAL-PASSWORD-98765";
    for bad in [
        format!(
            "email:\n  host: smtp.gmail.com\n  port: 587\n  username: u\n  password: '{sentinel_literal}'\n  from: 'a@acme.example'\n"
        ),
        "email:\n  host: smtp.gmail.com\n  port: 587\n  username: u\n  password: '${UNRESOLVED_KEY}'\n  from: 'a@acme.example'\n".to_owned(),
        "email:\n  host: smtp.gmail.com\n  port: 0\n  username: u\n  password: '${ACME_SMTP_KEY}'\n  from: 'a@acme.example'\n".to_owned(),
        "email:\n  host: smtp.gmail.com\n  port: 587\n  tls: plaintext\n  username: u\n  password: '${ACME_SMTP_KEY}'\n  from: 'a@acme.example'\n".to_owned(),
        "email:\n  host: smtp.gmail.com\n  port: 587\n  username: u\n  password: '${ACME_SMTP_KEY}'\n  from: 'not-an-address'\n".to_owned(),
        "email:\n  host: smtp.gmail.com\n  port: 587\n  username: u\n  password: '${ACME_SMTP_KEY}'\n  from: 'a@acme.example'\n  extra: true\n".to_owned(),
    ] {
        let out = env
            .run(
                &here,
                [
                    "config",
                    "patch",
                    "--company",
                    "acme",
                    "--revision",
                    rev.trim(),
                    "--yaml",
                    &bad,
                ],
            )
            .failure();
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.get_output().stdout),
            String::from_utf8_lossy(&out.get_output().stderr)
        );
        assert!(
            !combined.contains(sentinel_literal),
            "literal password leaked in refusal output: {combined}"
        );
    }

    // 6. Hand-committed broken `email` (literal password or invalid port) fails
    //    `config validate` without disclosing secrets, redacts `email.password`
    //    on `config get`, withholds ONLY `acme` outbound email, and keeps
    //    unrelated company capabilities (`mcp list`, `company list`, non-email
    //    `config get`, `secrets set`, and `beta`) operational.
    let secret_file = env.path("rot-secret.txt");
    std::fs::write(&secret_file, "rotated-secret-value\n").unwrap();
    for (case_name, email_yaml, expected_key) in [
        (
            "literal password",
            format!(
                "email:\n  host: smtp.gmail.com\n  port: 587\n  username: support@acme.example\n  password: '{sentinel_literal}'\n  from: 'support@acme.example'\n"
            ),
            "email.password",
        ),
        (
            "invalid port",
            "email:\n  host: smtp.gmail.com\n  port: 0\n  username: support@acme.example\n  password: '${ACME_SMTP_KEY}'\n  from: 'support@acme.example'\n".to_owned(),
            "email.port",
        ),
    ] {
        std::fs::write(
            acme_dir.join("company.yaml"),
            format!(
                "schema_version: {}\ncompany: acme\nmcp:\n  docs:\n    url: https://docs.acme.example/mcp\n    description: Acme docs\n{email_yaml}",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        env.git(&acme_dir, ["add", "company.yaml"]);
        env.git(
            &acme_dir,
            ["commit", "--quiet", "-m", &format!("break email ({case_name})")],
        );

        let validate_out = env
            .run(&here, ["config", "validate", "--company", "acme"])
            .failure();
        let validate_combined = format!(
            "{}{}",
            String::from_utf8_lossy(&validate_out.get_output().stdout),
            String::from_utf8_lossy(&validate_out.get_output().stderr)
        );
        assert!(
            validate_combined.contains(expected_key),
            "{case_name}: {validate_combined}"
        );
        assert!(
            !validate_combined.contains(sentinel_literal),
            "{case_name}: {validate_combined}"
        );

        // Unrelated company operations remain operational out-of-runner.
        let mcp_list = crate::common::lossy_stdout(
            &env.run(&here, ["mcp", "--company", "acme", "list"])
                .success(),
        );
        assert!(mcp_list.contains("docs"), "{case_name}: {mcp_list}");

        let company_list =
            crate::common::lossy_stdout(&env.run(&here, ["company", "list"]).success());
        assert!(company_list.contains("acme"), "{case_name}: {company_list}");

        let mcp_get = crate::common::lossy_stdout(
            &env.run(&here, ["config", "get", "--company", "acme", "mcp"])
                .success(),
        );
        assert!(mcp_get.contains("docs"), "{case_name}: {mcp_get}");

        let pass_get = crate::common::lossy_stdout(
            &env.run(
                &here,
                ["config", "get", "--company", "acme", "email.password"],
            )
            .success(),
        );
        assert!(!pass_get.contains(sentinel_literal), "{case_name}: {pass_get}");
        if expected_key == "email.password" {
            assert_eq!(pass_get.trim(), "[redacted]", "{case_name}: {pass_get}");
        }

        env.run(
            &here,
            [
                "secrets",
                "set",
                "--company",
                "acme",
                "ACME_SMTP_KEY",
                "--from-file",
                secret_file.to_str().unwrap(),
            ],
        )
        .success();

        let withheld_gen = instrukt_core::config::Admitted::load(&home).unwrap();
        assert!(
            withheld_gen.complete,
            "{case_name}: email-only findings must keep generation complete"
        );
        assert!(matches!(
            withheld_gen.generation.company(&acme_slug).unwrap().email,
            instrukt_core::config::EmailAdmission::Withheld(_)
        ));
        assert!(matches!(
            withheld_gen.generation.company(&beta_slug).unwrap().email,
            instrukt_core::config::EmailAdmission::Admitted(_)
        ));
    }
}
