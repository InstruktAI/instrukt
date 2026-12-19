#![allow(clippy::unwrap_used, reason = "test setup")]
use crate::common;
use crate::fixtures::documented;
use common::{Repo, TestEnv};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use std::os::unix::fs::PermissionsExt;

fn manager(env: &mut TestEnv) {
    env.set_env("SERVICE_PID", &std::process::id().to_string());
    let dir = env.path("runtime-bin");
    for name in ["launchctl", "systemctl", "crontab"] {
        let text = format!(
            r#"#!/bin/sh
printf '%s\n' '{name}' "$@" >> '{dir}/calls'
if [ "$1" = --user ]; then shift; fi
operation=$1
case $operation in load|unload|remove|start|stop|enable|disable|restart|daemon-reload|debug) printf '%s\n' "$operation" >> '{dir}/mutations';; esac
if [ "$operation" = list-units ]; then
    for path in '{dir}'/unit-*; do
        [ -f "$path" ] || continue
        printf '%s loaded active running\n' "${{path##*/unit-}}"
    done
    exit 0
fi
if [ "$operation" = list ] && [ "$#" -eq 1 ]; then
    printf 'PID\tStatus\tLabel\n'
    for path in '{dir}'/unit-*; do
        [ -f "$path" ] || continue
        unit=${{path##*/unit-}}
        printf '%s\t0\t%s\n' "$SERVICE_PID" "$unit"
    done
    exit 0
fi
if [ "$operation" = show ] && [ "${{2:-}}" = --property=UnitPath ]; then printf '"%s"\n' "$SYSTEMD_UNIT_PATH"; exit 0; fi
if [ "$operation" = show ] && [ "$3" = --property=MainPID ]; then echo "$SERVICE_PID"; exit 0; fi
if [ "$operation" = show ]; then unit=$2; if [ -f '{dir}/unit-'"$unit" ]; then echo loaded; else echo not-found; fi; exit 0; fi
case $operation in daemon-reload|debug|print) exit 0;; esac
for argument in "$@"; do unit=$argument; done
unit=${{unit##*/}}; unit=${{unit%.plist}}
state='{dir}/unit-'$unit
registered='{dir}/registered-'$unit
case $operation in
    is-enabled) test -f "$registered"; exit $?;;
    load) touch "$registered";;
    unload|remove) rm -f "$registered";;
    enable) touch "$registered"; [ "$2" = --now ] || exit 0;;
    disable) rm -f "$registered"; [ "$2" = --now ] || exit 0;;
esac
case $operation in
    list|is-active) [ -f "$state" ];;
    unload|disable|stop|remove) rm -f "$state"; case $unit in ai.instrukt.tick*|instrukt-tick*.timer) rm -f '{dir}/active';; esac;;
    *) touch "$state"; case $unit in ai.instrukt.tick*|instrukt-tick*.timer) touch '{dir}/active';; esac;;
esac
"#,
            dir = dir.display()
        );
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The event transport's server, as installation finds it on `PATH`.
    std::os::unix::fs::symlink(
        common::tool_executable("nats-server"),
        dir.join("nats-server"),
    )
    .unwrap();
    // The user's linger state: on unless a test switches it off.
    let loginctl = dir.join("loginctl");
    std::fs::write(&loginctl, format!(
        "#!/bin/sh\nif [ \"$1\" = show-user ]; then if [ -f '{dir}/linger-off' ]; then echo no; else echo yes; fi; fi\n",
        dir = dir.display()
    )).unwrap();
    std::fs::set_permissions(loginctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    fake_uv(env);
}
/// Remove non-env-relocatable providers (`antigravity`, `cursor`, `grok`) from
/// the fake T3 snapshot so `instrukt install` publishing release `docs/system/`
/// renders global agent files inside the isolated `TestEnv` rather than real
/// `$HOME`, while keeping shipped `claude` and `codex` instances and models.
fn isolate_t3_providers(env: &TestEnv) {
    common::t3_readiness::update(env, |snapshot| {
        if let Some(providers) = snapshot.get_mut("providers").and_then(|v| v.as_array_mut()) {
            providers.retain(|p| {
                !matches!(
                    p.get("driver").and_then(|d| d.as_str()),
                    Some("antigravity" | "cursor" | "grok")
                )
            });
        }
    });
}

fn isolated_company(extra: &str) -> crate::fixtures::conversing::Company {
    let c = crate::fixtures::conversing::Company::new(extra);
    isolate_t3_providers(&c.env);
    c
}

fn project(env: &TestEnv, slug: &str, modules: &str) -> Repo {
    let modules = if modules.contains("todos:") {
        modules.to_owned()
    } else {
        modules.replacen("{", "{todos: false", 1)
    };
    let repo = documented::project(env, slug, &[]);
    documented::sync(env, &repo);
    // The selected runtime runs on this computer: installation asks it for
    // the runtime projects of the roots sessions start in.
    crate::fixtures::t3::FakeT3::create(env);
    isolate_t3_providers(env);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {slug}\nmodules: {modules}\ngithub: {{repository: fixture/project}}\n"
        ),
    );
    repo.commit("configure fixture");
    repo
}
/// `text` with the test's folder shown as `[TMP]` and a runtime project's
/// id, derived from its folder, as `[PROJECT]`: both differ per run.
fn masked(env: &TestEnv, text: &str) -> String {
    let folder = env.path("");
    let canonical = folder.canonicalize().unwrap_or_else(|_| folder.clone());
    let mut text = text
        .replace(canonical.to_str().unwrap().trim_end_matches('/'), "[TMP]")
        .replace(folder.to_str().unwrap().trim_end_matches('/'), "[TMP]");
    while let Some(at) = text.find("project project-") {
        let id = at + "project ".len();
        let end = id + "project-".len() + 64;
        if text.len() < end {
            break;
        }
        text.replace_range(id..end, "[PROJECT]");
    }
    text
}
fn json(env: &TestEnv, args: &[&str]) -> serde_json::Value {
    let run = env.run(env.home(), args).success();
    serde_json::from_slice(&run.get_output().stdout).unwrap()
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI1
#[test]
fn core_has_no_infrastructure_demand_even_with_global_defaults() {
    let mut env = TestEnv::new();
    manager(&mut env);
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let web = documented::project(
        &env,
        "core",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    web.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: core\nmodules: {{todos: false}}\nwebhooks:\n  service: {{secret: '${{SIGNING_KEY}}'}}\n"
        ),
    );
    web.commit("configure fixture");
    documented::sync(&env, &web);
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company_dir).unwrap();
    std::fs::write(
        company_dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\nwebhooks:\n  erp: {{secret: '${{COMPANY_HOOK}}'}}\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", "company.yaml"]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);
    let installed = json(&env, &["install", "--json"]);
    assert_eq!(installed["findings"], serde_json::json!([]), "{installed}");
    let installed_names: Vec<&str> = installed["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert_eq!(installed_names, vec!["platform docs"], "{installed}");
    assert!(!env.path("runtime-bin/mutations").exists());
    assert!(!env.instrukt_home().join("state/nats").exists());
    let checked = json(&env, &["install", "--check", "--json"]);
    assert_eq!(checked["findings"], serde_json::json!([]), "{checked}");
    let checked_names: Vec<&str> = checked["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert_eq!(checked_names, vec!["platform docs"], "{checked}");
    insta::assert_json_snapshot!(json(&env, &["ticks", "status", "--json"])["mode"], @r#"
"no_demand"
"#);
    env.run(web.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    let config = env
        .run(web.path(), ["config", "get", "modules.history", "--json"])
        .success();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&config.get_output().stdout).unwrap(),
        false
    );
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI2
#[test]
fn todos_install_shared_wakeup_and_event_transport_without_receiver() {
    use instrukt_runner::installation::ResourceKind;
    let mut env = TestEnv::new();
    manager(&mut env);
    let _repo = project(&env, "work", "{todos: true}");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\nllm: {{screening: [{{url: http://127.0.0.1:1/v1, model: test-screener}}]}}\n{}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            env.nats_declaration()
        ),
    ).unwrap();
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    let installed = json(&env, &["install", "--json"]);
    assert_eq!(installed["findings"], serde_json::json!([]));
    let resources: Vec<ResourceKind> = installed["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| serde_json::from_value(resource["name"].clone()).unwrap())
        .collect();
    assert_eq!(
        resources
            .iter()
            .filter(|r| **r == ResourceKind::WakeUp)
            .count(),
        1
    );
    assert!(!resources.contains(&ResourceKind::Receiver));
    assert!(env.path("runtime-bin/active").exists());
    assert!(!env.instrukt_home().join("state/receiver").exists());
    let tick = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.tick.plist"))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name("instrukt-tick.timer"))
    };
    assert!(tick.is_file());
    if cfg!(target_os = "macos") {
        let output = env
            .command(&common::tool_executable("python3"), env.home())
            .args([
                "-c",
                "import plistlib,sys;print(plistlib.load(open(sys.argv[1],'rb'))['StartInterval'])",
            ])
            .arg(&tick)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .trim()
                .parse::<u64>()
                .unwrap(),
            60
        );
    } else {
        insta::assert_snapshot!(std::fs::read_to_string(&tick).unwrap(), @r#"
        [Unit]
        Description=instrukt runner wake-up every minute

        [Timer]
        OnCalendar=*-*-* *:*:00
        AccuracySec=1s

        [Install]
        WantedBy=timers.target
        "#);
    }
    let readers = env.nats_readers();
    assert!(readers.0.is_some() && readers.1.is_some());
    env.run(env.home(), ["install", "--check"]).success();
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI5
#[test]
fn repeated_install_preserves_infrastructure_and_repairs_missing_definition() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let _repo = project(&env, "work", "{todos: false}");
    event_config(&env, None);
    env.run(env.home(), ["install"]).success();
    use instrukt_runner::transport::{EventScope, nats};
    let scope = EventScope::Cluster;
    let cluster = nats_endpoints(&env).endpoint(scope).unwrap();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    let durable = format!("procedure-activation-{}", machine.trim());
    let checkpoint = cluster
        .publish(
            scope.subject(),
            nats::message_id("prior"),
            b"prior".to_vec(),
        )
        .unwrap()
        .sequence;
    let [message]: [_; 1] = cluster
        .fetch(scope.stream(), &durable, 1, None)
        .unwrap()
        .try_into()
        .unwrap();
    nats::acknowledge(&message, async_nats::jetstream::AckKind::Ack).unwrap();
    cluster
        .publish(
            scope.subject(),
            nats::message_id("waiting"),
            b"waiting".to_vec(),
        )
        .unwrap();
    let readers = env.nats_readers();
    assert_eq!(readers.1.unwrap().position, checkpoint);
    assert_eq!(readers.1.unwrap().unread, 1);
    let messages = env.nats_cluster_events();
    let secrets = env.instrukt_home().join("secrets.env");
    let credentials = std::fs::read(&secrets).unwrap();
    let config = env.instrukt_home().join("instrukt.yaml");
    let declaration = std::fs::read(&config).unwrap();
    let mutations = env.path("runtime-bin/mutations");
    std::fs::remove_file(&mutations).unwrap();
    let file = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.tick.plist"))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name("instrukt-tick.timer"))
    };
    let before = std::fs::read(&file).unwrap();
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    env.run(env.home(), ["install"]).success();
    assert_eq!(
        modified,
        std::fs::metadata(&file).unwrap().modified().unwrap()
    );
    assert!(!mutations.exists());
    assert_eq!(before, std::fs::read(&file).unwrap());
    std::fs::remove_file(&file).unwrap();
    env.run(env.home(), ["install", "--check"]).failure();
    assert!(!file.exists());
    env.run(env.home(), ["install"]).success();
    assert_eq!(before, std::fs::read(file).unwrap());
    env.run(env.home(), ["install", "--check"]).success();
    assert_eq!(readers, env.nats_readers());
    assert_eq!(messages, env.nats_cluster_events());
    assert_eq!(credentials, std::fs::read(secrets).unwrap());
    assert_eq!(declaration, std::fs::read(config).unwrap());
    assert!(!env.instrukt_home().join("state/nats").exists());
    let [waiting]: [_; 1] = cluster
        .fetch(scope.stream(), &durable, 1, None)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(waiting.payload.as_ref(), b"waiting");
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI7
#[test]
fn shared_demand_and_unreadable_projects_prevent_withdrawal() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let first = project(&env, "first", "{todos: true}");
    let second = project(&env, "second", "{todos: true}");
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    env.run(env.home(), ["install"]).success();
    first.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: first\nmodules: {{todos: false}}\n"
        ),
    );
    first.commit("disable todos");
    env.run(env.home(), ["install"]).success();
    assert!(env.path("runtime-bin/active").exists());
    second.write("instrukt.yaml", "invalid: [");
    env.run(env.home(), ["install"]).failure();
    assert!(env.path("runtime-bin/active").exists());
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI11
#[test]
fn last_disable_withdraws_owned_units_and_preserves_retained_work() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "work", "{todos: true}");
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(env.path("runtime-bin/active").exists());
    let (definition_dir, service_name) = if cfg!(target_os = "macos") {
        ("Library/LaunchAgents", "ai.instrukt.tick.plist")
    } else {
        (".config/systemd/user", "instrukt-tick.timer")
    };
    let file_name = env.service_name(service_name);
    let definition = env.home().join(definition_dir).join(&file_name);
    let unit = file_name.trim_end_matches(".plist");
    let registration = env.path(&format!("runtime-bin/registered-{unit}"));
    assert!(registration.is_file(), "the wake-up was never registered");
    assert!(
        definition.is_file(),
        "the wake-up definition was never installed"
    );
    let retained = env.instrukt_home().join("state/retained");
    std::fs::write(&retained, "pending work").unwrap();
    let credentials = env.instrukt_home().join("secrets.env");
    assert!(credentials.is_file());
    // Redis is no longer provisioned, but a legacy store remains user data.
    let redis = env.instrukt_home().join("state/redis/dump.rdb");
    std::fs::create_dir_all(redis.parent().unwrap()).unwrap();
    std::fs::write(&redis, b"legacy Redis data").unwrap();
    let database = env.instrukt_home().join("state/instrukt.db");
    {
        let home = instrukt_core::home::Home::at_user_home(env.home().into());
        let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.conn().execute_batch(
            "INSERT INTO events (id,name,payload,envelope,logged_at)
             VALUES ('retained-event','fixture.event','{}','{}','2026-01-01T00:00:00Z');
             INSERT INTO procedure_activations
               (event_id,procedure,exact_home,envelope,declaration,accepted_at,state)
             VALUES ('retained-event','fixture/procedure','fixture','{}','{}','2026-01-01T00:00:00Z','pending');",
        ).unwrap();
    }
    let foreign = env.path("runtime-bin/unit-operator-service");
    std::fs::write(&foreign, "").unwrap();
    let executable = env.path("runtime-bin/nats-server");
    let retained_files = common::Snapshot::over(
        vec![retained, credentials, redis, foreign, executable],
        vec![],
    );
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: work\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("disable todos");
    env.run(env.home(), ["install"]).success();
    assert!(!env.path("runtime-bin/active").exists());
    assert!(!registration.exists(), "the wake-up remains registered");
    assert!(
        !definition.exists(),
        "the wake-up definition remains installed"
    );
    let db = instrukt_core::state_db::rusqlite::Connection::open(database).unwrap();
    let pending: i64 = db
        .query_row(
            "SELECT count(*) FROM procedure_activations JOIN events ON events.id=event_id
         WHERE event_id='retained-event' AND state='pending'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1);
    assert!(
        retained_files.changed().is_empty(),
        "{:?}",
        retained_files.changed()
    );
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI10
#[test]
fn ticks_off_withdraws_owned_wakeup_and_reports_operator_scheduling() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let _repo = project(&env, "work", "{todos: true}");
    env.run(env.home(), ["install"]).success();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nticks: off\nmodules: {{history: false}}\nllm: {{screening: [{{url: http://127.0.0.1:1/v1, model: test-screener}}]}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.run(env.home(), ["install"]).success();
    insta::assert_json_snapshot!(json(&env, &["ticks", "status", "--json"])["mode"], @r#"
"operator"
"#);
    assert!(!env.path("runtime-bin/active").exists());
}

fn event_config(env: &TestEnv, ingress: Option<&str>) {
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{}{}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            ingress.unwrap_or(""),
            env.nats_declaration()
        ),
    )
    .unwrap();
}
#[test]
fn event_status_distinguishes_unprovisioned_and_prepared_readers() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let _repo = project(&env, "events", "{todos: false}");
    event_config(&env, None);
    // A filter to another module prepares no event readers.
    env.run(env.home(), ["install", "--module", "todos"])
        .success();
    assert_eq!(env.nats_readers(), (None, None));
    // Ensure machine-id exists so reader inspection runs against the live,
    // unprovisioned NATS server before `install` provisions streams/readers.
    let machine_id_path = env.instrukt_home().join("state/machine-id");
    if !machine_id_path.exists() {
        std::fs::create_dir_all(machine_id_path.parent().unwrap()).unwrap();
        std::fs::write(&machine_id_path, "0011223344556677\n").unwrap();
    }
    let machine_id = std::fs::read_to_string(&machine_id_path)
        .unwrap()
        .trim()
        .to_owned();
    let redact_machine = |value: &serde_json::Value| -> serde_json::Value {
        let text = masked(&env, &serde_json::to_string(value).unwrap())
            .replace(&machine_id, "<MACHINE_ID>");
        serde_json::from_str(&text).unwrap()
    };
    let unprovisioned = json(&env, &["events", "status", "--json"]);
    insta::assert_json_snapshot!(
        "events-status-transport-unprovisioned",
        redact_machine(&unprovisioned["transport"])
    );
    insta::assert_json_snapshot!(
        "events-status-findings-unprovisioned",
        redact_machine(&unprovisioned["findings"])
    );
    insta::assert_json_snapshot!(
        "events-status-infra-findings-unprovisioned",
        redact_machine(&unprovisioned["infrastructure"]["findings"])
    );
    let check_unprovisioned = env
        .run(
            env.home(),
            ["install", "--check", "--module", "events", "--json"],
        )
        .failure();
    let check_unprovisioned_json: serde_json::Value =
        serde_json::from_slice(&check_unprovisioned.get_output().stdout).unwrap();
    assert_eq!(
        check_unprovisioned_json["findings"],
        unprovisioned["infrastructure"]["findings"]
    );
    env.run(env.home(), ["install"]).success();
    let status = json(&env, &["events", "status", "--json"]);
    insta::assert_json_snapshot!(status["enabled_projects"], @r#"
[
  "events"
]
"#);
    insta::assert_json_snapshot!(
        "events-status-transport-provisioned",
        redact_machine(&status["transport"])
    );
    assert!(status["findings"].as_array().unwrap().is_empty());
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI6
#[test]
fn broken_established_local_endpoint_keeps_config_and_never_falls_back() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let _repo = project(&env, "events", "{todos: false}");
    // The local messaging endpoint is established, then its server goes down
    // while the cluster endpoint keeps working.
    let mut local = common::nats::NatsServer::new();
    let cluster = common::nats::NatsServer::new();
    let declaration = local.declaration(&env, Some(&cluster));
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n{declaration}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.run(env.home(), ["install"]).success();
    let machine_id = std::fs::read_to_string(env.instrukt_home().join("state/machine-id"))
        .unwrap()
        .trim()
        .to_owned();
    local.stop();
    let config = std::fs::read(env.instrukt_home().join("instrukt.yaml")).unwrap();
    env.run(env.home(), ["install"]).failure();
    assert_eq!(
        config,
        std::fs::read(env.instrukt_home().join("instrukt.yaml")).unwrap()
    );
    assert!(
        cluster.messages("INSTRUKT_LOCAL").is_empty(),
        "nothing local moves to the cluster endpoint"
    );
    let status = json(&env, &["events", "status", "--json"]);
    let transport: serde_json::Value = serde_json::from_str(
        &serde_json::to_string(&status["transport"])
            .unwrap()
            .replace(&machine_id, "<MACHINE_ID>"),
    )
    .unwrap();
    insta::assert_json_snapshot!("events-status-transport-local-unreachable", transport);
    // The stopped local endpoint produces one endpoint finding, not one per
    // local consumer; the healthy cluster endpoint produces none.
    assert_eq!(
        status["findings"].as_array().unwrap().len(),
        1,
        "unreachable local endpoint finding must not duplicate per local consumer: {:?}",
        status["findings"]
    );
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI4
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI9
#[test]
fn only_ingress_gets_receiver_and_non_ingress_needs_no_signing_material() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "events", "{todos: false}");
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks:\n  service: {{secret: '${{SIGNING_KEY}}'}}\n"));
    repo.commit("declare webhook");
    let health = ReceiverHealth::new(&env);
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '0000000000000000', port: {}}}\n",
            health.port
        )),
    );
    env.run(env.home(), ["install"]).success();
    let receiver = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name(&format!("ai.instrukt.webhooks-{}.plist", health.port)))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name(&format!("instrukt-webhooks-{}.socket", health.port)))
    };
    assert!(!receiver.exists());
    env.run(env.home(), ["webhooks", "serve", "--socket-activation"])
        .failure();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '{}', port: {}}}\n",
            machine.trim(),
            health.port
        )),
    );
    env.run(env.home(), ["install"]).failure();
    assert!(!receiver.exists());
    env.instrukt(env.home())
        .args(["secrets", "set", "SIGNING_KEY"])
        .write_stdin("test signing material")
        .assert()
        .success();
    env.run(env.home(), ["install"]).success();
    assert!(receiver.is_file());
    env.run(env.home(), ["install", "--check"]).success();
    if cfg!(target_os = "linux") {
        // The user's manager does not start at boot without a login: one
        // finding names every owned unit that needs it, and installation
        // leaves it as it is.
        let off = env.path("runtime-bin").join("linger-off");
        std::fs::write(&off, "").unwrap();
        let check = env
            .run(env.home(), ["install", "--check", "--json"])
            .failure();
        let report: serde_json::Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
        insta::assert_json_snapshot!(report["findings"], @r#"
        [
          "user service manager: the user's systemd manager does not start at boot without a login, so instrukt's owned units wait for one; enable it with `loginctl enable-linger`; it is needed by the receiver's socket and service, the minute timer"
        ]
        "#);
        // Installation reports the same one finding, and leaves the
        // prerequisite as it is: the check after it still reports it.
        let install = env.run(env.home(), ["install", "--json"]).failure();
        let report: serde_json::Value =
            serde_json::from_slice(&install.get_output().stdout).unwrap();
        insta::assert_json_snapshot!(report["findings"], @r#"
        [
          "user service manager: the user's systemd manager does not start at boot without a login, so instrukt's owned units wait for one; enable it with `loginctl enable-linger`; it is needed by the receiver's socket and service, the minute timer"
        ]
        "#);
        // Its one line points at the findings the JSON holds.
        insta::assert_snapshot!(
            String::from_utf8_lossy(&install.get_output().stderr),
            @"instrukt: the installation is incomplete; resolve each entry of the output's `findings` and run `instrukt install` again"
        );
        env.run(env.home(), ["install", "--check"]).failure();
        std::fs::remove_file(off).unwrap();
    }

    // A company home's source alone keeps the events dependencies and the
    // receiver while runner events are active, its signing value resolving
    // from the company's own file.
    let global = env.instrukt_home().join("instrukt.yaml");
    env.run(env.home(), ["config", "init", "--company", "acme"])
        .success();
    env.instrukt(env.home())
        .args(["secrets", "set", "COMPANY_KEY", "--company", "acme"])
        .write_stdin("company signing material")
        .assert()
        .success();
    let revision = env
        .run(
            env.home(),
            ["config", "get", "--company", "acme", "--revision"],
        )
        .success();
    let revision = String::from_utf8(revision.get_output().stdout.clone()).unwrap();
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--company",
            "acme",
            "--revision",
            revision.trim(),
            "--yaml",
            "{webhooks: {service: {secret: '${COMPANY_KEY}'}}}",
        ],
    )
    .success();
    let company_dir = env.instrukt_home().join("companies/acme");
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", "company.yaml"]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("remove project webhook");
    env.run(env.home(), ["install"]).success();
    assert!(receiver.is_file());
    assert!(env.path("runtime-bin/active").exists());
    env.run(env.home(), ["install", "--check"]).success();

    // Receiving and publishing need no agent: with another computer named as
    // the one that reacts, this ingress installs and checks its receiver with
    // no runtime chosen, for the company's source alone and with the
    // project's source beside it.
    let reacting = std::fs::read_to_string(&global)
        .unwrap()
        .replace("runner: {runtime: t3}\n", "")
        .replace(
            &format!("computer: '{}',", machine.trim()),
            &format!(
                "computer: '{}', reactions: '1111111111111111',",
                machine.trim()
            ),
        );
    std::fs::write(&global, &reacting).unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(receiver.is_file());
    env.run(env.home(), ["install", "--check"]).success();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks:\n  service: {{secret: '${{SIGNING_KEY}}'}}\n"
        ),
    );
    repo.commit("declare project webhook");
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    // Where this computer reacts itself, `runner.runtime` is configured.
    std::fs::write(
        &global,
        format!(
            "runner: {{runtime: t3}}\n{}",
            reacting.replace(", reactions: '1111111111111111'", "")
        ),
    )
    .unwrap();
    env.run(env.home(), ["install", "--check"]).success();
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI8
#[test]
fn held_socket_keeps_a_signed_request_across_receiver_restart_without_runner() {
    use instrukt_runner::events::EventEnvelope;
    use instrukt_runner::transport::{EventScope, nats};

    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "events", "{todos: false}");
    event_config(&env, None);
    env.run(env.home(), ["install"]).success();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks:\n  service: {{secret: '${{SIGNING_KEY}}'}}\n"));
    repo.commit("declare webhook");
    env.instrukt(env.home())
        .args(["secrets", "set", "SIGNING_KEY"])
        .write_stdin("diagnostic-test-key")
        .assert()
        .success();
    let code = r#"
import os, socket, subprocess, sys, json, hmac, hashlib, signal, http.client
binary, config, machine = sys.argv[1:]
held = socket.socket()
held.bind(('127.0.0.1', 0)); held.listen()
port = held.getsockname()[1]
with open(config, 'a') as out:
    out.write('\ningress: {computer: "' + machine + '", port: ' + str(port) + '}\n')
child = None
def start():
    pid = os.fork()
    if pid == 0:
        os.dup2(held.fileno(), 3); os.set_inheritable(3, True)
        os.environ['LISTEN_FDS'] = '1'; os.environ['LISTEN_FDNAMES'] = 'instrukt'
        os.environ['LISTEN_PID'] = str(os.getpid())
        os.execv(binary, [binary, 'webhooks', 'serve', '--socket-activation'])
    return pid
def stop(pid):
    os.kill(pid, signal.SIGTERM); os.waitpid(pid, 0)
def request(body, signature):
    client = http.client.HTTPConnection('127.0.0.1', port, timeout=5)
    client.request('POST', '/hooks/inbound/project/events/service', body, {'X-Hook-Signature':signature,'Content-Type':'application/json'})
    response = client.getresponse(); response.read(); client.close(); return response.status
try:
    child = start()
    assert request(b'{}', 'bad') == 401
    stop(child); child = None
    # Send while no receiver exists. The parent owns the listening socket and
    # retains the queued connection; the second receiver adopts its descriptor.
    queued = socket.create_connection(('127.0.0.1', port), timeout=5)
    body = b'{"name":"diagnostic","payload":{"value":1}}'
    signature = 'sha256=' + hmac.new(b'diagnostic-test-key', body, hashlib.sha256).hexdigest()
    queued.sendall(b'POST /hooks/inbound/project/events/service HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nX-Hook-Signature: '+signature.encode()+b'\r\nContent-Length: '+str(len(body)).encode()+b'\r\nConnection: close\r\n\r\n'+body)
    child = start()
    response = queued.recv(4096); queued.close()
    assert int(response.split(b' ')[1]) == http.HTTPStatus.ACCEPTED, response
finally:
    if child is not None: stop(child)
    held.close()
"#;
    // Give the installed durable a real checkpoint before the receiver runs.
    let scope = EventScope::Cluster;
    let cluster = nats_endpoints(&env).endpoint(scope).unwrap();
    let durable = format!("procedure-activation-{}", machine.trim());
    let publish_prior = |id: &str| {
        let event = serde_json::json!({
            "id": id, "type": "service.previous", "source": machine.trim(),
            "subject": "project:events", "time": "2030-01-01T00:00:00Z",
            "home": "project:events", "home_owner": "unresolved", "data": {}
        });
        cluster
            .publish(
                scope.subject(),
                nats::message_id(id),
                serde_json::to_vec(&event).unwrap(),
            )
            .unwrap()
            .sequence
    };
    let checkpoint = publish_prior("acknowledged-event");
    let [message]: [_; 1] = cluster
        .fetch(scope.stream(), &durable, 1, None)
        .unwrap()
        .try_into()
        .unwrap();
    nats::acknowledge(&message, async_nats::jetstream::AckKind::Ack).unwrap();
    // A replacement starting at the newest event must also lose this unread one.
    let waiting = publish_prior("waiting-event");
    let reader = || env.nats_readers().1.expect("the cluster reader exists");
    let before = reader();
    assert!(checkpoint > 0);
    assert_eq!(before.position, checkpoint);
    assert_eq!(before.unread, 1);
    let initial_events = env.nats_cluster_events();
    let output = env
        .command(std::path::Path::new("python3"), env.home())
        .arg("-c")
        .arg(code)
        .arg(env!("CARGO_BIN_EXE_instrukt"))
        .arg(env.instrukt_home().join("instrukt.yaml"))
        .arg(machine.trim())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The receiver never drains or resets the installed reader's position.
    let after = reader();
    assert_eq!(after.position, checkpoint);
    assert_eq!(after.unread, before.unread + 1);
    assert_eq!(env.nats_cluster_events(), initial_events + 1);
    let published = cluster
        .message(scope.stream(), waiting + 1)
        .unwrap()
        .unwrap();
    let event = EventEnvelope::decode(std::str::from_utf8(&published.payload).unwrap()).unwrap();
    assert_eq!(event.data["value"], 1);
}

struct ReceiverHealth {
    port: u16,
    server: std::sync::Arc<tiny_http::Server>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl ReceiverHealth {
    fn new(env: &TestEnv) -> Self {
        Self::with_response(env, 401)
    }
    fn with_response(env: &TestEnv, code: u16) -> Self {
        Self::serve(env, code == 401, code)
    }
    fn with_probe_and_response(env: &TestEnv, code: u16) -> Self {
        Self::serve(env, true, code)
    }
    fn serve(env: &TestEnv, answer_launch_probe: bool, code: u16) -> Self {
        let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = std::sync::Arc::clone(&server);
        let stopping = std::sync::Arc::clone(&stop);
        let home = env.instrukt_home();
        let thread = std::thread::spawn(move || {
            while !stopping.load(std::sync::atomic::Ordering::Acquire) {
                match reader.recv() {
                    Ok(request) => {
                        if request.url() == "/_instrukt/receiver" && answer_launch_probe {
                            use sha2::{Digest, Sha256};
                            let bytes =
                                std::fs::read(home.join(format!("state/receiver/{port}.json")))
                                    .unwrap();
                            request
                                .respond(tiny_http::Response::from_string(serde_json::json!({"pid": std::process::id(), "invocation": hex::encode(Sha256::digest(bytes))}).to_string()))
                                .unwrap();
                        } else {
                            request.respond(tiny_http::Response::empty(code)).unwrap();
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            server,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for ReceiverHealth {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

#[test]
fn receiver_restart_preserves_registration_and_port_change_starts_replacement_first() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "events", "{todos: false}");
    event_config(&env, None);
    env.run(env.home(), ["install"]).success();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    env.instrukt(env.home())
        .args(["secrets", "set", "SIGNING_KEY"])
        .write_stdin("test signing material")
        .assert()
        .success();
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks: {{service: {{secret: '${{SIGNING_KEY}}'}}}}\n"));
    repo.commit("declare webhook");
    let first = ReceiverHealth::new(&env);
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '{}', port: {}}}\n",
            machine.trim(),
            first.port
        )),
    );
    env.run(env.home(), ["install"]).success();
    // An install that changes nothing still writes the receiver's invocation
    // and restarts the receiver, keeping its socket; inspection changes
    // neither.
    use std::os::unix::fs::MetadataExt as _;
    let invocation = env
        .instrukt_home()
        .join(format!("state/receiver/{}.json", first.port));
    let written = std::fs::metadata(&invocation).unwrap().ino();
    let mutations = env.path("runtime-bin/mutations");
    std::fs::remove_file(&mutations).unwrap();
    env.run(env.home(), ["install"]).success();
    let rewritten = std::fs::metadata(&invocation).unwrap().ino();
    assert_ne!(rewritten, written);
    assert!(!std::fs::read_to_string(&mutations).unwrap().is_empty());
    std::fs::remove_file(&mutations).unwrap();
    env.run(env.home(), ["install", "--check"]).success();
    assert_eq!(std::fs::metadata(&invocation).unwrap().ino(), rewritten);
    assert!(!mutations.exists());
    for name in ["launchctl", "systemctl"] {
        let file = env.path(&format!("runtime-bin/{name}"));
        let before = std::fs::read_to_string(&file).unwrap();
        let guard = r#"
case "$*" in *webhooks*)
case "${FORBID_SOCKET_STOP:-}:$*" in
    1:*unload*|1:*disable*) exit 57;;
esac
if [ -n "${REPLACEMENT_UNIT:-}" ]; then
    case "$*" in *unload*|*disable*) [ -f "$REPLACEMENT_UNIT" ] || exit 58;; esac
fi
;; esac
"#;
        std::fs::write(
            file,
            before.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{guard}"), 1),
        )
        .unwrap();
    }
    env.set_env("FORBID_SOCKET_STOP", "1");
    let new_path = format!(
        "{}:/additional-runtime-tools",
        env.injected("PATH").unwrap()
    );
    env.set_env("PATH", &new_path);
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    env.remove_env("FORBID_SOCKET_STOP");
    let next = ReceiverHealth::new(&env);
    let next_unit = if cfg!(target_os = "macos") {
        env.service_name(&format!("ai.instrukt.webhooks-{}.plist", next.port))
            .trim_end_matches(".plist")
            .to_owned()
    } else {
        env.service_name(&format!("instrukt-webhooks-{}.socket", next.port))
    };
    env.set_env(
        "REPLACEMENT_UNIT",
        env.path(&format!("runtime-bin/unit-{next_unit}"))
            .to_str()
            .unwrap(),
    );
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '{}', port: {}}}\n",
            machine.trim(),
            next.port
        )),
    );
    let readers = env.nats_readers();
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    assert_eq!(readers, env.nats_readers());
    let broken = ReceiverHealth::with_response(&env, 503);
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '{}', port: {}}}\n",
            machine.trim(),
            broken.port
        )),
    );
    env.run(env.home(), ["install"]).failure();
    let pending = if cfg!(target_os = "macos") {
        env.service_name(&format!("ai.instrukt.webhooks-{}.plist", broken.port))
            .trim_end_matches(".plist")
            .to_owned()
    } else {
        env.service_name(&format!("instrukt-webhooks-{}.socket", broken.port))
    };
    let pending = env.path(&format!("runtime-bin/unit-{pending}"));
    assert!(pending.is_file());
    let current = env.path(&format!("runtime-bin/unit-{next_unit}"));
    assert!(current.is_file());
    env.remove_env("REPLACEMENT_UNIT");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("remove webhook");
    env.run(env.home(), ["install"]).success();
    assert!(!pending.exists());
    assert!(!current.exists());
    // A receiver's service systemd still lists, with no socket and no unit
    // file left, is found by its name and withdrawn.
    let service = env.path(&format!(
        "runtime-bin/unit-{}",
        env.service_name("instrukt-webhooks-12345.service")
    ));
    std::fs::write(&service, "").unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(!service.exists());
    // Its socket and service both listed while systemd reports their unit
    // files not found: both are stopped.
    let socket = env.path(&format!(
        "runtime-bin/unit-{}",
        env.service_name("instrukt-webhooks-12345.socket")
    ));
    std::fs::write(&socket, "").unwrap();
    std::fs::write(&service, "").unwrap();
    let systemctl = env.path("runtime-bin/systemctl");
    let wrapper = std::fs::read_to_string(&systemctl).unwrap();
    std::fs::write(
        &systemctl,
        wrapper
            .replacen(
                "operation=$1",
                "operation=$1\nif [ \"$operation\" = show ] && [ \"${3:-}\" = --property=LoadState ]; then echo not-found; exit 0; fi",
                1,
            )
            .replace("loaded active running", "not-found active running"),
    )
    .unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(!socket.exists());
    assert!(!service.exists());
    // A runner registration systemd keeps with its unit file gone, whose
    // environment names a home with a space: systemd prints that assignment
    // quoted. The default home leaves another home's registration, and the
    // home it names withdraws its own legacy one.
    let wrapper = std::fs::read_to_string(&systemctl).unwrap();
    std::fs::write(
        &systemctl,
        wrapper.replacen(
            "operation=$1",
            "operation=$1\nif [ \"$operation\" = show ] && [ \"$3\" = --property=Environment ]; then printf '%s\\n' \"$SYSTEMD_ENVIRONMENT\"; exit 0; fi",
            1,
        ),
    )
    .unwrap();
    let registration = env.path("runtime-bin/unit-instrukt-runner.service");
    let another = env.path("another home");
    std::fs::create_dir_all(&another).unwrap();
    env.set_env(
        "SYSTEMD_ENVIRONMENT",
        &format!(
            "HOME=/home/fixture \"INSTRUKT_HOME={}\" OTHER=value",
            another.display()
        ),
    );
    std::fs::write(&registration, "").unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(registration.exists());
    std::fs::write(
        another.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.set_env("INSTRUKT_HOME", another.to_str().unwrap());
    env.run(env.home(), ["install"]).success();
    assert!(!registration.exists());
    env.set_env(
        "INSTRUKT_HOME",
        env.home().join(".instrukt").to_str().unwrap(),
    );
    // Environment systemd's quoting never prints: a stray quote ending it,
    // or a quote never closed that swallows the home. Whose the registration
    // is cannot be established, so it is left in place and reported once:
    // by the default home's install, and by the install of a home other
    // than the default one, which meets it as an earlier registration.
    let elsewhere = std::path::PathBuf::from(format!("{}\"", env.instrukt_home().display()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let base = env.path("");
    let canonical = base.canonicalize().unwrap();
    let mut reported = Vec::new();
    let swallowed = format!("HOME=\"/home/fixture INSTRUKT_HOME={}", another.display());
    for (printed, installing) in [
        (format!("INSTRUKT_HOME={}", elsewhere.display()), None),
        (swallowed.clone(), None),
        (swallowed, Some(&another)),
    ] {
        env.set_env("SYSTEMD_ENVIRONMENT", &printed);
        if let Some(home) = installing {
            env.set_env("INSTRUKT_HOME", home.to_str().unwrap());
        }
        std::fs::write(&registration, "").unwrap();
        let installed = env.run(env.home(), ["install", "--json"]).success();
        env.set_env(
            "INSTRUKT_HOME",
            env.home().join(".instrukt").to_str().unwrap(),
        );
        assert!(registration.exists());
        let report: serde_json::Value =
            serde_json::from_slice(&installed.get_output().stdout).unwrap();
        let mut notices = report["notices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|notice| {
                notice
                    .as_str()
                    .unwrap()
                    .replace(canonical.to_str().unwrap(), "[base]")
                    .replace(base.to_str().unwrap(), "[base]")
            })
            .collect::<Vec<_>>();
        if cfg!(target_os = "macos") {
            insta::assert_snapshot!("alternate_launch_agents_notice", notices.remove(0));
        }
        assert_eq!(notices.len(), 1);
        reported.push(notices);
    }
    insta::assert_json_snapshot!(reported, @r#"
    [
      [
        "instrukt-runner.service (systemd): instrukt cannot tell which instrukt home this registration belongs to, so it was left running. Run `instrukt install` from the home it belongs to, or remove it yourself with `systemctl --user disable --now instrukt-runner.service`"
      ],
      [
        "instrukt-runner.service (systemd): instrukt cannot tell which instrukt home this registration belongs to, so it was left running. Run `instrukt install` from the home it belongs to, or remove it yourself with `systemctl --user disable --now instrukt-runner.service`"
      ],
      [
        "instrukt-runner.service (systemd): instrukt cannot tell which instrukt home this registration belongs to, so it was left running. Run `instrukt install` from the home it belongs to, or remove it yourself with `systemctl --user disable --now instrukt-runner.service`"
      ]
    ]
    "#);
}

#[test]
fn cron_withdrawal_removes_only_this_homes_marked_line_even_when_it_has_drifted() {
    let mut env = TestEnv::new();
    env.remove_env("INSTRUKT_CRONTAB_FILE");
    let repo = project(&env, "cron-work", "{todos: true}");
    let git = env
        .command(std::path::Path::new("/usr/bin/which"), env.home())
        .arg("git")
        .output()
        .unwrap();
    std::os::unix::fs::symlink(
        String::from_utf8(git.stdout).unwrap().trim(),
        env.path("runtime-bin/git"),
    )
    .unwrap();
    let crontab = env.path("runtime-bin/crontab");
    let table = env.path("crontab");
    let calls = env.path("native-cron.calls");
    std::fs::write(&crontab, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{1}'\ncase $1 in -l) if [ -f '{0}' ]; then /bin/cat '{0}'; else echo 'no crontab for fixture' >&2; exit 1; fi;; -) /bin/cat > '{0}';; esac\n", table.display(), calls.display())).unwrap();
    std::fs::set_permissions(crontab, std::fs::Permissions::from_mode(0o755)).unwrap();
    fake_uv(&env);
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    env.set_env("PATH", "");
    env.run(env.home(), ["install"]).success();
    let installed = std::fs::read_to_string(&table).unwrap();
    let operator = "17 * * * * /operator/job\n";
    let foreign = installed.replace(" tick ", " tick --operator-changed ") + operator;
    assert_ne!(installed, foreign);
    std::fs::write(&table, foreign.as_bytes()).unwrap();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: cron-work\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("disable todos");
    // The marked line is this home's whatever it now says: it is withdrawn,
    // and every other line is kept.
    env.run(env.home(), ["install"]).success();
    assert_eq!(std::fs::read_to_string(&table).unwrap(), operator);

    // File-only materialization preserves unrelated lines and never registers an account table.
    let calls_before = std::fs::read(&calls).unwrap();
    let selected = env.path("selected-crontab");
    std::fs::write(&selected, operator).unwrap();
    env.set_env("INSTRUKT_CRONTAB_FILE", selected.to_str().unwrap());
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: cron-work\nmodules: {{history: false, todos: true}}\ngithub: {{repository: fixture/project}}\n"),
    );
    repo.commit("enable todos");
    let file_only = env.run(env.home(), ["install"]).failure();
    let report = String::from_utf8_lossy(&file_only.get_output().stdout)
        .replace(env.home().to_str().unwrap(), "[FIXTURE]")
        .replace(selected.to_str().unwrap(), "[TABLE]");
    insta::assert_snapshot!("cron_file_only", masked(&env, &report));
    assert_eq!(
        std::fs::read_to_string(&selected).unwrap().lines().next(),
        Some(operator.trim_end())
    );
    assert_eq!(std::fs::read_to_string(&table).unwrap(), operator);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: cron-work\nmodules: {{history: false, todos: false}}\n"
        ),
    );
    repo.commit("disable todos again");
    env.run(env.home(), ["install"]).success();
    assert_eq!(std::fs::read_to_string(&selected).unwrap(), operator);
    assert_eq!(std::fs::read_to_string(&table).unwrap(), operator);
    assert_eq!(std::fs::read(&calls).unwrap(), calls_before);
}

#[cfg(target_os = "macos")]
struct CachedLaunchd {
    child: std::process::Child,
    socket: std::path::PathBuf,
    _dir: tempfile::TempDir,
    python: String,
}
#[cfg(target_os = "macos")]
impl CachedLaunchd {
    fn new(env: &mut TestEnv) -> Self {
        let python = env
            .command(std::path::Path::new("/usr/bin/which"), env.home())
            .arg("python3")
            .output()
            .unwrap();
        let python = String::from_utf8(python.stdout).unwrap().trim().to_owned();
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/launchd.py");
        let dir = tempfile::Builder::new()
            .prefix("instrukt-launchd-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("control");
        let child = env
            .command(std::path::Path::new(&python), env.home())
            .arg(&script)
            .arg("serve")
            .arg(&socket)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let fixture = Self {
            child,
            socket,
            _dir: dir,
            python: python.clone(),
        };
        crate::common::wait_until(
            "launchd fixture socket",
            std::time::Duration::from_secs(5),
            || fixture.socket.exists(),
        );
        let launchctl = env.path("runtime-bin/launchctl");
        std::fs::write(
            &launchctl,
            format!(
                "#!/bin/sh\nexec '{}' '{}' call '{}' \"$@\"\n",
                python,
                script.display(),
                fixture.socket.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(launchctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        fixture
    }
    fn request(&self, args: &[&str]) -> serde_json::Value {
        use std::io::{BufRead, Write};
        let mut socket = std::os::unix::net::UnixStream::connect(&self.socket).unwrap();
        serde_json::to_writer(&mut socket, args).unwrap();
        socket.write_all(b"\n").unwrap();
        let mut line = String::new();
        std::io::BufReader::new(socket)
            .read_line(&mut line)
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
}
#[cfg(target_os = "macos")]
impl Drop for CachedLaunchd {
    fn drop(&mut self) {
        use std::io::Write;
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&self.socket) {
            let _ = stream.write_all(b"[\"shutdown\"]\n");
        } else {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn launchd_cached_job_applies_the_desired_executable_and_environment_with_socket_custody() {
    let mut env = TestEnv::new();
    let fixture = CachedLaunchd::new(&mut env);
    let repo = project(&env, "events", "{todos: false}");
    event_config(&env, None);
    env.run(env.home(), ["install"]).success();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    env.instrukt(env.home())
        .args(["secrets", "set", "SIGNING_KEY"])
        .write_stdin("test signing material")
        .assert()
        .success();
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks: {{service: {{secret: '${{SIGNING_KEY}}'}}}}\n"));
    repo.commit("declare webhook");
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);
    event_config(
        &env,
        Some(&format!(
            "ingress: {{computer: '{}', port: {port}}}\n",
            machine.trim()
        )),
    );
    env.run(env.home(), ["install"]).success();
    let unit = env
        .service_name(&format!("ai.instrukt.webhooks-{port}.plist"))
        .trim_end_matches(".plist")
        .to_owned();
    let before = fixture.request(&["inspect", &unit]);
    let copied = env.path("replacement-instrukt");
    std::fs::copy(env!("CARGO_BIN_EXE_instrukt"), &copied).unwrap();
    env.set_env("PATH", "/usr/bin:/bin:/effective-runtime");
    let output = env
        .command(&copied, env.home())
        .arg("install")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let after = fixture.request(&["inspect", &unit]);
    assert_eq!(before["definition"], after["definition"]);
    assert_ne!(before["pid"], after["pid"]);
    assert_receiver_execution(&env, &after, &copied, port);
    assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_err());
    // The retained listener also accepts a real request from the replacement.
    use std::io::{Read, Write};
    let mut request = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    request
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    request.write_all(b"POST /hooks/inbound/project/events/service HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    request.read_to_string(&mut response).unwrap();
    insta::assert_snapshot!(response.lines().next().unwrap(), @"HTTP/1.1 401 Unauthorized");
}

#[test]
fn installation_inspection_reads_retained_foreign_project_facts_without_entering_its_checkout() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "retained", "{todos: true}");
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    env.run(env.home(), ["install"]).success();
    let before = env
        .run(env.home(), ["install", "--check", "--json"])
        .success()
        .get_output()
        .stdout
        .clone();
    std::fs::rename(repo.path(), env.path("moved-foreign-checkout")).unwrap();
    let after = env
        .run(env.home(), ["install", "--check", "--json"])
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(before, after);
}

#[test]
fn an_earlier_releases_installation_record_is_left_by_inspection_and_removed_by_install() {
    let mut env = TestEnv::new();
    env.remove_env("INSTRUKT_CRONTAB_FILE");
    let repo = project(&env, "migrating", "{todos: true}");
    let git = env
        .command(std::path::Path::new("/usr/bin/which"), env.home())
        .arg("git")
        .output()
        .unwrap();
    std::os::unix::fs::symlink(
        String::from_utf8(git.stdout).unwrap().trim(),
        env.path("runtime-bin/git"),
    )
    .unwrap();
    let crontab = env.path("runtime-bin/crontab");
    let table = env.path("crontab");
    std::fs::write(
        &crontab,
        format!(
            "#!/bin/sh\ncase $1 in -l) /bin/cat '{0}';; -) /bin/cat > '{0}';; *) exit 99;; esac\n",
            table.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(crontab, std::fs::Permissions::from_mode(0o755)).unwrap();
    fake_uv(&env);
    env.set_env("PATH", "");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    // Exact pre-change field set; only installation-specific addresses are substituted.
    let original = include_str!("../fixtures/installation-owned-v2-676e017-cron.json")
        .replace("__HOME__", env.home().to_str().unwrap())
        .replace("__PATH__", env.injected("PATH").unwrap())
        .replace("__EXE__", env!("CARGO_BIN_EXE_instrukt"));
    std::fs::write(&table, "").unwrap();
    env.run(repo.path(), ["install"]).success();
    let path = env.instrukt_home().join("state/installation/owned.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, original.as_bytes()).unwrap();
    let inspection_only =
        common::Snapshot::over(vec![], vec![env.home().into(), repo.path().into()]);
    env.run(repo.path(), ["install", "--check"]).success();
    assert_eq!(original.as_bytes(), std::fs::read(&path).unwrap());
    let changed = inspection_only.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "changed under the home: {changed:?}");
    // Installing finds the wake-up by its name, unchanged, and removes the
    // record its names replace.
    let table_before = std::fs::read(&table).unwrap();
    env.run(repo.path(), ["install"]).success();
    assert!(!path.exists());
    assert_eq!(table_before, std::fs::read(table).unwrap());
}

#[cfg(target_os = "macos")]
fn assert_receiver_execution(
    env: &TestEnv,
    job: &serde_json::Value,
    executable: &std::path::Path,
    port: u16,
) {
    use std::os::unix::fs::MetadataExt;
    let pid = job["pid"].to_string();
    let kernel = env
        .command(std::path::Path::new("/bin/ps"), env.home())
        .args(["-p", &pid, "-o", "comm="])
        .output()
        .unwrap();
    assert!(kernel.status.success());
    let program = String::from_utf8(kernel.stdout).unwrap();
    let observed = std::fs::metadata(program.trim_end()).unwrap();
    let desired = std::fs::metadata(executable).unwrap();
    assert_eq!(
        (observed.dev(), observed.ino()),
        (desired.dev(), desired.ino())
    );
    let process = env
        .command(std::path::Path::new("/bin/ps"), env.home())
        .args(["eww", "-p", &pid, "-o", "command="])
        .output()
        .unwrap();
    assert!(process.status.success());
    use sha2::{Digest, Sha256};
    let invocation = std::fs::read(
        env.instrukt_home()
            .join(format!("state/receiver/{port}.json")),
    )
    .unwrap();
    let digest = hex::encode(Sha256::digest(invocation));
    let rendered = String::from_utf8(process.stdout)
        .unwrap()
        .replace(&digest, "[INVOCATION]")
        .replace(&format!("LISTEN_PID={pid}"), "LISTEN_PID=[PID]")
        .replace(env.path("").to_str().unwrap(), "[TMP]/");
    // The harness's write fence names this computer's live home.
    let fence = format!("{}=", instrukt_core::fsx::FENCE_VARIABLE);
    let rendered = rendered
        .split_whitespace()
        .filter(|field| !field.starts_with("__CF_USER_TEXT_ENCODING="))
        // General tool context remains inherited and is not this invocation's payload.
        .filter(|field| {
            ![
                "TMPDIR=",
                "XDG_CONFIG_HOME=",
                "XDG_CACHE_HOME=",
                "XDG_STATE_HOME=",
            ]
            .iter()
            .any(|key| field.starts_with(key))
        })
        .map(|field| {
            if field.starts_with(&fence) {
                format!("{fence}[LIVE HOME]")
            } else {
                field.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    insta::assert_snapshot!("receiver_execution", rendered);
}

#[cfg(target_os = "macos")]
#[test]
fn pre_invocation_receiver_at_another_path_upgrades_without_releasing_its_socket() {
    let mut env = TestEnv::new();
    let fixture = CachedLaunchd::new(&mut env);
    env.set_env("PATH", "/usr/bin:/bin");
    let repo = project(&env, "events", "{todos: false}");
    event_config(&env, Some("ticks: off\n"));
    env.run(env.home(), ["install"]).success();
    let machine = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    env.instrukt(env.home())
        .args(["secrets", "set", "SIGNING_KEY"])
        .write_stdin("test signing material")
        .assert()
        .success();
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: events\nmodules: {{todos: false}}\nwebhooks: {{service: {{secret: '${{SIGNING_KEY}}'}}}}\n"));
    repo.commit("declare webhook");
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    event_config(
        &env,
        Some(&format!(
            "ticks: off\ningress: {{computer: '{}', port: {port}}}\n",
            machine.trim()
        )),
    );
    let original = env.path("original-instrukt");
    std::fs::write(
        &original,
        format!(
            "#!{}\n{}",
            fixture.python,
            include_str!("../support/pre-invocation-receiver.py")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&original, std::fs::Permissions::from_mode(0o755)).unwrap();
    let golden = include_str!("../fixtures/installation-owned-v2-676e017-launchd.json")
        .replace("__HOME__", env.home().to_str().unwrap())
        .replace("__EXE__", original.to_str().unwrap())
        .replace("__PATH__", env.injected("PATH").unwrap())
        .replace("__PORT__", &port.to_string())
        .replace(
            &format!("ai.instrukt.webhooks-{port}"),
            env.service_name(&format!("ai.instrukt.webhooks-{port}.plist"))
                .trim_end_matches(".plist"),
        )
        .replace(
            &format!("<key>HOME</key><string>{}</string>", env.home().display()),
            &format!(
                "<key>HOME</key><string>{}</string>",
                std::env::var("HOME").unwrap()
            ),
        );
    let record: serde_json::Value = serde_json::from_str(&golden).unwrap();
    for (file, contents) in record["resources"]["receiver"]["files"]
        .as_object()
        .unwrap()
    {
        let file = std::path::Path::new(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents.as_str().unwrap()).unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).unwrap();
        fixture.request(&["load", "-w", file.to_str().unwrap()]);
    }
    std::fs::create_dir_all(env.instrukt_home().join("state/installation")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/installation/owned.json"),
        golden.as_bytes(),
    )
    .unwrap();
    let unit = record["resources"]["receiver"]["unit"].as_str().unwrap();
    fixture.request(&["kickstart", "-k", &format!("gui/1/{unit}")]);
    common::wait_until(
        "legacy receiver started",
        std::time::Duration::from_secs(15),
        || {
            fixture.request(&["inspect", unit])["pid"]
                .as_u64()
                .is_some()
        },
    );
    let before = fixture.request(&["inspect", unit]);
    let untouched = common::Snapshot::over(vec![], vec![env.home().into()]);
    env.run(env.home(), ["install", "--check"]).failure();
    let changed = untouched.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "changed under the home: {changed:?}");
    let copied = env.path("replacement-instrukt");
    std::fs::copy(env!("CARGO_BIN_EXE_instrukt"), &copied).unwrap();
    env.set_env("PATH", "/usr/bin:/bin:/effective-runtime");
    let inspect = || {
        env.command(&copied, env.home())
            .args(["install", "--check"])
            .output()
            .unwrap()
    };
    let install = || {
        env.command(&copied, env.home())
            .arg("install")
            .output()
            .unwrap()
    };
    let output = install();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let after = fixture.request(&["inspect", unit]);
    assert_eq!(before["custody"], after["custody"]);
    assert_eq!(before["definition"], after["definition"]);
    assert_receiver_execution(&env, &after, &copied, port);
    let moved = env.path("temporarily-unavailable-checkout");
    std::fs::rename(repo.path(), &moved).unwrap();
    let inspection_only = common::Snapshot::over(vec![], vec![env.home().into()]);
    assert!(inspect().status.success());
    let changed = inspection_only.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "changed under the home: {changed:?}");
    std::fs::rename(moved, repo.path()).unwrap();
    fixture.request(&["force-legacy", unit]);
    common::wait_until(
        "legacy receiver restarted",
        std::time::Duration::from_secs(15),
        || {
            let job = fixture.request(&["inspect", unit]);
            job["pid"].as_u64().is_some() && job["pid"] != after["pid"]
        },
    );
    let unchanged = common::Snapshot::over(vec![], vec![env.home().into()]);
    assert!(!inspect().status.success());
    let changed = unchanged.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "changed under the home: {changed:?}");
    // A misleading unsigned 401 is insufficient when the native override did not apply.
    fixture.request(&["ignore-debug", "on"]);
    assert!(!install().status.success());
    fixture.request(&["ignore-debug", "off"]);
    assert!(install().status.success());
    let repaired = fixture.request(&["inspect", unit]);
    assert_eq!(before["custody"], repaired["custody"]);
    assert_receiver_execution(&env, &repaired, &copied, port);
    // Native debug overrides are one-shot: the running receiver prepares the next start too.
    fixture.request(&["kickstart", "-k", &format!("gui/1/{unit}")]);
    // A kickstart reply reports the fork, not receiver readiness. Wait for the
    // replacement process and its successful public installation inspection.
    common::wait_until(
        "receiver restart completed",
        std::time::Duration::from_secs(15),
        || {
            let job = fixture.request(&["inspect", unit]);
            job["pid"].as_u64().is_some()
                && job["pid"] != repaired["pid"]
                && inspect().status.success()
        },
    );
    assert!(inspect().status.success());
    let restarted = fixture.request(&["inspect", unit]);
    assert_eq!(before["custody"], restarted["custody"]);
    assert_receiver_execution(&env, &restarted, &copied, port);
    fixture.request(&["stop-process", unit]);
    common::wait_until(
        "receiver stopped",
        std::time::Duration::from_secs(15),
        || fixture.request(&["inspect", unit])["pid"].is_null(),
    );
    let cold = common::Snapshot::over(vec![], vec![env.home().into()]);
    assert!(!inspect().status.success());
    let changed = cold.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "changed under the home: {changed:?}");
    let stopped = fixture.request(&["inspect", unit]);
    assert_eq!(stopped["queued"], serde_json::Value::Bool(false));
    assert_eq!(before["custody"], stopped["custody"]);
}

fn github_installation() -> (TestEnv, Repo, common::github::FakeGitHub) {
    let env = TestEnv::new();
    fake_uv(&env);
    let repo = project(&env, "github-ready", "{todos: true}");
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    let file = env.instrukt_home().join("instrukt.yaml");
    let config = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, format!("{config}ticks: off\n")).unwrap();
    env.run(repo.path(), ["install"]).success();
    (env, repo, github)
}

fn github_check(env: &TestEnv, repo: &Repo, healthy: bool) -> serde_json::Value {
    let mut command = env.instrukt(repo.path());
    command.args(["install", "--check", "--module", "todos", "--json"]);
    // Inspection asks T3 for its projects: the token T3 issues and revokes
    // for that read is T3's own state, not a change inspection made.
    let trees = std::fs::read_dir(env.path(""))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            !path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("t3-")
        })
        .collect();
    let guard = common::Snapshot::over(vec![], trees);
    let output = if healthy {
        command.assert().success()
    } else {
        command.assert().failure()
    };
    let changed = guard.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "inspection changed {changed:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    report["findings"].clone()
}

#[test]
fn github_readiness_checks_existing_reflection_surfaces_without_mutating_them_or_local_files() {
    let (env, repo, github) = github_installation();
    github.add_project("fixture", 1).unwrap();
    let issue = github
        .seed_issue(
            "fixture/project",
            common::github::IssueSeed {
                title: "Existing work".into(),
                ..Default::default()
            },
        )
        .unwrap();
    repo.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: github-ready\nmodules: {{history: false, todos: true}}\nrunner: {{runtime: t3}}\ngithub: {{repository: fixture/project}}\nboard: fixture/1\n"));
    let issues = github.issues("fixture/project").unwrap();
    let artifacts = github.artifacts("fixture/project", issue).unwrap();
    let fields = github.project_fields("fixture", 1).unwrap();
    let views = github.project_views("fixture", 1).unwrap();
    let items = github.project_items("fixture", 1).unwrap();
    assert_eq!(github_check(&env, &repo, true), serde_json::json!([]));
    assert_eq!(github.issues("fixture/project").unwrap(), issues);
    assert_eq!(
        github.artifacts("fixture/project", issue).unwrap(),
        artifacts
    );
    assert_eq!(github.project_fields("fixture", 1).unwrap(), fields);
    assert_eq!(github.project_views("fixture", 1).unwrap(), views);
    assert_eq!(github.project_items("fixture", 1).unwrap(), items);
}

#[test]
fn github_readiness_refuses_a_missing_protected_key_even_with_process_tokens() {
    let (mut env, repo, _github) = github_installation();
    std::fs::remove_file(env.instrukt_home().join("secrets.env")).unwrap();
    env.set_env("GH_TOKEN", "must-not-substitute");
    env.set_env("GITHUB_TOKEN", "must-not-substitute");
    insta::assert_json_snapshot!(
        "github-readiness-missing-key",
        github_check(&env, &repo, false)
    );
}

#[test]
fn github_readiness_reports_rate_limiting_as_unmet_and_preserves_local_state() {
    let (env, repo, github) = github_installation();
    github
        .respond_once(
            "GET",
            "/repos/fixture/project/issues",
            common::github::CannedResponse {
                status: 429,
                headers: vec![
                    ("X-RateLimit-Remaining".into(), "0".into()),
                    ("X-RateLimit-Reset".into(), "4070908800".into()),
                ],
                body: serde_json::json!({"message":"rate limited"}),
            },
        )
        .unwrap();
    insta::assert_json_snapshot!(
        "github-readiness-rate-limited",
        github_check(&env, &repo, false)
    );
}

#[test]
fn github_readiness_is_outside_an_events_only_inspection() {
    let (env, repo, github) = github_installation();
    std::fs::remove_file(env.instrukt_home().join("secrets.env")).unwrap();
    github.clear_requests().unwrap();
    env.run(repo.path(), ["install", "--check", "--module", "events"])
        .success();
    assert!(github.requests().unwrap().is_empty());
}

/// History alone, with the home's own NATS server declared: no event
/// transport is asked of it.
fn history_fixture() -> (TestEnv, Repo) {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "history", "{todos: false}");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: history\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("configure fixture");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\n{}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            env.nats_declaration()
        ),
    )
    .unwrap();
    (env, repo)
}
/// The local NATS server as an installation report names it.
fn nats_resource(report: &serde_json::Value) -> &serde_json::Value {
    report["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["name"] == "nats")
        .unwrap()
}
/// The event streams on `env`'s NATS server.
fn event_streams(env: &TestEnv) -> Vec<Option<async_nats::jetstream::stream::Info>> {
    use instrukt_runner::transport::EventScope;
    let endpoint = nats_endpoints(env).endpoint(EventScope::Local).unwrap();
    [EventScope::Local, EventScope::Cluster]
        .into_iter()
        .map(|scope| endpoint.stream_info(scope.stream()).unwrap())
        .collect()
}
// spec: project/instrukt/spec/feature/runner/module-installation UC-MI3
#[test]
fn background_maintenance_installs_only_its_dependencies() {
    use serde_json::{Value, json};
    let names = |report: &Value| -> Vec<String> {
        report["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|resource| resource["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Event responses with no sources: both endpoints checked, readers
    // prepared, the wake-up following tick policy, and no receiver.
    let (env, _repo) = history_fixture();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            env.nats_declaration()
        ),
    )
    .unwrap();
    let events = json(&env, &["install", "--module", "events", "--json"]);
    assert!(
        events["findings"].as_array().unwrap().is_empty(),
        "{events}"
    );
    assert!(names(&events).contains(&"wake-up".to_owned()));
    assert!(!names(&events).contains(&"receiver".to_owned()));
    assert!(event_streams(&env).iter().all(Option::is_some));

    // Only history on an operator computer: its periodic wake-up and the local
    // NATS server for merged search, with no event streams or consumers.
    let (env, repo) = history_fixture();
    let calls = env.path("t3-state/calls");
    let before = std::fs::read(&calls).unwrap_or_default();
    let history = json(&env, &["install", "--module", "history", "--json"]);
    assert_eq!(history["findings"], json!([]));
    let mut installed = names(&history);
    installed.sort();
    assert_eq!(installed, vec!["nats", "wake-up"]);
    assert_eq!(
        nats_resource(&history)["disposition"],
        "externally_supplied"
    );
    assert_eq!(event_streams(&env), vec![None, None]);
    assert_eq!(std::fs::read(&calls).unwrap_or_default(), before);
    let tick = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.tick.plist"))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name("instrukt-tick.timer"))
    };
    assert!(tick.is_file());
    if cfg!(target_os = "macos") {
        let definition = read_plist(&env, &tick);
        assert_eq!(
            definition["ProgramArguments"],
            json!([
                std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
                    .canonicalize()
                    .unwrap()
                    .display()
                    .to_string(),
                "tick"
            ])
        );
        assert_eq!(definition["StartInterval"], 60);
        assert_eq!(
            definition["EnvironmentVariables"]["INSTRUKT_HOME"],
            env.instrukt_home().display().to_string()
        );
    } else {
        insta::assert_snapshot!(
            std::fs::read_to_string(&tick).unwrap(),
            @r#"
        [Unit]
        Description=instrukt runner wake-up every minute

        [Timer]
        OnCalendar=*-*-* *:*:00
        AccuracySec=1s

        [Install]
        WantedBy=timers.target
        "#
        );
    }
    // Its inspection checks the same infrastructure and changes nothing.
    let guard = common::Snapshot::over(vec![], vec![env.home().into(), repo.path().into()]);
    let inspected = env
        .run(
            repo.path(),
            ["install", "--module", "history", "--check", "--json"],
        )
        .success();
    let inspected: Value = serde_json::from_slice(&inspected.get_output().stdout).unwrap();
    assert_eq!(inspected["findings"], json!([]), "{inspected}");
    let changed = guard.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "inspection changed {changed:?}");
    assert_eq!(event_streams(&env), vec![None, None]);

    // In a company environment history demands no NATS server and no
    // fleet query on the cluster endpoint; only its wake-up.
    let (env, _repo) = history_fixture();
    std::fs::write(
        env.home().join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let company = json(&env, &["install", "--json"]);
    assert_eq!(company["findings"], json!([]), "{company}");
    assert!(names(&company).contains(&"wake-up".to_owned()));
    // The machine's declared server is reported as it is; history installs and
    // changes nothing on it.
    assert!(
        company["resources"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|resource| resource["name"] == "nats")
            .all(|resource| resource["disposition"] == "externally_supplied")
    );
    let fleet = nats_endpoints(&env)
        .endpoint(instrukt_runner::transport::EventScope::Cluster)
        .unwrap()
        .stream_info("INSTRUKT_FLEET")
        .unwrap();
    assert!(fleet.is_none());

    // Retention adds no wake-up of its own: it runs where the runner already
    // runs.
    let (env, repo) = history_fixture();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: history\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("configure fixture");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{purge_finished_after: 90d}}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let retention = json(&env, &["install", "--json"]);
    assert_eq!(retention["findings"], json!([]), "{retention}");
    assert!(!names(&retention).contains(&"wake-up".to_owned()));
}

#[test]
fn todos_filter_keeps_history_prerequisites_out_of_its_scope() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let repo = project(&env, "work", "{todos: true}");
    // Global leaves `modules.history` at its default (`true`) so full install
    // demands NATS for history while `--module todos` stays scoped to todos.
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: work\nmodules: {{todos: true}}\ngithub: {{repository: fixture/project}}\n"
        ),
    );
    repo.commit("configure fixture");
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    env.run(env.home(), ["install", "--module", "todos"])
        .success();
    env.run(env.home(), ["install", "--module", "todos", "--check"])
        .success();
    let full = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let result: serde_json::Value = serde_json::from_slice(&full.get_output().stdout).unwrap();
    assert_eq!(result["findings"].as_array().unwrap().len(), 2);
    insta::assert_json_snapshot!(result["findings"], @r#"
    [
      "nats: `nats` not written yet; run `instrukt install`",
      "platform docs: platform documentation for instrukt 0.1.0 is missing (company, general, marketing, sdlc, system); run `instrukt install`"
    ]
    "#);
}

fn blueprint_machine() -> TestEnv {
    let mut env = TestEnv::new();
    let bin = env.path("blueprint-bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in ["git", "kill", "mkdir", "cat", "chmod"] {
        let found = env
            .command(std::path::Path::new("/usr/bin/which"), env.home())
            .arg(tool)
            .output()
            .unwrap();
        assert!(found.status.success());
        std::os::unix::fs::symlink(
            String::from_utf8(found.stdout).unwrap().trim(),
            bin.join(tool),
        )
        .unwrap();
    }
    env.set_env("PATH", bin.to_str().unwrap());
    env
}

fn fake_uv(env: &TestEnv) {
    let pin = include_str!("../../../instrukt-blueprint/graphify.version").trim();
    let root = env.instrukt_home();
    let script = format!(
        r#"#!/bin/sh
set -eu
PATH="/bin:/usr/bin:$PATH"
[ "$1" = tool ] && [ "$2" = install ] && [ "$3" = 'graphifyy=={pin}' ]
[ "$UV_TOOL_DIR" = '{root}/tools/uv' ]
[ "$UV_TOOL_BIN_DIR" = '{root}/tools/bin' ]
mkdir -p "$UV_TOOL_DIR/graphifyy" "$UV_TOOL_BIN_DIR"
cat > "$UV_TOOL_BIN_DIR/graphify" <<'TOOL'
#!/bin/sh
[ "$1" = --version ] && [ "$PYTHONDONTWRITEBYTECODE" = 1 ] || exit 9
echo 'graphify {pin}'
TOOL
chmod +x "$UV_TOOL_BIN_DIR/graphify"
"#,
        root = root.display()
    );
    let file = env.path("runtime-bin/uv");
    std::fs::write(&file, script).unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI12
#[test]
fn blueprint_installs_private_pin_reuses_it_and_repairs_drift() {
    let env = blueprint_machine();
    let repo = project(&env, "blueprint", "{todos: true}");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nticks: off\nmodules: {{history: false}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    let missing_uv = env
        .run(env.home(), ["install", "--module", "todos", "--json"])
        .failure();
    let report: serde_json::Value =
        serde_json::from_slice(&missing_uv.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(report["findings"], @r#"
    [
      "Graphify: uv is required to install Graphify; install uv and rerun `instrukt install`: cannot start `uv`: No such file or directory (os error 2)"
    ]
    "#);
    assert!(!env.instrukt_home().join("tools/bin/graphify").exists());
    fake_uv(&env);
    std::fs::write(env.path("runtime-bin/uv"), "#!/bin/sh\nexit 23\n").unwrap();
    let failed_uv = env
        .run(env.home(), ["install", "--module", "todos", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&failed_uv.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(report["findings"], @r#"
    [
      "Graphify: uv could not install Graphify; resolve the package prerequisite and rerun `instrukt install`: "
    ]
    "#);
    fake_uv(&env);
    let before = common::Snapshot::over(vec![], vec![env.home().into()]);
    env.run(env.home(), ["install", "--check", "--module", "todos"])
        .failure();
    let changed = before.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "{changed:?}");
    env.run(env.home(), ["install", "--module", "todos"])
        .success();
    let binary = env.instrukt_home().join("tools/bin/graphify");
    assert!(binary.is_file());
    let installed = std::fs::read(&binary).unwrap();
    // A matching install needs no package operation (nor a working uv).
    std::fs::write(env.path("runtime-bin/uv"), "#!/bin/sh\nexit 23\n").unwrap();
    env.run(env.home(), ["install", "--module", "todos"])
        .success();
    env.run(env.home(), ["install", "--module", "todos", "--check"])
        .success();
    assert!(!env.path("runtime-bin/calls").exists());
    for tool in ["#!/bin/sh\necho 'graphify 0.0.0'\n", "#!/bin/sh\nexit 8\n"] {
        std::fs::write(&binary, tool).unwrap();
        let before = common::Snapshot::over(vec![], vec![env.home().into()]);
        env.run(env.home(), ["install", "--check"]).failure();
        let changed = before.changed_excluding_sqlite_read_sidecars();
        assert!(changed.is_empty(), "{changed:?}");
        fake_uv(&env);
        env.run(env.home(), ["install"]).success();
        assert_eq!(installed, std::fs::read(&binary).unwrap());
    }
    std::fs::remove_file(&binary).unwrap();
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    assert_eq!(installed, std::fs::read(&binary).unwrap());

    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: blueprint\nmodules: {{todos: false}}\n"
        ),
    );
    std::fs::remove_file(env.path("runtime-bin/uv")).unwrap();
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    assert_eq!(installed, std::fs::read(&binary).unwrap());
    std::fs::remove_file(&binary).unwrap();
    env.run(env.home(), ["install", "--check"]).success();
    env.run(env.home(), ["install"]).success();
    assert!(!binary.exists());
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI15
#[test]
fn install_over_definitions_instrukt_wrote_without_its_records() {
    use crate::fixtures::conversing::{MEMBERS, company_home, slack_settings, wait};
    use crate::fixtures::slack::{APP_TOKEN, BOT_TOKEN};
    let mut c = isolated_company("");
    let manager = ServiceManager::new(&mut c.env);
    #[cfg(target_os = "macos")]
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let macos = cfg!(target_os = "macos");
    if !macos {
        // The user's systemd manager starts at boot without a login.
        manager.linger(true);
    }
    let units = |env: &TestEnv| {
        if macos {
            env.home().join("Library/LaunchAgents")
        } else {
            env.home().join(".config/systemd/user")
        }
    };
    let runner_definition = |env: &TestEnv| -> std::path::PathBuf {
        let output = env
            .run(env.home(), ["events", "status", "--json"])
            .success();
        let status: serde_json::Value =
            serde_json::from_slice(&output.get_output().stdout).unwrap();
        status["runner_service"]["paths"][0]
            .as_str()
            .unwrap()
            .into()
    };
    // A definition under another name, and an earlier release's record of
    // what installation wrote.
    std::fs::create_dir_all(units(&c.env)).unwrap();
    // Its name shares the runner's prefix and is still another name.
    let other = units(&c.env).join(if macos {
        "ai.instrukt.runner-old.plist"
    } else {
        "instrukt-runner-old.service"
    });
    std::fs::write(&other, "a definition under another name\n").unwrap();
    let record = c.env.instrukt_home().join("state/installation/owned.json");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "{}").unwrap();
    c.env.run(c.env.home(), ["install"]).success();
    wait("the service's connection", || c.slack.connections() == 1);
    assert!(!record.exists());
    // The runner's definition is changed by hand, with no record of what
    // installation wrote: installing writes it again and restarts the service.
    let definition = runner_definition(&c.env);
    let written = std::fs::read_to_string(&definition).unwrap();
    let path = c.env.injected("PATH").unwrap().to_owned();
    std::fs::write(&definition, written.replace(&path, "/changed")).unwrap();
    let pid = manager.pid();
    c.env.run(c.env.home(), ["install"]).success();
    assert_eq!(std::fs::read_to_string(&definition).unwrap(), written);
    assert_ne!(manager.pid(), pid);
    wait("the restarted service's connection", || {
        c.slack.connections() == 2
    });
    assert_eq!(
        std::fs::read(&other).unwrap(),
        b"a definition under another name\n"
    );
    // A second home on the computer, not the default one, whose wake-up an
    // earlier release registered under the default name.
    let second = c.env.path("second-home");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(
        second.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let root = second.display().to_string();
    let legacy = if macos {
        units(&c.env).join("ai.instrukt.tick.plist")
    } else {
        units(&c.env).join("instrukt-tick.service")
    };
    std::fs::write(
        &legacy,
        if macos {
            format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>ai.instrukt.tick</string><key>EnvironmentVariables</key><dict><key>INSTRUKT_HOME</key><string>{root}</string></dict></dict></plist>\n"
            )
        } else {
            format!("[Service]\nEnvironment=\"INSTRUKT_HOME={root}\"\n")
        },
    )
    .unwrap();
    let first = std::fs::read(&definition).unwrap();
    c.env.set_env("INSTRUKT_HOME", &root);
    company_home(
        &c.env,
        "beta",
        APP_TOKEN,
        BOT_TOKEN,
        &slack_settings(MEMBERS, ""),
    );
    // While a company home of the second home cannot be read, its demand is
    // incomplete: the earlier unit naming it is not withdrawn.
    let broken = second.join("companies/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("company.yaml"), "invalid: [").unwrap();
    c.env.run(c.env.home(), ["install"]).failure();
    assert!(legacy.exists());
    std::fs::remove_dir_all(&broken).unwrap();
    let installed = c.env.run(c.env.home(), ["install", "--json"]).success();
    let report: serde_json::Value = serde_json::from_slice(&installed.get_output().stdout).unwrap();
    // It installs under its own names: the first home's runner definition is
    // byte-identical, and the earlier default-named unit naming it is gone.
    let suffixed: std::path::PathBuf = report["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["name"] == "runner service")
        .unwrap()["paths"][0]
        .as_str()
        .unwrap()
        .into();
    assert_ne!(suffixed, definition);
    assert_eq!(suffixed.parent(), definition.parent());
    // The manager runs the second home's service with the second home.
    let unit = if macos {
        suffixed.file_stem()
    } else {
        suffixed.file_name()
    }
    .unwrap()
    .to_str()
    .unwrap();
    let running = manager.request(&["inspect", unit]);
    assert!(running["pid"].as_u64().is_some());
    let environment = if macos {
        &running["definition"]["EnvironmentVariables"]
    } else {
        &running["environment"]
    };
    assert_eq!(environment["INSTRUKT_HOME"].as_str(), Some(root.as_str()));
    assert_eq!(std::fs::read(&definition).unwrap(), first);
    assert!(!legacy.exists());
    c.env.set_env(
        "INSTRUKT_HOME",
        c.env.home().join(".instrukt").to_str().unwrap(),
    );
    assert_eq!(runner_definition(&c.env), definition);

    // The default home: under the default runner name, a unit an earlier
    // release wrote for another home. This home demands no runner, and its
    // install leaves that unit as it is.
    let mut env = TestEnv::new();
    env.set_env(
        "INSTRUKT_HOME",
        env.home().join(".instrukt").to_str().unwrap(),
    );
    let default_manager = ServiceManager::new(&mut env);
    if !macos {
        default_manager.linger(true);
    }
    let _repo = project(&env, "events", "{todos: false}");
    event_config(&env, Some("ticks: off\n"));
    let elsewhere = env.path("elsewhere/.instrukt").display().to_string();
    let foreign = if macos {
        env.home()
            .join("Library/LaunchAgents/ai.instrukt.runner.plist")
    } else {
        env.home()
            .join(".config/systemd/user/instrukt-runner.service")
    };
    std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
    let foreign_text = if macos {
        format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>ai.instrukt.runner</string><key>EnvironmentVariables</key><dict><key>INSTRUKT_HOME</key><string>{elsewhere}</string></dict></dict></plist>\n"
        )
    } else {
        format!("[Service]\nEnvironment=\"INSTRUKT_HOME={elsewhere}\"\n")
    };
    std::fs::write(&foreign, &foreign_text).unwrap();
    env.run(env.home(), ["install"]).success();
    assert_eq!(std::fs::read_to_string(&foreign).unwrap(), foreign_text);

    // The other home's runner stays registered under the default name with
    // its definition file gone: the environment the manager keeps for it
    // names that home, and this default home's install leaves it running.
    let job = if macos {
        format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>ai.instrukt.runner</string><key>ProgramArguments</key><array><string>/bin/sleep</string><string>600</string></array><key>RunAtLoad</key><true/><key>EnvironmentVariables</key><dict><key>INSTRUKT_HOME</key><string>{elsewhere}</string></dict></dict></plist>\n"
        )
    } else {
        format!(
            "[Service]\nExecStart=/bin/sleep 600\nEnvironment=\"INSTRUKT_HOME={elsewhere}\"\n\n[Install]\nWantedBy=default.target\n"
        )
    };
    std::fs::write(&foreign, &job).unwrap();
    let unit = if macos {
        default_manager.request(&["load", "-w", foreign.to_str().unwrap()]);
        "ai.instrukt.runner"
    } else {
        default_manager.request(&["daemon-reload"]);
        default_manager.request(&["enable", "--now", "instrukt-runner.service"]);
        "instrukt-runner.service"
    };
    let running = default_manager.request(&["inspect", unit])["pid"].as_u64();
    assert!(running.is_some());
    std::fs::remove_file(&foreign).unwrap();
    env.run(env.home(), ["install"]).success();
    if macos {
        assert_eq!(default_manager.request(&["list", unit])["ok"], true);
    }
    assert_eq!(
        default_manager.request(&["inspect", unit])["pid"].as_u64(),
        running
    );
}

// spec: project/instrukt/spec/feature/configuration/configuration-editing UC-CE3
#[test]
fn installation_reports_event_responses_without_the_event_transport() {
    let mut env = TestEnv::new();
    manager(&mut env);
    // The machine configures `runner.runtime` without declaring `nats:`.
    let _repo = project(&env, "events", "{todos: false}");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let checked = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&checked.get_output().stdout).unwrap();
    let base = env.path("");
    let canonical = base.canonicalize().unwrap();
    let findings = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            finding
                .as_str()
                .unwrap()
                .replace(canonical.to_str().unwrap(), "[base]/")
                .replace(base.to_str().unwrap(), "[base]/")
                .replace("[base]//", "[base]/")
        })
        .collect::<Vec<_>>();
    insta::assert_json_snapshot!(findings, @r#"
    [
      "project events: `events` [base]/home/.instrukt/state/configuration/events.yaml has no retained desired configuration; run instrukt install to record it",
      "nats: `nats` not written yet; run `instrukt install`",
      "platform docs: platform documentation for instrukt 0.1.0 is missing (company, general, marketing, sdlc, system); run `instrukt install`",
      "runtime project [base]/home/.instrukt/platform: platform execution root is absent; run `instrukt install`",
      "wake-up: missing/broken registration; run instrukt install after resolving prerequisites"
    ]
    "#);
}

/// The computer's service manager as a stand-in at the process boundary:
/// launchd on macOS, the user's systemd manager (with `loginctl`) on Linux.
/// It runs each definition's real command line and environment, keeps
/// loaded, enabled and running apart, restarts exited services by their own
/// policy and starts them again after a simulated restart of the computer.
struct ServiceManager {
    child: std::process::Child,
    socket: std::path::PathBuf,
    _dir: tempfile::TempDir,
    unit: String,
    agents: std::path::PathBuf,
}
impl ServiceManager {
    fn new(env: &mut TestEnv) -> Self {
        let python = env
            .command(std::path::Path::new("/usr/bin/which"), env.home())
            .arg("python3")
            .output()
            .unwrap();
        let python = String::from_utf8(python.stdout).unwrap().trim().to_owned();
        let (script, unit, commands): (&str, &str, &[&str]) = if cfg!(target_os = "macos") {
            ("launchd.py", "ai.instrukt.runner", &["launchctl"])
        } else {
            (
                "systemd.py",
                "instrukt-runner.service",
                &["systemctl", "loginctl"],
            )
        };
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support")
            .join(script);
        let dir = tempfile::Builder::new()
            .prefix("instrukt-manager-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("control");
        common::stt_timings::enable_for_current_thread();
        let units = std::path::PathBuf::from(env.injected("SYSTEMD_UNIT_PATH").unwrap());
        let mut command = env.command(std::path::Path::new(&python), env.home());
        command
            .arg(&script)
            .arg("serve")
            .arg(&socket)
            .arg(&units)
            .stdout(std::process::Stdio::null());
        if let Some(stderr) = common::stt_timings::stand_in_stderr() {
            command
                .env("INSTRUKT_STT_TIMINGS_ENABLE", "1")
                .stderr(std::process::Stdio::from(stderr));
        }
        let child = command.spawn().unwrap();
        crate::common::wait_until(
            "the service manager's socket",
            std::time::Duration::from_secs(5),
            || socket.exists(),
        );
        for command in commands {
            let wrapper = env.path("runtime-bin").join(command);
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec '{python}' '{}' call '{}' \"$@\"\n",
                    script.display(),
                    socket.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            child,
            socket,
            _dir: dir,
            unit: if cfg!(target_os = "macos") {
                env.service_name("ai.instrukt.runner.plist")
                    .trim_end_matches(".plist")
                    .to_owned()
            } else {
                env.service_name(unit)
            },
            agents: std::path::PathBuf::from(env.injected("INSTRUKT_LAUNCH_AGENTS_DIR").unwrap()),
        }
    }
    fn request(&self, args: &[&str]) -> serde_json::Value {
        use std::io::{BufRead, Write};
        let mut socket = std::os::unix::net::UnixStream::connect(&self.socket).unwrap();
        serde_json::to_writer(&mut socket, args).unwrap();
        socket.write_all(b"\n").unwrap();
        let mut line = String::new();
        std::io::BufReader::new(socket)
            .read_line(&mut line)
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    /// The service's live process id, if it has one.
    fn pid(&self) -> Option<u64> {
        self.pid_of(self.unit.as_str())
    }
    /// Any registered unit's live process id, if it has one.
    fn pid_of(&self, unit: &str) -> Option<u64> {
        self.request(&["inspect", unit])["pid"].as_u64()
    }
    /// What the home held each time the manager started the service's
    /// process: its state database's and global layer's schema versions.
    fn launches(&self) -> Vec<serde_json::Value> {
        self.request(&["inspect", self.unit.as_str()])["launches"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    /// How many times the manager has started the service's process.
    fn starts(&self) -> u64 {
        self.request(&["inspect", self.unit.as_str()])["starts"]
            .as_u64()
            .unwrap()
    }
    /// The service's process dies; the manager's own policy restarts it.
    fn kill(&self) {
        assert_eq!(self.request(&["kill-process", &self.unit])["ok"], true);
        if cfg!(target_os = "macos") {
            crate::fixtures::conversing::wait("launchd to reap the killed runner", || {
                self.pid().is_none()
            });
        }
    }
    fn wait_for_failed_starts(&self, starts: u64) {
        if cfg!(target_os = "macos") {
            let step = || {
                assert_eq!(
                    self.request(&["step-restart", &self.unit])["ok"],
                    true,
                    "no pending KeepAlive restart with invalid configuration"
                );
            };
            step();
            crate::fixtures::conversing::wait("the first failed runner to exit", || {
                self.pid().is_none()
            });
            step();
        }
        // Starts count before exec. Keep the invalid file until launchd reaps both.
        crate::fixtures::conversing::wait("two failed starts", || {
            self.starts() >= starts + 2 && (!cfg!(target_os = "macos") || self.pid().is_none())
        });
    }
    fn resume_restarts(&self) {
        if cfg!(target_os = "macos") {
            assert_eq!(
                self.request(&["step-and-resume", &self.unit])["ok"],
                true,
                "no pending KeepAlive restart to resume"
            );
        }
    }
    /// The service stays registered with no process.
    fn hold(&self) {
        self.hold_unit(self.unit.as_str());
    }
    /// Any registered unit stays loaded with no process.
    fn hold_unit(&self, unit: &str) {
        let operation = if cfg!(target_os = "macos") {
            "hold"
        } else {
            "stop"
        };
        self.request(&[operation, unit]);
    }
    /// The service is started.
    fn start(&self) {
        let operation = if cfg!(target_os = "macos") {
            "kickstart"
        } else {
            "start"
        };
        self.request(&[operation, self.unit.as_str()]);
    }
    /// The computer restarts: every process ends and the manager starts
    /// what is registered to start.
    fn reboot(&self) {
        if cfg!(target_os = "macos") {
            self.request(&["reboot", self.agents.to_str().unwrap()]);
        } else {
            self.request(&["reboot"]);
        }
    }
    /// Whether the manager still has the service registered.
    fn registered(&self) -> bool {
        self.registered_unit(self.unit.as_str())
    }
    /// Whether the manager still has `unit` registered.
    fn registered_unit(&self, unit: &str) -> bool {
        if cfg!(target_os = "macos") {
            self.request(&["list", unit])["ok"] == true
        } else {
            self.request(&["inspect", unit])["enabled"] == true
        }
    }
    /// The user's linger state, on Linux.
    fn linger(&self, on: bool) {
        self.request(&["linger", if on { "yes" } else { "no" }]);
    }
}
impl Drop for ServiceManager {
    fn drop(&mut self) {
        use std::io::Write;
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&self.socket) {
            let _ = stream.write_all(b"[\"shutdown\"]\n");
        } else {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI17
#[test]
fn an_upgrade_backs_the_home_up_then_migrates_it_and_only_then_restarts_the_runner() {
    use crate::fixtures::conversing::wait;
    use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
    use instrukt_core::state_db::rusqlite::Connection;
    let mut c = isolated_company("");
    let manager = ServiceManager::new(&mut c.env);
    #[cfg(target_os = "macos")]
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    if cfg!(target_os = "linux") {
        manager.linger(true);
    }
    let home = c.env.home().to_path_buf();
    c.env.run(&home, ["install"]).success();
    wait("the service's connector connection", || {
        c.slack.connections() == 1
    });

    // An earlier release left the home behind: its registered service is
    // stopped, and its stores and machine configuration are that release's.
    manager.hold();
    let state = c.env.instrukt_home().join("state");
    for base in [
        "instrukt",
        "history",
        "history-requests",
        "thread-retention",
    ] {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(state.join(format!("{base}.db{suffix}")));
        }
    }
    let seed = |name: &str, sql: &str| {
        let path = state.join(name);
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        path
    };
    let db_file = seed(
        "instrukt.db",
        &format!(
            "{}\n\
             INSERT INTO runtime_inputs (runtime, session, input_id, intent, content, state, kind, arrived_at, group_id, selected_content, waiting, accepted_at, evidence_source, evidence_at, entered_run, watch_run)\n\
             VALUES ('t3', 'mi17-mixed', 'in-mi17-ask', 'asap', 'legacy ask', 'entered', 'review_ask', '2026-12-01T09:00:00Z', 'in-mi17-ask', 'mixed batch body', 0, '2026-12-01T09:00:05Z', 't3 adapter acceptance', '2026-12-01T09:00:05Z', 'run-mi17', 0),\n\
                    ('t3', 'mi17-mixed', 'in-mi17-event', 'asap', 'surviving event', 'entered', 'event', '2026-12-01T09:00:01Z', 'in-mi17-ask', NULL, 0, NULL, NULL, NULL, NULL, 0);\n\
             PRAGMA user_version = 45;",
            include_str!("../../../instrukt-core/src/state_db/schema-v45.sql")
        ),
    );
    let history_file = seed(
        "history.db",
        include_str!("../fixtures/history-before-dialogue-selection.sql"),
    );
    let seeded_receipt = "00000000000000000000000000000001";
    let requests_file = seed(
        "history-requests.db",
        &format!(
            "CREATE TABLE requests(receipt TEXT PRIMARY KEY,source TEXT NOT NULL UNIQUE);INSERT INTO requests VALUES('{seeded_receipt}','t3:former-source');PRAGMA user_version=1;"
        ),
    );
    let requests_lock = state.join("history-requests.lock");
    std::fs::write(&requests_lock, b"").unwrap();
    let retention_file = seed(
        "thread-retention.db",
        "CREATE TABLE last_pass(id INTEGER PRIMARY KEY CHECK(id=1),report TEXT NOT NULL);PRAGMA user_version=1;",
    );
    let legacy_review_db = seed(
        "review.db",
        "PRAGMA user_version = 2;
         CREATE TABLE settlements (id INTEGER PRIMARY KEY, project TEXT NOT NULL, head TEXT NOT NULL, standing TEXT NOT NULL, cause TEXT, changed_at TEXT NOT NULL);
         CREATE TABLE versions (settlement INTEGER NOT NULL, number INTEGER NOT NULL, verdict TEXT NOT NULL, name TEXT NOT NULL, report TEXT NOT NULL, reviewer TEXT NOT NULL, entered_by TEXT, base TEXT NOT NULL, base_on_canonical INTEGER NOT NULL, request INTEGER, unattributed TEXT NOT NULL, moment TEXT NOT NULL, recorded_at TEXT NOT NULL, recorded_on TEXT NOT NULL, PRIMARY KEY (settlement, number));
         CREATE TABLE exemptions (project TEXT NOT NULL, commit_id TEXT NOT NULL, basis TEXT NOT NULL, declared_by TEXT, names_session INTEGER NOT NULL, recorded_at TEXT NOT NULL, recorded_on TEXT NOT NULL, PRIMARY KEY (project, commit_id));
         CREATE TABLE imported_approvals (project TEXT NOT NULL, candidate TEXT NOT NULL, canonical TEXT NOT NULL, coverage TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL, imported_at TEXT NOT NULL, PRIMARY KEY (project, candidate));
         INSERT INTO settlements VALUES (7, 'demo', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'stands', NULL, '2026-12-01T10:00:00Z');
         INSERT INTO versions VALUES (7, 1, 'approve', 'sha256:mi17', '# OK', 't3:rev-1', NULL, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 1, NULL, '[]', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z', 'm1');
         INSERT INTO exemptions VALUES ('demo', 'cccccccccccccccccccccccccccccccccccccccc', 'typo fix', 't3:auth-1', 1, '2026-12-01T10:00:00Z', 'm1');
         INSERT INTO imported_approvals VALUES ('demo', 'dddddddddddddddddddddddddddddddddddddddd', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '[]', 'sha256:d1', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z');",
    );
    let legacy_pub_db = seed(
        "review-publication.db",
        "PRAGMA user_version = 1;
         CREATE TABLE derived (project TEXT NOT NULL, candidate TEXT NOT NULL, canonical TEXT NOT NULL, coverage TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL, recorded_at TEXT NOT NULL, withdrawn_at TEXT, uncovered TEXT, imported INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (project, candidate));
         INSERT INTO derived VALUES ('demo', 'dddddddddddddddddddddddddddddddddddddddd', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '[]', 'sha256:d1', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z', NULL, NULL, 1);",
    );
    let legacy_obs_db = seed(
        "review-observation.db",
        "CREATE TABLE pages(project TEXT, page INTEGER);PRAGMA user_version=1;",
    );
    let legacy_req_db = seed(
        "requested-review.db",
        "CREATE TABLE asks(id INTEGER PRIMARY KEY);PRAGMA user_version=1;",
    );
    for lock in [
        "review.lock",
        "review-publication.lock",
        "review-observation.lock",
        "requested-review.lock",
    ] {
        std::fs::write(state.join(lock), b"").unwrap();
    }
    // Legacy retired company-replies outbox files from an earlier release.
    let retired_regular = [
        state.join("company-replies.db"),
        state.join("company-replies.db-wal"),
        state.join("company-replies.db-shm"),
        state.join("company-replies.lock"),
    ];
    for file in &retired_regular {
        std::fs::write(file, b"legacy-outbox").unwrap();
    }
    let retention_lock = state.join("thread-retention.lock");
    std::fs::write(&retention_lock, b"").unwrap();
    let acme_dot = c.env.instrukt_home().join("companies/acme/.instrukt");
    std::fs::create_dir_all(&acme_dot).unwrap();
    let proposals_file = acme_dot.join("knowledge-proposals.db");
    let proposals_lock = acme_dot.join("knowledge-proposals.lock");
    let admin_sha = "a".repeat(40);
    let unest_sha = "b".repeat(40);
    Connection::open(&proposals_file)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE proposals (\
             company TEXT NOT NULL, commit_sha TEXT NOT NULL, branch TEXT, connector TEXT, \
             conversation TEXT, session TEXT NOT NULL, speaker_identity TEXT, speaker_name TEXT, \
             is_direct INTEGER, recorded_at TEXT NOT NULL, \
             admitted INTEGER NOT NULL CHECK (admitted IN (0, 1)), cause TEXT, \
             CHECK ((admitted = 1 AND cause IS NULL) OR (admitted = 0 AND cause IS NOT NULL)), \
             PRIMARY KEY (company, commit_sha));\
             INSERT INTO proposals VALUES ('acme','{admin_sha}','knowledge/pricing','slack','D1','t3:s1','U1','Ada',1,'2026-12-01T00:00:00Z',1,NULL);\
             INSERT INTO proposals VALUES ('acme','{unest_sha}','knowledge/draft',NULL,NULL,'t3:s2',NULL,NULL,NULL,'2026-12-01T00:01:00Z',0,'runtime timeout');\
             PRAGMA user_version = 1;"
        ))
        .unwrap();
    std::fs::write(&proposals_lock, b"").unwrap();
    let global = c.env.instrukt_home().join("instrukt.yaml");
    let nats_decl = c.nats.as_ref().unwrap().declaration(&c.env, None);
    let llm_decl = if cfg!(target_os = "macos") {
        let existing: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
        let mut wrapper = serde_yaml_ng::Mapping::new();
        wrapper.insert("llm".into(), existing["llm"].clone());
        serde_yaml_ng::to_string(&serde_yaml_ng::Value::Mapping(wrapper)).unwrap()
    } else {
        String::new()
    };
    let older_global = format!(
        "schema_version: 9\nrunner:\n  runtime: t3\n  archive_finished_after: 14d\nmodules: {{history: true}}\n{nats_decl}{llm_decl}"
    );
    std::fs::write(&global, &older_global).unwrap();
    let agents = c.env.instrukt_home().join("agents.yaml");
    let previous = "schema_version: 4\nroles: {planner: {tier: light}}\n";
    std::fs::write(&agents, previous).unwrap();
    let deployment = r#"{"schema_version":1,"digest":"earlier"}"#;
    std::fs::write(state.join("agents-deployment.json"), deployment).unwrap();
    let state_version = |path: &std::path::Path| -> u32 {
        Connection::open(path)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    };
    let backups = c.env.instrukt_home().join("backups");
    let shown = |text: &[u8]| {
        String::from_utf8_lossy(text)
            .replace(global.to_str().unwrap(), "[GLOBAL]")
            .replace(db_file.to_str().unwrap(), "[DB]")
            .replace(history_file.to_str().unwrap(), "[HISTORY]")
            .replace(requests_file.to_str().unwrap(), "[REQUESTS]")
            .replace(retention_file.to_str().unwrap(), "[RETENTION]")
            .replace(proposals_file.to_str().unwrap(), "[PROPOSALS]")
            .replace(backups.to_str().unwrap(), "[BACKUPS]")
            .replace(c.env.instrukt_home().to_str().unwrap(), "[HOME]")
    };

    // Checking reports every pending migration and retired/legacy store and
    // changes nothing on disk.
    let check = c.env.run(&home, ["install", "--check", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
    insta::assert_snapshot!(shown(serde_json::to_string_pretty(&report["findings"]).unwrap().as_bytes()), @r#"
[
  "configuration [GLOBAL]: schema_version 9 is older than this build's 18; run `instrukt install` to back it up and migrate it",
  "configuration [HOME]/agents.yaml: schema_version 4 is older than this build's 5; run `instrukt install` to back it up and migrate it",
  "the state database ([DB]): schema version 45 is older than this build's 65; run `instrukt install` to back it up and migrate it",
  "the history store ([HISTORY]): schema version 2 is older than this build's 5; run `instrukt install` to back it up and migrate it",
  "the legacy review evidence store ([HOME]/state/review.db): retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
  "the legacy review publication store ([HOME]/state/review-publication.db): retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
  "the legacy pull-request observation store ([HOME]/state/review-observation.db): retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
  "the legacy requested-review store ([HOME]/state/requested-review.db): retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
  "legacy review artifact ([HOME]/state/review.lock): retired review file awaiting cleanup; run `instrukt install` to remove it",
  "legacy review artifact ([HOME]/state/review-publication.lock): retired review file awaiting cleanup; run `instrukt install` to remove it",
  "legacy review artifact ([HOME]/state/review-observation.lock): retired review file awaiting cleanup; run `instrukt install` to remove it",
  "legacy review artifact ([HOME]/state/requested-review.lock): retired review file awaiting cleanup; run `instrukt install` to remove it",
  "the history extraction-request store ([REQUESTS]): retired satellite store left behind by an earlier release; run `instrukt install` to back it up and remove it",
  "the thread-retention store ([RETENTION]): retired satellite store left behind by an earlier release; run `instrukt install` to back it up and remove it",
  "company acme knowledge-proposal store ([PROPOSALS]): legacy SQLite store must be migrated to per-commit JSON files; run `instrukt install` to back it up and migrate it",
  "runner service: no live service process; run instrukt install"
]
"#);
    for legacy in [
        &legacy_review_db,
        &legacy_pub_db,
        &legacy_obs_db,
        &legacy_req_db,
    ] {
        assert!(
            legacy.is_file(),
            "--check must leave {} untouched",
            legacy.display()
        );
    }
    let versions =
        |paths: &[&std::path::Path]| paths.iter().map(|p| state_version(p)).collect::<Vec<_>>();
    assert_eq!(std::fs::read_to_string(&global).unwrap(), older_global);
    assert_eq!(
        versions(&[
            &db_file,
            &history_file,
            &requests_file,
            &retention_file,
            &proposals_file
        ]),
        vec![45, 2, 1, 1, 1]
    );
    assert!(!backups.exists());
    for file in &retired_regular {
        assert!(
            file.exists(),
            "install --check must not delete retired file {}",
            file.display()
        );
    }

    // Before `instrukt install`, history commands refuse directing to
    // `instrukt install` without writing sidecars.
    insta::allow_duplicates! {
        for args in [
            vec!["history", "search", "Humangoldtoken"],
            vec!["history", "show", "t3:former-source", "coached-alias"],
            vec!["history", "extract"],
        ] {
            let refused = c.env.run(&home, args).failure();
            insta::assert_snapshot!(shown(&refused.get_output().stderr), @"instrukt: [HOME]/agents.yaml has schema_version 4, older than the current 5; migrate it with `instrukt install`");
        }
    }
    assert!(
        [
            "history.db-wal",
            "history.db-shm",
            "history-requests.db-wal",
            "history-requests.db-shm"
        ]
        .iter()
        .all(|s| !state.join(s).exists())
    );

    // A backup that cannot be written migrates nothing.
    std::fs::write(&backups, b"occupied").unwrap();
    let refused = c
        .env
        .run(&home, ["install", "--module", "conversations"])
        .failure();
    insta::assert_snapshot!(shown(&refused.get_output().stderr), @"instrukt: live-home upgrade failed: refusing pre-migration backup at [BACKUPS]: path exists and is not a directory");
    assert_eq!(std::fs::read_to_string(&global).unwrap(), older_global);
    assert_eq!(
        versions(&[
            &db_file,
            &history_file,
            &requests_file,
            &retention_file,
            &proposals_file
        ]),
        vec![45, 2, 1, 1, 1]
    );
    std::fs::remove_file(&backups).unwrap();

    // Seed superseded private recovery copies (plain + numbered UTC), an
    // invalid-timestamp lookalike, and unrelated operator files under backups/.
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700)).unwrap();
    let older_plain = backups.join("pre-migrate-20250101T000000Z");
    let older_numbered = backups.join("pre-migrate-20250101T000000Z-2");
    let lookalike = backups.join("pre-migrate-20250230T000000Z");
    for (dir, body) in [
        (&older_plain, "schema_version: 9\n"),
        (&older_numbered, "schema_version: 9\n"),
        (&lookalike, "keep-lookalike\n"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cfg = dir.join("instrukt.yaml");
        std::fs::write(&cfg, body).unwrap();
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let older_state = older_numbered.join("state");
    std::fs::create_dir_all(&older_state).unwrap();
    std::fs::set_permissions(&older_state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let older_db = older_state.join("instrukt.db");
    Connection::open(&older_db)
        .unwrap()
        .execute_batch("CREATE TABLE marker(id INT); PRAGMA journal_mode=DELETE;")
        .unwrap();
    std::fs::set_permissions(&older_db, std::fs::Permissions::from_mode(0o600)).unwrap();
    let operator_file = backups.join("operator-notes.txt");
    std::fs::write(&operator_file, b"keep-operator-bytes\n").unwrap();

    assert_eq!(std::fs::read_to_string(&agents).unwrap(), previous);
    // Installing one module backs the home up as found, migrates every pending
    // store and legacy proposal DB, removes retired satellite files, migrates
    // global config (surfacing retention_notice), retires superseded snapshots,
    // and only then starts the runner service onto it.
    let before = manager.launches().len();
    let installed = c
        .env
        .run(&home, ["install", "--module", "conversations", "--json"])
        .success();
    let install_report: serde_json::Value =
        serde_json::from_slice(&installed.get_output().stdout).unwrap();
    let filter_shown = |val: &serde_json::Value, needle: &str| -> Vec<String> {
        val.as_array()
            .unwrap()
            .iter()
            .map(|n| shown(n.as_str().unwrap().as_bytes()))
            .filter(|n| n.contains(needle))
            .collect()
    };
    insta::assert_json_snapshot!(filter_shown(&install_report["notices"], "[GLOBAL]"), @r#"
    [
      "migrated [GLOBAL] from schema_version 9 to 18; archive preference retired; destructive retention remains off; explicitly configure runner.purge_finished_after with a positive duration only when capture and extraction are available"
    ]
    "#);
    insta::assert_json_snapshot!(filter_shown(&install_report["notices"], "[DB]"), @r#"
    [
      "migrated the state database ([DB]) from schema version 45 to 65",
      "consolidated legacy review stores into [DB] (1 settlements, 1 exemptions, 1 derived approvals) and removed retired files"
    ]
    "#);
    assert!(!older_plain.exists(), "superseded snapshot must be retired");
    assert!(
        !older_numbered.exists(),
        "superseded numbered snapshot must be retired"
    );
    assert_eq!(
        std::fs::read(lookalike.join("instrukt.yaml")).unwrap(),
        b"keep-lookalike\n"
    );
    assert_eq!(
        std::fs::read(&operator_file).unwrap(),
        b"keep-operator-bytes\n"
    );
    let taken: Vec<_> = std::fs::read_dir(&backups)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(
        taken.len(),
        3,
        "expected new backup + lookalike + operator file, got {taken:?}"
    );
    let new_backups: Vec<_> = taken
        .iter()
        .filter(|path| *path != &lookalike && *path != &operator_file)
        .collect();
    assert_eq!(new_backups.len(), 1);
    let backup = new_backups[0];
    assert_eq!(
        std::fs::read_to_string(backup.join("agents.yaml")).unwrap(),
        previous
    );
    assert_eq!(
        std::fs::read_to_string(backup.join("state/agents-deployment.json")).unwrap(),
        deployment
    );
    assert_ne!(std::fs::read_to_string(&agents).unwrap(), previous);
    assert_eq!(
        std::fs::read_to_string(backup.join("instrukt.yaml")).unwrap(),
        older_global
    );
    let saved_dbs = [
        backup.join("state/instrukt.db"),
        backup.join("state/history.db"),
        backup.join("state/history-requests.db"),
        backup.join("state/thread-retention.db"),
        backup.join("companies/acme/.instrukt/knowledge-proposals.db"),
        backup.join("state/review.db"),
        backup.join("state/review-publication.db"),
        backup.join("state/review-observation.db"),
        backup.join("state/requested-review.db"),
    ];
    for file in &saved_dbs {
        instrukt_core::state_db::quick_check(file).unwrap();
    }
    assert_eq!(
        versions(&[
            &saved_dbs[0],
            &saved_dbs[1],
            &saved_dbs[2],
            &saved_dbs[3],
            &saved_dbs[4]
        ]),
        vec![45, 2, 1, 1, 1]
    );
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(backup), 0o700);
    for file in std::iter::once(backup.join("instrukt.yaml")).chain(saved_dbs.iter().cloned()) {
        assert_eq!(mode(&file), 0o600);
    }
    for retired in [
        "review.db",
        "review-publication.db",
        "review-observation.db",
        "requested-review.db",
        "review.lock",
        "review-publication.lock",
        "review-observation.lock",
        "requested-review.lock",
    ] {
        assert!(
            !state.join(retired).exists(),
            "retired review file {retired} must be unlinked after consolidation"
        );
    }
    {
        #[derive(Debug, PartialEq, Eq)]
        struct MigratedVerdict {
            project: String,
            commit_id: String,
            standing: String,
            number: i64,
            verdict: String,
            name: String,
            report: String,
            reviewer: String,
            base: String,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct MigratedExemption {
            project: String,
            commit_id: String,
            basis: String,
            declared_by: Option<String>,
            names_session: i64,
            recorded_at: String,
            recorded_on: String,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct MigratedDerived {
            project: String,
            candidate: String,
            canonical: String,
            coverage: String,
            name: String,
            moment: String,
            recorded_at: String,
            withdrawn_at: Option<String>,
            uncovered: Option<String>,
            imported: i64,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct LeaderEvidence {
            selected_content: Option<String>,
            accepted_at: Option<String>,
            evidence_source: Option<String>,
            evidence_at: Option<String>,
            entered_run: Option<String>,
        }

        let migrated_db = Connection::open(&db_file).unwrap();
        let backup_state_db = Connection::open(backup.join("state/instrukt.db")).unwrap();
        let backup_review_db = Connection::open(backup.join("state/review.db")).unwrap();
        let backup_pub_db = Connection::open(backup.join("state/review-publication.db")).unwrap();

        let read_verdict = |conn: &Connection, sql: &str| -> MigratedVerdict {
            conn.query_row(sql, [], |r| {
                Ok(MigratedVerdict {
                    project: r.get(0)?,
                    commit_id: r.get(1)?,
                    standing: r.get(2)?,
                    number: r.get(3)?,
                    verdict: r.get(4)?,
                    name: r.get(5)?,
                    report: r.get(6)?,
                    reviewer: r.get(7)?,
                    base: r.get(8)?,
                })
            })
            .unwrap()
        };
        let pre_verdict = read_verdict(
            &backup_review_db,
            "SELECT s.project, s.head, s.standing, v.number, v.verdict, v.name, v.report, v.reviewer, v.base
             FROM versions v JOIN settlements s ON s.id = v.settlement",
        );
        let post_verdict = read_verdict(
            &migrated_db,
            "SELECT s.project, s.commit_id, s.standing, v.number, v.verdict, v.name, v.report, v.reviewer, v.base
             FROM review_versions v JOIN review_settlements s ON s.id = v.settlement_id",
        );
        assert_eq!(post_verdict, pre_verdict);
        assert_eq!(
            post_verdict.verdict,
            instrukt_todos::work::review::Verdict::Approve.as_str()
        );

        let read_exemption = |conn: &Connection, table: &str| -> MigratedExemption {
            conn.query_row(
                &format!(
                    "SELECT project, commit_id, basis, declared_by, names_session, recorded_at, recorded_on FROM {table}"
                ),
                [],
                |r| {
                    Ok(MigratedExemption {
                        project: r.get(0)?,
                        commit_id: r.get(1)?,
                        basis: r.get(2)?,
                        declared_by: r.get(3)?,
                        names_session: r.get(4)?,
                        recorded_at: r.get(5)?,
                        recorded_on: r.get(6)?,
                    })
                },
            )
            .unwrap()
        };
        assert_eq!(
            read_exemption(&migrated_db, "review_exemptions"),
            read_exemption(&backup_review_db, "exemptions")
        );

        let read_derived = |conn: &Connection, table: &str| -> MigratedDerived {
            conn.query_row(
                &format!(
                    "SELECT project, candidate, canonical, coverage, name, moment, recorded_at, withdrawn_at, uncovered, imported FROM {table}"
                ),
                [],
                |r| {
                    Ok(MigratedDerived {
                        project: r.get(0)?,
                        candidate: r.get(1)?,
                        canonical: r.get(2)?,
                        coverage: r.get(3)?,
                        name: r.get(4)?,
                        moment: r.get(5)?,
                        recorded_at: r.get(6)?,
                        withdrawn_at: r.get(7)?,
                        uncovered: r.get(8)?,
                        imported: r.get(9)?,
                    })
                },
            )
            .unwrap()
        };
        assert_eq!(
            read_derived(&migrated_db, "review_derived_approvals"),
            read_derived(&backup_pub_db, "derived")
        );

        let retired_inputs: u64 = migrated_db
            .query_row(
                "SELECT count(*) FROM runtime_inputs WHERE kind IN ('review_ask', 'verdict')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retired_inputs, 0);

        let pre_leader: LeaderEvidence = backup_state_db
            .query_row(
                "SELECT selected_content, accepted_at, evidence_source, evidence_at, entered_run
                 FROM runtime_inputs
                 WHERE runtime = 't3' AND session = 'mi17-mixed' AND kind = 'review_ask' AND group_id = input_id",
                [],
                |r| {
                    Ok(LeaderEvidence {
                        selected_content: r.get(0)?,
                        accepted_at: r.get(1)?,
                        evidence_source: r.get(2)?,
                        evidence_at: r.get(3)?,
                        entered_run: r.get(4)?,
                    })
                },
            )
            .unwrap();
        let survivor_id: String = backup_state_db
            .query_row(
                "SELECT input_id FROM runtime_inputs
                 WHERE runtime = 't3' AND session = 'mi17-mixed' AND kind = 'event'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (post_group_id, post_evidence): (Option<String>, LeaderEvidence) = migrated_db
            .query_row(
                "SELECT group_id, selected_content, accepted_at, evidence_source, evidence_at, entered_run
                 FROM runtime_inputs
                 WHERE runtime = 't3' AND session = 'mi17-mixed' AND input_id = ?1",
                [&survivor_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        LeaderEvidence {
                            selected_content: r.get(1)?,
                            accepted_at: r.get(2)?,
                            evidence_source: r.get(3)?,
                            evidence_at: r.get(4)?,
                            entered_run: r.get(5)?,
                        },
                    ))
                },
            )
            .unwrap();
        assert_eq!(post_group_id.as_deref(), Some(survivor_id.as_str()));
        assert_eq!(post_evidence, pre_leader);
    }
    let current = instrukt_core::state_db::schema_version();
    assert_eq!(versions(&[&db_file, &history_file]), vec![current, 5]);
    // Retired satellite DBs and locks are removed after backup and migration.
    for retired in [
        &requests_file,
        &requests_lock,
        &retention_file,
        &retention_lock,
        &proposals_file,
        &proposals_lock,
    ] {
        assert!(
            !retired.exists(),
            "expected retired {} removed",
            retired.display()
        );
    }
    // Every pending company proposal row migrated losslessly into 0600 JSON files.
    let proposals_dir = acme_dot.join("proposals");
    assert_eq!(mode(&proposals_dir), 0o700);
    let admin_json_path = proposals_dir.join(format!("{admin_sha}.json"));
    let unest_json_path = proposals_dir.join(format!("{unest_sha}.json"));
    assert_eq!(mode(&admin_json_path), 0o600);
    assert_eq!(mode(&unest_json_path), 0o600);
    #[derive(serde::Deserialize)]
    struct MigratedProposal {
        company: instrukt_core::ids::ProjectSlug,
        commit_sha: instrukt_core::ids::CommitSha,
        asked: MigratedAsked,
    }
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum MigratedAsked {
        Administrator { name: String, is_direct: bool },
        Unestablished { cause: String },
    }
    let admin_entry: MigratedProposal =
        serde_json::from_slice(&std::fs::read(&admin_json_path).unwrap()).unwrap();
    let unest_entry: MigratedProposal =
        serde_json::from_slice(&std::fs::read(&unest_json_path).unwrap()).unwrap();
    assert_eq!(admin_entry.company, unest_entry.company);
    assert_eq!(
        admin_entry.commit_sha,
        instrukt_core::ids::CommitSha::parse(&admin_sha).unwrap()
    );
    assert!(matches!(
        admin_entry.asked,
        MigratedAsked::Administrator {
            ref name,
            is_direct: true
        } if !name.is_empty()
    ));
    assert_eq!(
        unest_entry.commit_sha,
        instrukt_core::ids::CommitSha::parse(&unest_sha).unwrap()
    );
    assert!(matches!(
        unest_entry.asked,
        MigratedAsked::Unestablished { ref cause } if !cause.is_empty()
    ));
    let migrated_global: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
    assert_eq!(
        migrated_global["schema_version"].as_u64(),
        Some(GLOBAL_SCHEMA_VERSION)
    );
    assert!(
        migrated_global["runner"]
            .get("archive_finished_after")
            .is_none()
    );
    assert_eq!(
        migrated_global["runner"]["purge_finished_after"].as_str(),
        Some("off")
    );
    wait("the restarted service's connection", || {
        c.slack.connections() == 2
    });
    // Every start since the install began found the home migrated.
    let launched = manager.launches()[before..].to_vec();
    let migrated = serde_json::json!({"state": current, "global_layer": GLOBAL_SCHEMA_VERSION});
    assert!(!launched.is_empty());
    assert_eq!(launched, vec![migrated; launched.len()]);
    for file in &retired_regular {
        assert!(
            !file.exists(),
            "install must remove retired regular file {}",
            file.display()
        );
    }
    assert!(db_file.exists());
    // Converge remaining full-scope resources (NATS for runner.runtime) so the
    // home is completely current before testing retired file cleanup.
    c.env.run(&home, ["install"]).success();

    // On an already-current home, legacy company-replies files leave status
    // commands and `install --check` clean, while `install` removes regular
    // retired files and refuses to unlink symlinks.
    let outside_target = c.env.path("retired-symlink-target.txt");
    std::fs::write(&outside_target, b"keep-target").unwrap();
    let legacy_db = state.join("company-replies.db");
    let legacy_lock = state.join("company-replies.lock");
    let legacy_symlink = state.join("company-replies.db-journal");
    std::fs::write(&legacy_db, b"legacy-outbox").unwrap();
    std::fs::write(&legacy_lock, b"").unwrap();
    std::os::unix::fs::symlink(&outside_target, &legacy_symlink).unwrap();

    c.env.run(&home, ["status"]).success();
    c.env.run(&home, ["events", "status"]).success();
    c.env.run(&home, ["install", "--check"]).success();
    assert!(legacy_db.exists());
    assert!(legacy_lock.exists());
    assert!(std::fs::symlink_metadata(&legacy_symlink).is_ok());

    // A history-only install restarts the registered runner only after a
    // migration. Removing retired company files alone must leave it running.
    assert!(manager.registered());
    let pid = manager.pid().unwrap();
    c.env
        .run(&home, ["install", "--module", "history"])
        .success();
    assert_eq!(manager.pid(), Some(pid));
    assert!(!legacy_db.exists());
    assert!(!legacy_lock.exists());
    assert!(db_file.exists());
    assert!(
        std::fs::symlink_metadata(&legacy_symlink)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&outside_target).unwrap(), b"keep-target");
    std::fs::remove_file(&legacy_symlink).unwrap();
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI13
#[test]
fn an_owned_service_keeps_the_runner_running_for_a_companys_conversations() {
    use crate::fixtures::conversing::{Company, Running, wait};
    let mut c = isolated_company("");
    // The installed executable sits where an upgrade replaces it.
    let installed = c.env.path("installed/instrukt");
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_instrukt"), &installed).unwrap();
    let manager = ServiceManager::new(&mut c.env);
    #[cfg(target_os = "macos")]
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let instrukt = |c: &Company, args: &[&str]| {
        let mut guard = if args.first() == Some(&"install") {
            common::stt_timings::time_install(args)
        } else {
            None
        };
        let output = c
            .env
            .command(&installed, c.env.home())
            .args(args)
            .output()
            .unwrap();
        if let Some(guard) = guard.as_mut() {
            guard.set_status(output.status);
        }
        output
    };
    let status = |c: &Company| -> instrukt_runner::installation::ServiceStatus {
        let output = instrukt(c, &["events", "status", "--json"]);
        assert!(output.status.success());
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        serde_json::from_value(status["runner_service"].clone()).unwrap()
    };
    let state = |c: &Company| status(c).state;
    use instrukt_runner::installation::ServiceState;
    // Demanded and not installed: inspection reports it unmet.
    assert!(!instrukt(&c, &["install", "--check"]).status.success());
    assert_eq!(state(&c), ServiceState::Unmet);
    // Installing starts the runner as a service: it connects the company's
    // connector without anyone starting it, converges INSTRUKT_CONVERSATIONS
    // and its durable consumer, and cleans up any regular retired
    // `state/connector-read-back.sqlite` file.
    let legacy_rb = c
        .env
        .instrukt_home()
        .join("state/connector-read-back.sqlite");
    std::fs::create_dir_all(legacy_rb.parent().unwrap()).unwrap();
    std::fs::write(&legacy_rb, b"retired read-back").unwrap();
    let first = instrukt(&c, &["install", "--json"]);
    wait("the service's connector connection", || {
        c.slack.connections() == 1
    });
    assert!(
        !legacy_rb.exists(),
        "install must remove retired regular state/connector-read-back.sqlite"
    );
    let machine_id = std::fs::read_to_string(c.env.instrukt_home().join("state/machine-id"))
        .unwrap()
        .trim()
        .to_owned();
    assert!(
        c.nats
            .as_ref()
            .unwrap()
            .reader(
                instrukt_runner::transport::CONVERSATIONS_STREAM,
                &format!("company-conversations-{machine_id}")
            )
            .is_some(),
        "install must converge company-conversations durable consumer on INSTRUKT_CONVERSATIONS"
    );
    if cfg!(target_os = "linux") {
        // The user's manager does not start at boot without a login: that
        // prerequisite is reported, and installation leaves it as it is.
        assert!(!first.status.success());
        let report: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
        insta::assert_json_snapshot!(report["findings"], @r#"
[
  "user service manager: the user's systemd manager does not start at boot without a login, so instrukt's owned units wait for one; enable it with `loginctl enable-linger`; it is needed by the runner service, the minute timer"
]
"#);
        assert!(!instrukt(&c, &["install", "--check"]).status.success());
        // Status shows the running service with that cause.
        let service = status(&c);
        assert_eq!(service.state, ServiceState::Running);
        insta::assert_json_snapshot!(service.cause, @r#""the user's systemd manager does not start at boot without a login, so instrukt's owned units wait for one; enable it with `loginctl enable-linger`""#);
        manager.linger(true);
    } else {
        assert!(first.status.success());
    }
    // Installing again restarts the service: a new process, which connects
    // the connector again. Platform docs stay on the fast `reused` path even
    // when the first install patched global config (such as macOS
    // transcription settings).
    let pid = manager.pid();
    let second = instrukt(&c, &["install", "--json"]);
    assert!(second.status.success());
    let second_report: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert!(
        second_report["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "reused"),
        "repeat install must reuse platform docs after first install converged global config, got: {second_report}"
    );
    assert_ne!(manager.pid(), pid);
    wait("the reinstalled service's connection", || {
        c.slack.connections() == 2
    });
    assert!(instrukt(&c, &["install", "--check"]).status.success());
    assert_eq!(state(&c), ServiceState::Running);
    // While the service runs, a run started by hand is refused naming it.
    let refused = instrukt(&c, &["run"]);
    assert!(!refused.status.success());
    insta::assert_snapshot!(
        "second-run-refused-while-the-service-runs",
        String::from_utf8_lossy(&refused.stderr)
    );
    // Its process is killed: the manager starts it again.
    manager.kill();
    manager.resume_restarts();
    wait("the restarted service's connection", || {
        c.slack.connections() == 3
    });
    // Registered but stopped, it is unmet until installation starts it.
    manager.hold();
    assert!(!instrukt(&c, &["install", "--check"]).status.success());
    assert_eq!(state(&c), ServiceState::Unmet);
    assert!(instrukt(&c, &["install"]).status.success());
    wait("the started service's connection", || {
        c.slack.connections() == 4
    });
    // The executable is upgraded in place, its definition unchanged: the
    // service is still loaded and alive, and installation restarts it on the
    // new executable.
    let definition = |c: &Company| {
        status(c)
            .paths
            .iter()
            .map(|path| std::fs::read(path).unwrap())
            .collect::<Vec<_>>()
    };
    let before = definition(&c);
    if cfg!(target_os = "linux") {
        // Disabled while its process keeps running, it is enabled again and
        // restarted.
        manager.request(&["disable", &manager.unit]);
        assert!(manager.pid().is_some());
        assert!(!manager.registered());
    }
    std::fs::remove_file(&installed).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_instrukt"), &installed).unwrap();
    assert!(instrukt(&c, &["install", "--check"]).status.success());
    let pid = manager.pid();
    assert!(instrukt(&c, &["install"]).status.success());
    assert_ne!(manager.pid(), pid);
    wait("the upgraded service's connection", || {
        c.slack.connections() == 5
    });
    assert_eq!(definition(&c), before);
    assert_eq!(state(&c), ServiceState::Running);
    assert!(manager.registered());
    // The runner exits at once while its configuration cannot be read; the
    // manager keeps starting it, and once the configuration is back the
    // service runs again.
    let global = c.env.instrukt_home().join("instrukt.yaml");
    let configuration = std::fs::read(&global).unwrap();
    std::fs::write(&global, "invalid: [").unwrap();
    let starts = manager.starts();
    manager.kill();
    manager.wait_for_failed_starts(starts);
    std::fs::write(&global, &configuration).unwrap();
    manager.resume_restarts();
    wait("the recovered service's connection", || {
        c.slack.connections() == 6
    });
    // The definition changes: installation repairs it and restarts the
    // service with it.
    let path = c.env.injected("PATH").unwrap().to_owned();
    c.env.set_env("PATH", &format!("{path}:/changed-tools"));
    assert!(instrukt(&c, &["install"]).status.success());
    wait("the repaired service's connection", || {
        c.slack.connections() == 7
    });
    assert_ne!(definition(&c), before);
    // A run started by hand holds the runner lock, and a second one started
    // by hand waits for it, saying so.
    manager.hold();
    let by_hand = Running::spawn(
        c.env
            .command(&installed, c.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
    wait("the hand-started run's connection", || {
        c.slack.connections() == 8
    });
    let said = c.env.path("waiting-run.stderr");
    let mut waiting = Running::spawn(
        c.env
            .command(&installed, c.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&said).unwrap()),
    );
    wait("the second run waiting", || {
        std::fs::read_to_string(&said).is_ok_and(|text| !text.is_empty())
    });
    // The service started meanwhile runs and waits too.
    manager.start();
    wait("the waiting service", || state(&c) == ServiceState::Running);
    assert_eq!(c.slack.connections(), 8);
    // The holder dies without letting go while the run waiting by hand is
    // held still: the service takes the lock. Resumed, that run is refused
    // naming the service.
    waiting.signal(rustix::process::Signal::STOP);
    wait("the waiting run held still", || waiting.stopped());
    drop(by_hand);
    wait("the service taking over", || c.slack.connections() == 9);
    waiting.signal(rustix::process::Signal::CONT);
    wait("the waiting run's end", || waiting.exited().is_some());
    assert!(!waiting.exited().unwrap().success());
    insta::assert_snapshot!(
        "a-waiting-run-refused-when-the-service-takes-the-lock",
        std::fs::read_to_string(&said).unwrap()
    );
    // The computer restarts: the manager starts the runner again.
    let pid = manager.pid();
    manager.reboot();
    wait("the service's connection after the restart", || {
        c.slack.connections() == 10
    });
    assert_ne!(manager.pid(), pid);
    // A neighbouring company home that cannot be read leaves the demand
    // unresolved; the readable company's service still runs.
    let broken = c.env.instrukt_home().join("companies/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("company.yaml"), "invalid: [").unwrap();
    assert!(!instrukt(&c, &["install"]).status.success());
    assert_eq!(state(&c), ServiceState::Running);
    // Removing the company's last declared connector ends the known demand,
    // but while that home stays unreadable nothing is withdrawn.
    let document = c.env.instrukt_home().join("companies/acme/company.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&document).unwrap()).unwrap();
    settings.as_mapping_mut().unwrap().remove("connectors");
    std::fs::write(&document, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    assert_eq!(state(&c), ServiceState::Unmet);
    assert!(!instrukt(&c, &["install"]).status.success());
    assert!(manager.registered());
    // Its definition file is gone while the manager keeps it registered:
    // it is still found, reported obsolete and withdrawn.
    for path in status(&c).paths {
        std::fs::remove_file(path).unwrap();
    }
    assert!(manager.registered());
    // Once it can be read, the demand is resolved: the next install
    // withdraws the service.
    std::fs::remove_dir_all(&broken).unwrap();
    assert_eq!(state(&c), ServiceState::Obsolete);
    assert!(instrukt(&c, &["install"]).status.success());
    assert!(!manager.registered());
    assert_eq!(state(&c), ServiceState::NoDemand);
    // A computer with no service manager that keeps a process running: the
    // prerequisite is reported and installation claims no success.
    let bare = isolated_company("");
    let unmet = bare.env.run(bare.env.home(), ["install"]).failure();
    let snapshot_name = if cfg!(target_os = "macos") {
        "runner-service-without-a-service-manager-macos"
    } else {
        "runner-service-without-a-service-manager"
    };
    insta::assert_snapshot!(
        snapshot_name,
        masked(
            &bare.env,
            &String::from_utf8_lossy(&unmet.get_output().stdout)
        )
    );
}

// The platform fixture uses plistlib to decode the installed launchd job.
fn read_plist(env: &TestEnv, path: &std::path::Path) -> serde_json::Value {
    let output = env
        .command(&common::tool_executable("python3"), env.home())
        .args([
            "-c",
            "import json,plistlib,sys;print(json.dumps(plistlib.load(open(sys.argv[1],'rb'))))",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn backup_schedule(env: &TestEnv, paths: &[String]) -> String {
    let executable = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .canonicalize()
        .unwrap();
    let mut fields = Vec::new();
    for path in paths {
        let path = std::path::Path::new(path);
        if cfg!(target_os = "macos") {
            let job = read_plist(env, path);
            fields.push(format!(
                "{} {}",
                job["ProgramArguments"], job["StartCalendarInterval"]
            ));
        } else {
            let unit = std::fs::read_to_string(path).unwrap();
            fields.extend(
                unit.lines()
                    .filter(|line| {
                        matches!(line.split_once('='), Some(("ExecStart" | "OnCalendar", _)))
                    })
                    .map(str::to_owned),
            );
        }
    }
    fields.sort();
    fields
        .join("\n")
        .replace(executable.to_str().unwrap(), "[CLI]")
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI16
#[test]
fn install_converges_updates_withholds_and_withdraws_the_daily_home_backup_timer() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    let global_path = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    let write_backup_cfg = |time: &str, with_secrets: bool| {
        let yaml = [
            format!(
                "schema_version: {}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
            // The backup timer alone: history's periodic maintenance and its
            // messaging stay out of this machine's demand.
            "modules: {history: false}".to_owned(),
            "backup:".to_owned(),
            "  endpoint: https://s3.example.test".to_owned(),
            "  region: auto".to_owned(),
            "  bucket: bkt".to_owned(),
            "  access_key_id: ${BK_KEY}".to_owned(),
            "  secret_access_key: ${BK_SECRET}".to_owned(),
            format!("  age_recipient: {recipient}"),
            format!("  time: '{time}'"),
            String::new(),
        ]
        .join("\n");
        std::fs::write(&global_path, yaml).unwrap();
        let secrets = env.instrukt_home().join("secrets.env");
        if with_secrets {
            std::fs::write(&secrets, "BK_KEY=ak\nBK_SECRET=sk\n").unwrap();
            std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
        } else if secrets.exists() {
            std::fs::remove_file(&secrets).unwrap();
        }
    };

    write_backup_cfg("04:15", true);
    let installed = json(&env, &["install", "--json"]);
    let backup_res = installed["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "backup timer")
        .expect("backup timer resource present");
    assert_eq!(backup_res["disposition"], "installed", "{installed}");
    let paths: Vec<String> = backup_res["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert!(!paths.is_empty());
    let first = backup_schedule(&env, &paths);
    let checked = json(&env, &["install", "--check", "--json"]);
    let checked_res = checked["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "backup timer")
        .unwrap();
    assert_eq!(checked_res["disposition"], "reused", "{checked}");

    write_backup_cfg("05:45", true);
    env.run(env.home(), ["install", "--check"]).failure();
    let repaired = json(&env, &["install", "--json"]);
    let rep_res = repaired["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "backup timer")
        .unwrap();
    assert_eq!(rep_res["disposition"], "repaired", "{repaired}");
    let schedules = format!("{first}\n{}", backup_schedule(&env, &paths));
    if cfg!(target_os = "macos") {
        insta::assert_snapshot!(schedules, @r#"
        ["[CLI]","backup","run"] {"Hour":4,"Minute":15}
        ["[CLI]","backup","run"] {"Hour":5,"Minute":45}
        "#);
    } else {
        insta::assert_snapshot!(schedules, @r#"
        ExecStart="[CLI]" backup run
        OnCalendar=*-*-* 04:15:00
        ExecStart="[CLI]" backup run
        OnCalendar=*-*-* 05:45:00
        "#);
    }

    write_backup_cfg("05:45", false);
    let withheld_out = env.run(env.home(), ["install", "--json"]).failure();
    let withheld: serde_json::Value =
        serde_json::from_slice(&withheld_out.get_output().stdout).unwrap();
    let wh_res = withheld["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "backup timer")
        .unwrap();
    assert_eq!(wh_res["disposition"], "unmet", "{withheld}");
    for p in &paths {
        assert!(
            std::path::Path::new(p).exists(),
            "withheld config must not withdraw existing timer file {p}"
        );
    }

    std::fs::write(
        &global_path,
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.run(env.home(), ["install", "--module", "todos"])
        .success();
    for p in &paths {
        assert!(
            std::path::Path::new(p).exists(),
            "filtered --module install must leave backup timer untouched: {p}"
        );
    }
    let withdrawn = json(&env, &["install", "--json"]);
    let wd_res = withdrawn["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "backup timer")
        .unwrap();
    assert_eq!(wd_res["disposition"], "withdrawn", "{withdrawn}");
    for p in &paths {
        assert!(
            !std::path::Path::new(p).exists(),
            "unfiltered install should have withdrawn {p}"
        );
    }
}

// Smoke/wiring: a module that needs messaging has installation write the
// `nats` entry and register one owned local NATS server; installation
// succeeds once the server its configuration starts answers this computer's
// key under this home's name, and not while another server answers at that
// address; ending the demand withdraws the unit while its store stays, and a
// home restored from backup, which keeps the global layer but not
// `state/nats/`, gets its owned server back.
#[test]
fn demanded_nats_registers_an_owned_server_and_withdrawal_keeps_its_store() {
    let mut env = TestEnv::new();
    manager(&mut env);
    let history_project = format!(
        "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: history\nmodules: {{todos: false}}\n"
    );
    let repo = project(&env, "history", "{todos: false}");
    repo.write("instrukt.yaml", &history_project);
    repo.commit("configure fixture");
    let global = env.instrukt_home().join("instrukt.yaml");
    // Global leaves `modules.history` on (default `true`) with no `runner.runtime`.
    std::fs::write(
        &global,
        format!(
            "schema_version: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    // The fake service manager starts nothing: the server does not answer.
    env.run(env.home(), ["install"]).failure();
    let settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
    assert_eq!(settings["nats"]["local"]["owned"], true);
    let port = instrukt_core::config::nats_loopback_port(
        settings["nats"]["local"]["url"].as_str().unwrap(),
    )
    .unwrap();
    let written = std::fs::read_to_string(&global).unwrap();
    let dir = env.instrukt_home().join("state/nats");
    let conf = std::fs::read_to_string(dir.join("nats.conf")).unwrap();
    let other = env.path("other-nats.conf");
    let (identity, rest) = conf.split_once('\n').unwrap();
    let owned_name = identity.split_once(':').unwrap().1.trim().trim_matches('"');
    assert!(!owned_name.is_empty());
    std::fs::write(&other, format!("server_name: \"someone-else\"\n{rest}")).unwrap();
    let foreign = common::nats::NatsServer::from_config(&other, port);
    let refused = env.run(env.home(), ["install", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&refused.get_output().stdout).unwrap();
    let conflict = masked(&env, report["findings"][0].as_str().unwrap())
        .replace(&format!("127.0.0.1:{port}"), "127.0.0.1:[PORT]")
        .replace(owned_name, "[OWNED]");
    insta::assert_snapshot!(conflict, @"nats: another NATS server answers at nats://127.0.0.1:[PORT], named `someone-else` rather than this home's `[OWNED]`; stop the server holding that port, or remove `nats.local.url` to have installation choose another, then run `instrukt install`");
    drop(foreign);
    let server = common::nats::NatsServer::from_config(&dir.join("nats.conf"), port);
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    let definition = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.nats.plist"))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name("instrukt-nats.service"))
    };
    assert!(definition.is_file());
    // With `nats` written, the minute wake-up alone keeps the server: its
    // runner stays in the computer fleet, which the server serves.
    let github = env.with_fake_github();
    github.add_repo("fixture/project").unwrap();
    let with_github = std::fs::read_to_string(&global).unwrap();
    std::fs::write(
        &global,
        format!("{with_github}\nmodules: {{history: false}}\n"),
    )
    .unwrap();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: history\nmodules: {{todos: true}}\ngithub: {{repository: fixture/project}}\n"
        ),
    );
    repo.commit("enable todos");
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();
    assert!(definition.is_file());
    drop(server);
    repo.write("instrukt.yaml", &history_project);
    repo.commit("disable todos");
    env.run(env.home(), ["install"]).success();
    assert!(!definition.exists());
    assert!(dir.join("js").is_dir());
    // A restore returns the global layer as installation wrote it, without
    // `state/nats/` or the unit.
    repo.write("instrukt.yaml", &history_project);
    repo.commit("restore project config");
    std::fs::write(&global, &written).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    env.run(env.home(), ["install"]).failure();
    assert!(definition.is_file());
    assert!(dir.join("nats.conf").is_file());
}

// Smoke/wiring: a declaration naming a local NATS server installation did
// not place reuses it unchanged where a module needs messaging: no
// configuration or unit is placed, the server is reported operator-owned,
// and inspection fails once it stops answering.
#[test]
fn operator_supplied_nats_is_reused_unchanged() {
    let (mut env, mut server) = nats_home(None);
    manager(&mut env);
    let global = env.instrukt_home().join("instrukt.yaml");
    let declared = std::fs::read_to_string(&global).unwrap();
    let repo = project(&env, "history", "{todos: false}");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: history\nmodules: {{todos: false}}\n"
        ),
    );
    repo.commit("configure fixture");
    std::fs::write(&global, declared).unwrap();
    let installed = json(&env, &["install", "--json"]);
    let nats = installed["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "nats")
        .unwrap();
    assert_eq!(nats["disposition"], "externally_supplied", "{installed}");
    assert!(!env.instrukt_home().join("state/nats").exists());
    let definition = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.nats.plist"))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name("instrukt-nats.service"))
    };
    assert!(!definition.exists());
    server.stop();
    env.run(env.home(), ["install", "--check"]).failure();
}

/// A home whose global layer declares its own local NATS server and, when
/// given, `cluster` as its cluster endpoint; the server lives as long as the
/// returned pair.
fn nats_home(cluster: Option<&common::nats::NatsServer>) -> (TestEnv, common::nats::NatsServer) {
    let env = TestEnv::new();
    let local = common::nats::NatsServer::new();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\n{}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            local.declaration(&env, cluster)
        ),
    )
    .unwrap();
    (env, local)
}

/// The messaging endpoints of `env`'s home as it declares them.
fn nats_endpoints(env: &TestEnv) -> instrukt_runner::transport::NatsEndpoints {
    let settings = instrukt_core::config::Configuration::load_global(
        &instrukt_core::home::Home::at_user_home(env.home().into()),
    )
    .unwrap()
    .nats()
    .unwrap();
    instrukt_runner::transport::NatsEndpoints::new(settings)
}

fn nats_stream(name: &str) -> async_nats::jetstream::stream::Config {
    async_nats::jetstream::stream::Config {
        name: name.into(),
        subjects: vec![name.to_lowercase()],
        ..Default::default()
    }
}

// Smoke/wiring: two homes whose cluster endpoint names one shared server
// reach each other's streams through it while their local servers stay
// apart.
#[test]
fn homes_naming_one_cluster_server_share_its_streams() {
    use instrukt_runner::transport::{EventScope, nats};
    let shared = common::nats::NatsServer::new();
    let (one, _one_local) = nats_home(Some(&shared));
    let (other, _other_local) = nats_home(Some(&shared));
    let cluster = nats_endpoints(&one).endpoint(EventScope::Cluster).unwrap();
    cluster.ensure_stream(nats_stream("SHARED")).unwrap();
    cluster
        .publish("shared", nats::message_id("fact"), b"fact".to_vec())
        .unwrap();
    let other = nats_endpoints(&other);
    let seen = other
        .endpoint(EventScope::Cluster)
        .unwrap()
        .stream_info("SHARED")
        .unwrap();
    assert_eq!(seen.unwrap().state.messages, 1);
    let local = other.endpoint(EventScope::Local).unwrap();
    assert!(local.stream_info("SHARED").unwrap().is_none());
}

// Smoke/wiring: a home that names no cluster endpoint reaches its local
// server as the cluster endpoint.
#[test]
fn a_home_naming_no_cluster_endpoint_reaches_its_local_server_as_cluster() {
    use instrukt_runner::transport::EventScope;
    let (lone, _lone_local) = nats_home(None);
    let lone = nats_endpoints(&lone);
    let local = lone.endpoint(EventScope::Local).unwrap();
    local.ensure_stream(nats_stream("LONE")).unwrap();
    let cluster = lone.endpoint(EventScope::Cluster).unwrap();
    assert!(cluster.stream_info("LONE").unwrap().is_some());
}

// Smoke/wiring: each endpoint is reached on its own, so the cluster endpoint
// serves while the home's local server is down.
#[test]
fn the_cluster_endpoint_serves_while_the_local_server_is_down() {
    use instrukt_runner::transport::EventScope;
    let shared = common::nats::NatsServer::new();
    let (home, local) = nats_home(Some(&shared));
    drop(local);
    let endpoints = nats_endpoints(&home);
    assert!(
        endpoints
            .endpoint(EventScope::Local)
            .err()
            .is_some_and(|error| error.is_unreachable())
    );
    let cluster = endpoints.endpoint(EventScope::Cluster).unwrap();
    cluster.ensure_stream(nats_stream("REACHED")).unwrap();
}

// Smoke/wiring: provisioning a consumer that exists with other settings
// brings it to the settings asked for, keeping its position.
#[test]
fn provisioning_an_existing_consumer_applies_changed_settings() {
    use async_nats::jetstream::consumer;
    use instrukt_runner::transport::{EventScope, nats};
    use std::time::Duration;
    let (home, _local) = nats_home(None);
    let local = nats_endpoints(&home).endpoint(EventScope::Local).unwrap();
    local.ensure_stream(nats_stream("WORK")).unwrap();
    local
        .publish("work", nats::message_id("first"), b"first".to_vec())
        .unwrap();
    let config = |wait: u64| consumer::pull::Config {
        durable_name: Some("reader".into()),
        ack_wait: Duration::from_secs(wait),
        ..Default::default()
    };
    local.ensure_consumer("WORK", config(30)).unwrap();
    let taken = local.fetch("WORK", "reader", 1, None).unwrap();
    nats::acknowledge(&taken[0], async_nats::jetstream::AckKind::Ack).unwrap();
    let changed = local.ensure_consumer("WORK", config(45)).unwrap();
    assert_eq!(
        (changed.config.ack_wait, changed.ack_floor.stream_sequence),
        (Duration::from_secs(45), 1)
    );
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI19
#[test]
fn sign_in_only_ingress_installs_and_passes_receiver_health_without_webhook_sources() {
    use instrukt_runner::installation::ResourceKind;
    use instrukt_runner::transport::EventScope;

    let mut env = TestEnv::new();
    manager(&mut env);
    let global = env.instrukt_home().join("instrukt.yaml");
    let base = format!(
        "schema_version: {}\nmodules: {{history: false}}\n{}",
        instrukt_core::config::GLOBAL_SCHEMA_VERSION,
        env.nats_declaration()
    );
    std::fs::write(&global, &base).unwrap();
    // Record this computer's machine-id on a clean receive-only ingress with no
    // adopted projects, no company homes, and no webhook sources anywhere.
    let machine = "0123456789abcdef";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    env.set_env("INSTRUKT_DEVELOPMENT", "1");
    let receiver = crate::fixtures::webhooks::Receiver::start_sign_in_only_ingress(
        &env,
        machine,
        "1111111111111111",
    );
    env.set_env("SERVICE_PID", &receiver.pid().to_string());

    env.run(env.home(), ["install"]).success();
    let unit = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name(&format!("ai.instrukt.webhooks-{}.plist", receiver.port())))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name(&format!("instrukt-webhooks-{}.socket", receiver.port())))
    };
    assert!(unit.is_file());
    env.run(env.home(), ["install", "--check"]).success();

    // The health probe issued no sign-in entry and published no event.
    assert_eq!(env.nats_cluster_events(), 0);
    let cluster = nats_endpoints(&env).endpoint(EventScope::Cluster).unwrap();
    assert!(cluster.stream_info("INSTRUKT_SIGN_IN").unwrap().is_none());

    // The installed receiver serves sign-in returns on GET without a webhook source.
    let (status, _) = receiver.request(
        "GET",
        "/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef",
        b"",
        &[],
    );
    assert_eq!(status, 200);

    // A non-sign-in listener returning a bare 405 without the sign-in handler's
    // refusal must still be rejected by receiver health.
    drop(receiver);
    let impostor = ReceiverHealth::with_probe_and_response(&env, 405);
    env.set_env("SERVICE_PID", &std::process::id().to_string());
    std::fs::write(
        &global,
        format!(
            "{base}ingress: {{computer: '{machine}', reactions: '1111111111111111', port: {}, url: 'http://127.0.0.1:{}'}}\n",
            impostor.port, impostor.port
        ),
    )
    .unwrap();
    let failed = env.run(env.home(), ["install", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&failed.get_output().stdout).unwrap();
    assert!(!report["findings"].as_array().unwrap().is_empty());
    let resources: Vec<ResourceKind> = report["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| serde_json::from_value(resource["name"].clone()).unwrap())
        .collect();
    assert!(!resources.contains(&ResourceKind::Receiver));
}

fn current_home() -> TestEnv {
    let env = TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();

    env
}

#[test]
fn install_removes_retired_company_files_and_leaves_symlinks_untouched() {
    let env = current_home();
    let state = env.instrukt_home().join("state");
    let outside_target = env.path("do-not-delete");
    std::fs::write(&outside_target, b"keep").unwrap();
    let regular_names = [
        "company-replies.db",
        "company-replies.db-wal",
        "company-replies.db-shm",
        "company-replies.db-journal",
        "company-replies.lock",
        "connector-read-back.sqlite",
        "connector-read-back.sqlite-wal",
        "connector-read-back.sqlite-shm",
    ];
    for name in regular_names {
        std::fs::write(state.join(name), b"legacy").unwrap();
    }
    let symlink_path = state.join("connector-read-back.sqlite-journal");
    std::os::unix::fs::symlink(&outside_target, &symlink_path).unwrap();
    let unrelated = state.join("keep-me.txt");
    std::fs::write(&unrelated, b"unrelated").unwrap();

    let pre_check = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let checked: serde_json::Value =
        serde_json::from_slice(&pre_check.get_output().stdout).unwrap();
    let pre_findings: Vec<&str> = checked["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        pre_findings.len() == 1 && pre_findings[0].starts_with("platform docs:"),
        "expected only missing platform docs before first install, got: {checked}"
    );
    for name in regular_names {
        assert!(state.join(name).exists());
    }
    assert!(symlink_path.is_symlink());

    let installed = json(&env, &["install", "--json"]);
    let repeat = json(&env, &["install", "--json"]);
    assert_eq!(
        installed["notices"].as_array().unwrap().len(),
        repeat["notices"].as_array().unwrap().len() + regular_names.len()
    );
    assert!(!env.instrukt_home().join("backups").exists());
    for name in regular_names {
        assert!(!state.join(name).exists(), "{name} should be removed");
    }
    assert!(symlink_path.is_symlink());
    assert_eq!(std::fs::read(&outside_target).unwrap(), b"keep");
    assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated");
}

#[test]
fn upgrade_boundary_includes_activity_store_via_module_stores() {
    let env = current_home();

    // Seed state/activity.db at a newer schema version than this build knows.
    let activity_db = env.instrukt_home().join("state/activity.db");
    {
        let conn = instrukt_core::state_db::rusqlite::Connection::open(&activity_db).unwrap();
        conn.pragma_update(None, "user_version", 99_u32).unwrap();
    }

    // `install --check` surfaces the newer activity store as a finding.
    let checked = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&checked.get_output().stdout).unwrap();
    let activity_db_display = activity_db.display().to_string();
    let home_display = env.instrukt_home().display().to_string();
    let findings: Vec<String> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap()
                .replace(&activity_db_display, "[ACTIVITY_DB]")
                .replace(&home_display, "[INSTRUKT_HOME]")
        })
        .collect();
    insta::assert_json_snapshot!("activity-store-newer-install-check-findings", findings);

    // Replace with a current v1 activity store and confirm both `install` and `--check` succeed.
    std::fs::remove_file(&activity_db).unwrap();
    {
        let conn = instrukt_core::state_db::rusqlite::Connection::open(&activity_db).unwrap();
        conn.pragma_update(None, "user_version", 1_u32).unwrap();
    }
    let installed = json(&env, &["install", "--json"]);
    assert_eq!(installed["findings"], serde_json::json!([]), "{installed}");
    let ok = json(&env, &["install", "--check", "--json"]);
    assert_eq!(ok["findings"], serde_json::json!([]), "{ok}");
}

#[cfg(target_os = "macos")]
struct TranscriptionStandIn {
    server: std::sync::Arc<tiny_http::Server>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 0 = valid pinned bytes, 1 = corrupt checksum, 2 = oversize stream.
    mode: std::sync::Arc<std::sync::atomic::AtomicU8>,
    thread: Option<std::thread::JoinHandle<()>>,
    runtime_bin: std::path::PathBuf,
    staged_dir: std::path::PathBuf,
    log_dir: std::path::PathBuf,
}

#[cfg(target_os = "macos")]
impl TranscriptionStandIn {
    const MODEL_BYTES: &'static [u8] = b"synthetic-ggml-large-v3-turbo-q5_0-model-bytes";
    const MODEL_FILE: &'static str = "ggml-large-v3-turbo-q5_0.bin";

    fn attach(env: &mut TestEnv) -> Self {
        Self::start(env, true, true)
    }

    fn without_programs(env: &mut TestEnv) -> Self {
        Self::start(env, false, false)
    }

    fn start(env: &mut TestEnv, place_programs: bool, place_brew: bool) -> Self {
        use sha2::{Digest as _, Sha256};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

        common::stt_timings::enable_for_current_thread();
        let log_dir = env.log_dir();
        if common::stt_timings::is_enabled() {
            env.set_env("INSTRUKT_LOG_LEVEL", "debug");
            // Record the live install.log path so the CI collector can read it
            // directly if nextest kills a timed-out test via SIGKILL.
            common::stt_timings::record_install_log_path(&log_dir);
        }

        let python = env
            .command(std::path::Path::new("/usr/bin/which"), env.home())
            .arg("python3")
            .output()
            .unwrap();
        let python = String::from_utf8(python.stdout).unwrap().trim().to_owned();

        let runtime_bin = env.path("runtime-bin");
        std::fs::create_dir_all(&runtime_bin).unwrap();
        let staged_dir = env.path("stt-tools");
        std::fs::create_dir_all(&staged_dir).unwrap();

        let whisper_script = format!(
            "#!{python}\n{}",
            r#"import time
t0 = time.monotonic()
t_wall = time.time()
import email.parser, email.policy, http.server, json, os, shutil, socketserver, subprocess, sys, tempfile
t_imports = time.monotonic()
timings_enabled = os.environ.get('INSTRUKT_STT_TIMINGS_ENABLE') == '1'

args = sys.argv[1:]
host = None
port = None
model = None
lang = None
convert = False
inference_path = None
i = 0
while i < len(args):
    if args[i] == '--host':
        host = args[i + 1]; i += 2
    elif args[i] == '--port':
        port = int(args[i + 1]); i += 2
    elif args[i] == '-m':
        model = args[i + 1]; i += 2
    elif args[i] == '-l':
        lang = args[i + 1]; i += 2
    elif args[i] == '--convert':
        convert = True; i += 1
    elif args[i] == '--inference-path':
        inference_path = args[i + 1]; i += 2
    else:
        sys.stderr.write(f'unexpected arg: {args[i]}\n'); sys.exit(2)

if host != '127.0.0.1' or port is None or not model or not os.path.isfile(model):
    sys.stderr.write('invalid host/port/model\n'); sys.exit(2)
if lang != 'auto' or not convert or inference_path != '/v1/audio/transcriptions':
    sys.stderr.write('invalid server flags\n'); sys.exit(2)
if os.path.realpath(os.getcwd()) != os.path.realpath(os.path.join(os.path.dirname(model), 'work')):
    sys.stderr.write(f'unexpected working directory: {os.getcwd()}\n'); sys.exit(2)
if shutil.which('ffmpeg') is None:
    sys.stderr.write('ffmpeg not on PATH\n'); sys.exit(2)

# Use ThreadingTCPServer rather than http.server.HTTPServer to avoid
# HTTPServer.server_bind's socket.getfqdn reverse lookup on loopback.
class ReusableServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *a):
        pass
    def do_POST(self):
        post_t0 = time.monotonic()
        ffmpeg_ms = 0
        status = 0
        try:
            if self.path != inference_path:
                status = 404
                self.send_response(404); self.end_headers(); return
            if self.headers.get('Authorization'):
                status = 400
                self.send_response(400); self.end_headers()
                self.wfile.write(b'unexpected authorization header'); return
            length = int(self.headers.get('Content-Length', '0'))
            body = self.rfile.read(length)
            ctype = self.headers.get('Content-Type', '')
            raw = b'Content-Type: ' + ctype.encode('latin-1') + b'\r\nMIME-Version: 1.0\r\n\r\n' + body
            msg = email.parser.BytesParser(policy=email.policy.default).parsebytes(raw)
            audio = None
            response_format = None
            for part in msg.iter_parts():
                name = part.get_param('name', header='content-disposition')
                if name == 'file':
                    audio = part.get_payload(decode=True)
                elif name == 'response_format':
                    response_format = part.get_content().strip()
            if audio is None or response_format != 'json':
                status = 400
                self.send_response(400); self.end_headers()
                self.wfile.write(b'missing file or response_format=json'); return
            fd_in, src = tempfile.mkstemp(prefix='stt-in-', dir='.')
            dst = src + '.wav'
            try:
                with os.fdopen(fd_in, 'wb') as f:
                    f.write(audio)
                ffmpeg_t0 = time.monotonic()
                proc = subprocess.run(['ffmpeg', '-i', src, dst], capture_output=True, text=True)
                ffmpeg_ms = int((time.monotonic() - ffmpeg_t0) * 1000)
                if proc.returncode != 0:
                    status = 500
                    self.send_response(500); self.end_headers()
                    self.wfile.write((proc.stderr or 'ffmpeg failed').encode('utf-8'))
                    return
            finally:
                for p in (src, dst):
                    try:
                        os.unlink(p)
                    except FileNotFoundError:
                        pass
            if audio.startswith(b'RIFF'):
                text = ''
            elif b'ENGLISH-VOICE' in audio:
                text = 'Hello from the English voice note.'
            elif b'PORTUGUESE-VOICE' in audio:
                text = 'Ola da mensagem de voz em portugues.'
            else:
                text = 'transcribed'
            payload = json.dumps({'text': text}).encode('utf-8')
            status = 200
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        finally:
            if timings_enabled:
                total_ms = int((time.monotonic() - post_t0) * 1000)
                sys.stderr.write(
                    f'[stt-stand-in] post pid={os.getpid()} port={port} status={status} ffmpeg_ms={ffmpeg_ms} total_ms={total_ms}\n'
                )
                sys.stderr.flush()

t_before_bind = time.monotonic()
server = ReusableServer((host, port), Handler)
t_listening = time.monotonic()
if timings_enabled:
    sys.stderr.write(
        f'[stt-stand-in] listening pid={os.getpid()} port={port} wall_ms={int(t_wall * 1000)} imports_ms={int((t_imports - t0) * 1000)} bind_ms={int((t_listening - t_before_bind) * 1000)} total_to_listen_ms={int((t_listening - t0) * 1000)}\n'
    )
    sys.stderr.flush()
server.serve_forever()
"#
        );
        let ffmpeg_script = "#!/bin/sh\nset -eu\n# Accept `-i <src> <dst>` and copy input to output.\ncp \"$2\" \"$3\"\n";

        let write_exec = |path: &std::path::Path, content: &str| {
            std::fs::write(path, content).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write_exec(&staged_dir.join("whisper-server"), &whisper_script);
        write_exec(&staged_dir.join("ffmpeg"), ffmpeg_script);

        if place_programs {
            write_exec(&runtime_bin.join("whisper-server"), &whisper_script);
            write_exec(&runtime_bin.join("ffmpeg"), ffmpeg_script);
        }

        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let addr = server.server_addr().to_ip().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mode = Arc::new(AtomicU8::new(0));

        let srv = Arc::clone(&server);
        let stop_flag = Arc::clone(&stop);
        let mode_flag = Arc::clone(&mode);
        let thread = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match srv.recv() {
                    Ok(request) => {
                        let data = match mode_flag.load(Ordering::Relaxed) {
                            1 => {
                                let mut bad = Self::MODEL_BYTES.to_vec();
                                bad[0] ^= 0xff;
                                bad
                            }
                            2 => vec![b'x'; Self::MODEL_BYTES.len() + 8],
                            _ => Self::MODEL_BYTES.to_vec(),
                        };
                        let _ = request.respond(tiny_http::Response::from_data(data));
                    }
                    Err(_) => break,
                }
            }
        });

        let sha = hex::encode(Sha256::digest(Self::MODEL_BYTES));
        env.set_env(
            "INSTRUKT_TRANSCRIPTION_MODEL_URL",
            &format!("http://{addr}/{}", Self::MODEL_FILE),
        );
        env.set_env("INSTRUKT_TRANSCRIPTION_MODEL_SHA256", &sha);
        env.set_env(
            "INSTRUKT_TRANSCRIPTION_MODEL_SIZE",
            &Self::MODEL_BYTES.len().to_string(),
        );

        let stand_in = Self {
            server,
            stop,
            mode,
            thread: Some(thread),
            runtime_bin,
            staged_dir,
            log_dir,
        };
        if place_brew {
            stand_in.install_brew();
        }
        stand_in
    }

    fn install_brew(&self) {
        let brew = format!(
            "#!/bin/sh\nset -eu\nif [ \"$1\" != \"install\" ]; then exit 2; fi\ncp '{}/whisper-server' '{}/whisper-server'\ncp '{}/ffmpeg' '{}/ffmpeg'\nchmod 755 '{}/whisper-server' '{}/ffmpeg'\n",
            self.staged_dir.display(),
            self.runtime_bin.display(),
            self.staged_dir.display(),
            self.runtime_bin.display(),
            self.runtime_bin.display(),
            self.runtime_bin.display(),
        );
        let path = self.runtime_bin.join("brew");
        std::fs::write(&path, brew).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn set_corrupt_model(&self, corrupt: bool) {
        self.mode
            .store(u8::from(corrupt), std::sync::atomic::Ordering::Relaxed);
    }

    fn set_oversize_model(&self) {
        self.mode.store(2, std::sync::atomic::Ordering::Relaxed);
    }

    fn unit_name(env: &TestEnv) -> String {
        env.service_name("ai.instrukt.transcription.plist")
            .trim_end_matches(".plist")
            .to_owned()
    }

    fn plist_path(env: &TestEnv) -> std::path::PathBuf {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name("ai.instrukt.transcription.plist"))
    }

    fn model_path(env: &TestEnv) -> std::path::PathBuf {
        env.instrukt_home()
            .join("cache/transcription")
            .join(Self::MODEL_FILE)
    }

    fn work_dir(env: &TestEnv) -> std::path::PathBuf {
        env.instrukt_home().join("cache/transcription/work")
    }
}

#[cfg(target_os = "macos")]
impl Drop for TranscriptionStandIn {
    fn drop(&mut self) {
        common::stt_timings::copy_install_log(&self.log_dir);
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(target_os = "macos")]
fn try_transcribe_on_loopback(
    base_url: &url::Url,
    payload: &[u8],
) -> Result<serde_json::Value, String> {
    let url = format!(
        "{}/audio/transcriptions",
        base_url.as_str().trim_end_matches('/')
    );
    instrukt_outside::runtime::block_on(async {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: false,
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;
        let part = reqwest::multipart::Part::bytes(payload.to_vec())
            .file_name("sample.m4a")
            .mime_str("audio/mp4")
            .map_err(|e| e.to_string())?;
        let form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("model", "whisper-large-v3-turbo")
            .text("response_format", "json");
        let resp = client
            .post(&url)
            .multipart(form)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(format!("HTTP {}", resp.status()));
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| e.to_string())
    })
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
fn transcribe_on_loopback(base_url: &url::Url, payload: &[u8]) -> serde_json::Value {
    try_transcribe_on_loopback(base_url, payload).unwrap()
}

// spec: project/instrukt/spec/feature/runner/module-installation UC-MI20
#[cfg(target_os = "macos")]
#[test]
fn local_speech_to_text_server_answers_survives_restart_and_repairs() {
    use crate::fixtures::conversing::wait;
    use instrukt_core::config::{LlmAdmission, inspect_global_transcription};
    use instrukt_core::home::Home;
    use instrukt_runner::installation::{Disposition, ResourceKind};

    let mut c = isolated_company("");
    let manager = ServiceManager::new(&mut c.env);
    let stt = TranscriptionStandIn::without_programs(&mut c.env);
    let stt_unit = TranscriptionStandIn::unit_name(&c.env);
    let model_path = TranscriptionStandIn::model_path(&c.env);
    let work_dir = TranscriptionStandIn::work_dir(&c.env);
    let plist_path = TranscriptionStandIn::plist_path(&c.env);
    let home = c.env.home().to_path_buf();
    let instrukt_home = Home::at_user_home(c.env.home().to_path_buf());

    // 1. Missing program and Homebrew: installation reports the prerequisite and claims no success.
    let no_prog = c.env.run(&home, ["install", "--json"]).failure();
    let no_prog_report: serde_json::Value =
        serde_json::from_slice(&no_prog.get_output().stdout).unwrap();
    assert!(
        no_prog_report["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| {
                serde_json::from_value::<ResourceKind>(r["name"].clone()).ok()
                    == Some(ResourceKind::Transcription)
                    && serde_json::from_value::<Disposition>(r["disposition"].clone()).ok()
                        == Some(Disposition::Unmet)
            })
    );
    assert!(!no_prog_report["findings"].as_array().unwrap().is_empty());

    // 2. With Homebrew present but bad model checksum: installation places programs,
    //    refuses the mismatched model, leaves the model file absent, and claims no success.
    stt.install_brew();
    stt.set_corrupt_model(true);
    let bad_model = c.env.run(&home, ["install", "--json"]).failure();
    let bad_model_report: serde_json::Value =
        serde_json::from_slice(&bad_model.get_output().stdout).unwrap();
    assert!(!bad_model_report["findings"].as_array().unwrap().is_empty());
    assert!(!model_path.exists());

    // 3. Valid model source: installation places model, 0700 work dir, owned unit
    //    with WorkingDirectory (verified by whisper-server cwd check), writes
    //    llm.transcription, and the server answers on loopback.
    stt.set_corrupt_model(false);
    c.env.run(&home, ["install"]).success();
    assert!(model_path.is_file());
    assert_eq!(
        std::fs::read(&model_path).unwrap(),
        TranscriptionStandIn::MODEL_BYTES
    );
    assert!(work_dir.is_dir());
    assert_eq!(
        std::fs::metadata(&work_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(plist_path.is_file());
    let LlmAdmission::Admitted(endpoint) = inspect_global_transcription(&instrukt_home).unwrap()
    else {
        panic!("expected admitted llm.transcription after install");
    };
    assert_eq!(
        endpoint.url.host(),
        Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
    );
    assert!(!endpoint.model.is_empty());
    assert!(endpoint.api_key.is_none());
    let answer = transcribe_on_loopback(&endpoint.url, b"ENGLISH-VOICE");
    assert!(answer["text"].as_str().is_some_and(|t| !t.is_empty()));
    c.env.run(&home, ["install", "--check"]).success();

    // 4. Computer restart: server is running again without anyone starting it and answers.
    let pid_before_reboot = manager.pid_of(&stt_unit).unwrap();
    manager.reboot();
    let mut after_reboot = None;
    wait("speech-to-text server answers after reboot", || {
        if !manager
            .pid_of(&stt_unit)
            .is_some_and(|pid| pid != pid_before_reboot)
        {
            return false;
        }
        if let Ok(answer) = try_transcribe_on_loopback(&endpoint.url, b"PORTUGUESE-VOICE") {
            after_reboot = Some(answer);
            true
        } else {
            false
        }
    });
    assert!(
        after_reboot.unwrap()["text"]
            .as_str()
            .is_some_and(|t| !t.is_empty())
    );
    c.env.run(&home, ["install", "--check"]).success();

    // 5. Server stopped: install --check reports unmet without starting it; install repairs it.
    manager.hold_unit(&stt_unit);
    assert!(manager.pid_of(&stt_unit).is_none());
    c.env.run(&home, ["install", "--check"]).failure();
    assert!(manager.pid_of(&stt_unit).is_none());
    c.env.run(&home, ["install"]).success();
    assert!(manager.pid_of(&stt_unit).is_some());
    let after_repair = transcribe_on_loopback(&endpoint.url, b"ENGLISH-VOICE");
    assert!(after_repair["text"].as_str().is_some_and(|t| !t.is_empty()));
    c.env.run(&home, ["install", "--check"]).success();

    // 6. Model missing: install --check reports unmet without downloading it; install repairs it.
    std::fs::remove_file(&model_path).unwrap();
    c.env.run(&home, ["install", "--check"]).failure();
    assert!(!model_path.exists());
    c.env.run(&home, ["install"]).success();
    assert!(model_path.is_file());
    c.env.run(&home, ["install", "--check"]).success();
}

#[cfg(target_os = "macos")]
#[test]
fn install_skips_counting_transcription_model_connect_refusal()
-> Result<(), Box<dyn std::error::Error>> {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let home = c.env.home().to_path_buf();

    let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);
    c.env.set_env(
        "INSTRUKT_TRANSCRIPTION_MODEL_URL",
        &format!(
            "http://127.0.0.1:{closed_port}/{}",
            TranscriptionStandIn::MODEL_FILE
        ),
    );
    c.env.run(&home, ["install"]).failure();

    let refusal_status = c.env.run(&home, ["status", "--json"]).success();
    let refusal_json: serde_json::Value =
        serde_json::from_slice(&refusal_status.get_output().stdout)?;
    let refusal_hf = refusal_json["outside_calls"]["services"]
        .as_array()
        .ok_or("expected outside_calls.services array")?
        .iter()
        .find(|entry| entry["service"].as_str() == Some("huggingface"));
    assert!(
        refusal_hf.is_none(),
        "pre-wire connect refusal must record 0 huggingface calls: {refusal_json}"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn install_counts_transcription_model_download_under_huggingface_install()
-> Result<(), Box<dyn std::error::Error>> {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let stt = TranscriptionStandIn::attach(&mut c.env);
    let home = c.env.home().to_path_buf();
    let live_addr = stt
        .server
        .server_addr()
        .to_ip()
        .ok_or("expected loopback IP address for transcription stand-in")?;
    let live_scope = format!("http://{live_addr}");

    c.env.run(&home, ["install"]).success();

    let status = c.env.run(&home, ["status", "--json"]).success();
    let status_json: serde_json::Value = serde_json::from_slice(&status.get_output().stdout)?;
    let hf = status_json["outside_calls"]["services"]
        .as_array()
        .ok_or("expected outside_calls.services array")?
        .iter()
        .find(|entry| entry["service"].as_str() == Some("huggingface"))
        .ok_or_else(|| format!("expected huggingface outside_calls entry in {status_json}"))?;
    assert_eq!(hf["scope"].as_str(), Some(live_scope.as_str()));
    assert_eq!(hf["last_hour_charged"].as_u64(), Some(1));
    assert_eq!(hf["last_hour_uncharged"].as_u64(), Some(0));
    let callers = hf["top_callers"]
        .as_array()
        .ok_or("expected top_callers array")?;
    assert_eq!(callers.len(), 1, "{hf}");
    assert_eq!(callers[0]["caller"].as_str(), Some("install"));
    assert_eq!(callers[0]["charged"].as_u64(), Some(1));
    assert_eq!(callers[0]["uncharged"].as_u64(), Some(0));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn macos_local_speech_to_text_converges_config_and_withdraws_on_demand_loss() {
    use crate::fixtures::conversing::patch_global;
    use instrukt_core::config::{LlmAdmission, inspect_global_transcription};
    use instrukt_core::home::Home;

    let mut c = isolated_company("");
    let manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let stt_unit = TranscriptionStandIn::unit_name(&c.env);
    let model_path = TranscriptionStandIn::model_path(&c.env);
    let plist_path = TranscriptionStandIn::plist_path(&c.env);
    let home = c.env.home().to_path_buf();
    let instrukt_home = Home::at_user_home(c.env.home().to_path_buf());

    c.env.run(&home, ["install"]).success();
    let LlmAdmission::Admitted(initial) = inspect_global_transcription(&instrukt_home).unwrap()
    else {
        panic!("expected admitted llm.transcription");
    };
    let pid_before_drift = manager.pid_of(&stt_unit).unwrap();

    // Drift llm.transcription by setting api_key, changing model, and setting operator timeout.
    let here = c.env.path("");
    c.env
        .instrukt(&here)
        .args(["secrets", "set", "STT_DRIFT_KEY"])
        .write_stdin("drift-secret")
        .assert()
        .success();
    patch_global(
        &c.env,
        &format!(
            "llm: {{transcription: {{url: '{}', model: 'wrong-model', api_key: '${{STT_DRIFT_KEY}}', timeout: 90}}}}",
            initial.url
        ),
    );
    let before_check =
        std::fs::read_to_string(c.env.instrukt_home().join("instrukt.yaml")).unwrap();
    c.env.run(&home, ["install", "--check"]).failure();
    assert_eq!(
        std::fs::read_to_string(c.env.instrukt_home().join("instrukt.yaml")).unwrap(),
        before_check
    );

    // Writing install repairs llm.transcription (clears api_key, restores model,
    // preserves timeout: 90) without restarting the healthy server.
    c.env.run(&home, ["install"]).success();
    assert_eq!(manager.pid_of(&stt_unit), Some(pid_before_drift));
    let LlmAdmission::Admitted(repaired) = inspect_global_transcription(&instrukt_home).unwrap()
    else {
        panic!("expected admitted llm.transcription after repair");
    };
    assert_eq!(repaired.url, initial.url);
    assert_eq!(repaired.model, initial.model);
    assert!(repaired.api_key.is_none());
    assert_eq!(repaired.timeout, std::time::Duration::from_secs(90));

    // Remove the company's connector: --module conversations never withdraws the unit;
    // unfiltered install withdraws only the owned plist, leaving config, model, and programs.
    let company_yaml = c.env.instrukt_home().join("companies/acme/company.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&company_yaml).unwrap()).unwrap();
    settings.as_mapping_mut().unwrap().remove("connectors");
    std::fs::write(&company_yaml, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let company_dir = c.env.instrukt_home().join("companies/acme");
    if company_dir.join(".git").exists() {
        c.env.git(&company_dir, ["add", "company.yaml"]);
        c.env.git(
            &company_dir,
            ["commit", "--quiet", "-m", "remove connectors"],
        );
    }

    c.env
        .run(&home, ["install", "--module", "conversations"])
        .success();
    assert!(plist_path.is_file());
    assert!(manager.registered_unit(&stt_unit));

    c.env.run(&home, ["install"]).success();
    assert!(!plist_path.exists());
    assert!(!manager.registered_unit(&stt_unit));
    assert!(model_path.is_file());
    assert!(c.env.path("runtime-bin/whisper-server").is_file());
    assert!(c.env.path("runtime-bin/ffmpeg").is_file());
    let LlmAdmission::Admitted(kept) = inspect_global_transcription(&instrukt_home).unwrap() else {
        panic!("withdrawal must leave llm.transcription intact");
    };
    assert_eq!(kept.url, initial.url);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_installed_local_speech_to_text_transcribes_company_voice_messages() {
    use crate::fixtures::conversing::wait;
    use serde_json::json;

    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let home = c.env.home().to_path_buf();

    c.env.run(&home, ["install"]).success();
    wait("runner service connects to Slack", || {
        c.slack.connections() == 1
    });

    c.slack
        .host_file("F_EN", "audio/mp4", b"ENGLISH-VOICE-PAYLOAD".to_vec());
    c.slack
        .host_file("F_PT", "audio/mp4", b"PORTUGUESE-VOICE-PAYLOAD".to_vec());

    let before = c.sessions();
    let en_url = c.slack.file_url("F_EN");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "",
        None,
        json!([{
            "id": "F_EN",
            "name": "english_note.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 21,
            "url_private_download": en_url,
        }]),
    );
    let session = c.wait_for_new_session(&before);
    let en_input = c.input(&session, 0);
    c.finish_turn(&session, 0, "Got the English note.");
    wait("English voice reply posts", || c.slack.posts().len() == 1);

    let pt_url = c.slack.file_url("F_PT");
    c.slack.direct_with_files(
        "D1",
        "USTEVEN",
        "",
        None,
        json!([{
            "id": "F_PT",
            "name": "portuguese_note.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 24,
            "url_private_download": pt_url,
        }]),
    );
    wait("Portuguese voice note arrives", || {
        c.runtime.message_count(&session) >= 2
    });
    let pt_input = c.input(&session, 1);
    c.finish_turn(&session, 1, "Recebi a nota em portugues.");
    wait("Portuguese voice reply posts", || {
        c.slack.posts().len() == 2
    });

    insta::assert_snapshot!(
        "macos-local-speech-to-text-company-voice-messages",
        format!("{en_input}\n---\n{pt_input}")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_local_speech_to_text_refuses_oversize_model_stream() {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let stt = TranscriptionStandIn::attach(&mut c.env);
    let model_path = TranscriptionStandIn::model_path(&c.env);
    let home = c.env.home().to_path_buf();

    stt.set_oversize_model();
    c.env.run(&home, ["install"]).failure();
    assert!(!model_path.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_local_speech_to_text_cleans_stale_models_preserving_work_dir() {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let model_path = TranscriptionStandIn::model_path(&c.env);
    let work_dir = TranscriptionStandIn::work_dir(&c.env);
    let stale = model_path.parent().unwrap().join("ggml-old-model.bin");
    let home = c.env.home().to_path_buf();

    std::fs::create_dir_all(&work_dir).unwrap();
    std::fs::write(&stale, b"stale-model").unwrap();
    c.env.run(&home, ["install"]).success();
    assert!(model_path.is_file());
    assert!(!stale.exists());
    assert!(work_dir.is_dir());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_local_speech_to_text_refuses_foreign_home_plist() {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let plist_path = TranscriptionStandIn::plist_path(&c.env);
    let unit = TranscriptionStandIn::unit_name(&c.env);
    let home = c.env.home().to_path_buf();

    let foreign_plist = format!(
        "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>{unit}</string><key>ProgramArguments</key><array><string>/bin/true</string><string>--port</string><string>8178</string></array><key>EnvironmentVariables</key><dict><key>INSTRUKT_HOME</key><string>/tmp/foreign-instrukt-home</string></dict></dict></plist>\n"
    );
    std::fs::create_dir_all(plist_path.parent().unwrap()).unwrap();
    std::fs::write(&plist_path, &foreign_plist).unwrap();
    c.env.run(&home, ["install"]).failure();
    assert_eq!(std::fs::read_to_string(&plist_path).unwrap(), foreign_plist);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_local_speech_to_text_refuses_symlinked_plist() {
    let mut c = isolated_company("");
    let _manager = ServiceManager::new(&mut c.env);
    let _stt = TranscriptionStandIn::attach(&mut c.env);
    let plist_path = TranscriptionStandIn::plist_path(&c.env);
    let target = c.env.path("outside-target.plist");
    let home = c.env.home().to_path_buf();

    std::fs::create_dir_all(plist_path.parent().unwrap()).unwrap();
    std::fs::write(&target, b"target-plist").unwrap();
    std::os::unix::fs::symlink(&target, &plist_path).unwrap();
    c.env.run(&home, ["install"]).failure();
    assert!(
        std::fs::symlink_metadata(&plist_path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"target-plist");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn linux_install_places_no_local_speech_to_text_server() {
    use crate::fixtures::conversing::wait;
    use instrukt_core::config::{LlmAdmission, inspect_global_transcription};
    use instrukt_core::home::Home;
    use instrukt_runner::installation::ResourceKind;

    let mut c = isolated_company("");
    let manager = ServiceManager::new(&mut c.env);
    manager.linger(true);
    let home = c.env.home().to_path_buf();
    let instrukt_home = Home::at_user_home(c.env.home().to_path_buf());

    let installed = c.env.run(&home, ["install", "--json"]).success();
    wait("runner service connects to Slack", || {
        c.slack.connections() == 1
    });
    c.env.run(&home, ["install", "--check"]).success();

    let report: serde_json::Value = serde_json::from_slice(&installed.get_output().stdout).unwrap();
    let resources: Vec<ResourceKind> = report["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| serde_json::from_value(r["name"].clone()).unwrap())
        .collect();
    assert!(!resources.contains(&ResourceKind::Transcription));
    assert!(!c.env.instrukt_home().join("cache/transcription").exists());
    assert!(matches!(
        inspect_global_transcription(&instrukt_home).unwrap(),
        LlmAdmission::Unconfigured
    ));
}

/// Focused CLI interaction check: on a shared stream where stdout and stderr
/// interleave (a terminal or `2>&1`), an incomplete `instrukt install` flushes
/// its `unmet:` lines before emitting the closing stderr directive that points
/// to `each \`unmet:\` line above`.
#[test]
fn incomplete_install_flushes_unmet_lines_before_closing_stderr_line() {
    let env = TestEnv::new();
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        [
            format!(
                "schema_version: {}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
            "modules: {history: false}".to_owned(),
            "backup:".to_owned(),
            "  endpoint: https://s3.example.test".to_owned(),
            "  region: auto".to_owned(),
            "  bucket: bkt".to_owned(),
            "  access_key_id: ${BK_KEY}".to_owned(),
            "  secret_access_key: ${BK_SECRET}".to_owned(),
            format!("  age_recipient: {recipient}"),
            "  time: '04:15'".to_owned(),
            String::new(),
        ]
        .join("\n"),
    )
    .unwrap();

    // Redirect stdout and stderr onto the same open file description so write
    // order matches a shared terminal or `2>&1` stream.
    let combined_path = env.path("combined.out");
    let stdout_file = std::fs::File::create(&combined_path).unwrap();
    let stderr_file = stdout_file.try_clone().unwrap();
    let status = env
        .instrukt_process(env.home())
        .arg("install")
        .stdout(std::process::Stdio::from(stdout_file))
        .stderr(std::process::Stdio::from(stderr_file))
        .status()
        .unwrap();
    assert!(!status.success());

    let combined = std::fs::read_to_string(&combined_path).unwrap();
    insta::assert_snapshot!(
        masked(&env, &combined),
        @r"
    installed: platform docs | [TMP]/home/.instrukt/docs | projects: instrukt-release | published instrukt release 0.1.0 (company, general, marketing, sdlc, system)
    unmet: backup timer | [TMP]/home/.instrukt-crontab | projects:  | backup configuration is withheld; fix findings in ~/.instrukt/instrukt.yaml and rerun `instrukt install`
    unmet: backup timer: `backup.access_key_id`: `${BK_KEY}` machine-local secrets.env: missing or unreadable file; store it with `instrukt secrets set BK_KEY`; daily home backup timer is withheld without withdrawing any existing timer
    unmet: backup timer: `backup.secret_access_key`: `${BK_SECRET}` machine-local secrets.env: missing or unreadable file; store it with `instrukt secrets set BK_SECRET`; daily home backup timer is withheld without withdrawing any existing timer
    instrukt: the installation is incomplete; resolve each `unmet:` line above and run `instrukt install` again
    "
    );
}

#[test]
fn upgrade_boundary_backs_up_and_migrates_v1_workspace_envelopes_live_and_removed() {
    let mut env = TestEnv::new();
    env.set_env("INSTRUKT_NOW", "2030-01-05T12:00:00Z");
    manager(&mut env);
    let _repo = project(&env, "demo", "{todos: false}");
    let home = env.home().to_path_buf();

    // First install so everything except v1 workspaces is current (making v1
    // workspaces the ONLY pending state on the home).
    env.run(&home, ["install"]).success();
    env.run(&home, ["install", "--check"]).success();

    let v1_live = "\
schema_version: 1
title: Live Legacy
summary: Pre-v2 live workspace
status: active
tags:
- research
repos:
- code.example/team/repo
revisions: 2
promoted:
- sdlc/policy/testing
created_at: 2030-01-01T00:00:00Z
updated_at: 2030-01-02T00:00:00Z
";
    let v1_removed = "\
schema_version: 1
title: Removed Legacy
summary: Pre-v2 removed workspace
status: active
tags: []
revisions: 1
promoted:
- sdlc/policy/code-quality
created_at: 2030-01-01T00:00:00Z
updated_at: 2030-01-01T00:00:00Z
";
    let removal_yaml = "\
schema_version: 1
scope:
  kind: global
slug: old-work
removed_at: 2030-01-04T00:00:00Z
expires_at: 2030-01-11T00:00:00Z
";
    let live_dir = env.instrukt_home().join("workspaces/global/legacy");
    std::fs::create_dir_all(&live_dir).unwrap();
    std::fs::write(live_dir.join(".meta.yaml"), v1_live).unwrap();
    std::fs::write(live_dir.join("index.md"), "# Live Legacy\n").unwrap();

    let removed_wrapper = env
        .instrukt_home()
        .join("workspaces/.removed/global/old-work");
    let removed_content = removed_wrapper.join("content");
    std::fs::create_dir_all(&removed_content).unwrap();
    std::fs::write(removed_wrapper.join("removal.yaml"), removal_yaml).unwrap();
    std::fs::write(removed_content.join(".meta.yaml"), v1_removed).unwrap();
    std::fs::write(removed_content.join("index.md"), "# Removed Legacy\n").unwrap();

    // Non-install workspace command refuses v1 and names `instrukt install`.
    let refused = env
        .run(&home, ["workspace", "show", "legacy", "--global"])
        .failure();
    let refused_err = masked(&env, &String::from_utf8_lossy(&refused.get_output().stderr));

    // `install --check` reports both pending workspace envelopes without mutating them.
    let check = env.run(&home, ["install", "--check"]).failure();
    let check_out = masked(&env, &String::from_utf8_lossy(&check.get_output().stdout))
        .lines()
        .filter(|line| !line.starts_with("notice: "))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        std::fs::read_to_string(live_dir.join(".meta.yaml")).unwrap(),
        v1_live
    );

    // `install` backs up both envelopes into `backups/pre-migrate-*/` and migrates them to v2.
    env.run(&home, ["install"]).success();
    env.run(&home, ["install", "--check"]).success();

    let backups_root = env.instrukt_home().join("backups");
    let backup_dirs: Vec<_> = std::fs::read_dir(&backups_root)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("pre-migrate-"))
        })
        .collect();
    assert!(
        !backup_dirs.is_empty(),
        "expected pre-migration backup directory under {}",
        backups_root.display()
    );
    let backup_dir = backup_dirs[0].path();
    assert_eq!(
        std::fs::read_to_string(backup_dir.join("workspaces/global/legacy/.meta.yaml")).unwrap(),
        v1_live
    );
    assert_eq!(
        std::fs::read_to_string(
            backup_dir.join("workspaces/.removed/global/old-work/content/.meta.yaml")
        )
        .unwrap(),
        v1_removed
    );

    // Live workspace now reads at v2 with carried-forward unknown-source extraction.
    let shown = env
        .run(&home, ["workspace", "show", "legacy", "--global"])
        .success();
    let shown_out = masked(&env, &String::from_utf8_lossy(&shown.get_output().stdout));

    // Retained removal also migrated to v2 and restores cleanly with its carried-forward entry.
    let restored = env
        .run(&home, ["workspace", "restore", "old-work", "--global"])
        .success();
    let restored_out = masked(
        &env,
        &String::from_utf8_lossy(&restored.get_output().stdout),
    );

    insta::assert_snapshot!(
        "v1-workspace-envelopes-upgrade-boundary",
        format!(
            "Refused v1 show:\n{refused_err}\n---\nInstall --check:\n{check_out}\n---\nMigrated live show:\n{shown_out}\n---\nMigrated restore:\n{restored_out}"
        )
    );
}
#[test]
fn v17_global_screening_mapping_migrates_at_install_with_backup_and_is_idempotent() {
    let env = TestEnv::new();
    let home = env.home().to_path_buf();
    let global = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(global.parent().unwrap()).unwrap();
    let v17_yaml = "\
schema_version: 17
runner: {runtime: t3, disk_headroom_floor: 42}
modules: {history: false}
llm:
  screening:
    url: https://legacy.example.test/v1
    model: legacy-screener
    api_key: '${LEGACY_KEY}'
    timeout: 45
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper-1
";
    std::fs::write(&global, v17_yaml).unwrap();

    let first = env
        .run(&home, ["install", "--module", "conversations", "--json"])
        .success();
    let first_report: serde_json::Value =
        serde_json::from_slice(&first.get_output().stdout).unwrap();

    // Pre-migration backup preserves the exact v17 bare-mapping file.
    let backups: Vec<_> = std::fs::read_dir(env.instrukt_home().join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    assert_eq!(backups.len(), 1, "backups={backups:?}");
    let normalize_notices = |report: &serde_json::Value| -> Vec<String> {
        report["notices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                n.as_str()
                    .unwrap()
                    .replace(backups[0].to_str().unwrap(), "[BACKUP]")
                    .replace(env.instrukt_home().to_str().unwrap(), "[HOME]")
            })
            .collect()
    };
    insta::assert_json_snapshot!(normalize_notices(&first_report), @r#"
    [
      "pre-migration backup written to [BACKUP]",
      "migrated [HOME]/instrukt.yaml from schema_version 17 to 18"
    ]
    "#);
    assert_eq!(
        std::fs::read_to_string(backups[0].join("instrukt.yaml")).unwrap(),
        v17_yaml
    );

    // Persisted global config is now v18 with a 1-entry screening list, preserved disk_headroom_floor,
    // and untouched transcription.
    let migrated_text = std::fs::read_to_string(&global).unwrap();
    let migrated: serde_yaml_ng::Value = serde_yaml_ng::from_str(&migrated_text).unwrap();
    assert_eq!(migrated["schema_version"].as_u64(), Some(18));
    assert_eq!(migrated["runner"]["disk_headroom_floor"].as_u64(), Some(42));
    let list = migrated["llm"]["screening"].as_sequence().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0]["url"].as_str(),
        Some("https://legacy.example.test/v1")
    );
    assert_eq!(list[0]["model"].as_str(), Some("legacy-screener"));
    assert_eq!(list[0]["api_key"].as_str(), Some("${LEGACY_KEY}"));
    assert_eq!(list[0]["timeout"].as_u64(), Some(45));
    assert!(migrated["llm"]["transcription"].is_mapping());

    // A second install performs no second conversion and writes no new backup.
    let second = env
        .run(&home, ["install", "--module", "conversations", "--json"])
        .success();
    let second_report: serde_json::Value =
        serde_json::from_slice(&second.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(normalize_notices(&second_report), @"[]");
    let backups_after: Vec<_> = std::fs::read_dir(env.instrukt_home().join("backups"))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(backups_after.len(), 1);
    assert_eq!(std::fs::read_to_string(&global).unwrap(), migrated_text);
}

#[test]
fn upgrade_preserves_older_backups_when_self_update_bookkeeping_is_unreadable() {
    let mut env = TestEnv::new();
    let home = env.home().to_path_buf();
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        "schema_version: 4\nroles: {planner: {tier: light}}\n",
    )
    .unwrap();
    std::fs::write(
        env.instrukt_home().join("state/self-update.json"),
        b"{not valid json",
    )
    .unwrap();
    let backups = env.instrukt_home().join("backups");
    let older = backups.join("pre-migrate-20250101T000000Z");
    std::fs::create_dir_all(&older).unwrap();
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&older, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(older.join("instrukt.yaml"), "older-kept\n").unwrap();
    std::fs::set_permissions(
        older.join("instrukt.yaml"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    env.set_env("INSTRUKT_NOW", "2030-01-05T12:00:00Z");
    env.run(&home, ["install"]).success();

    assert_eq!(
        std::fs::read_to_string(older.join("instrukt.yaml")).unwrap(),
        "older-kept\n"
    );
    assert_eq!(
        std::fs::read_to_string(backups.join("pre-migrate-20300105T120000Z/agents.yaml")).unwrap(),
        "schema_version: 4\nroles: {planner: {tier: light}}\n"
    );
}

#[test]
fn feedback_only_install_is_idempotent() {
    use crate::common::nats::{NatsServer, TlsTestPki, client_with_seed};
    use instrukt_runner::feedback::{FEEDBACK_CONSUMER, FEEDBACK_STREAM};

    let key = nkeys::KeyPair::new_user();
    let seed = key.seed().unwrap();
    let cluster = NatsServer::with_authorized_keys(&[&key.public_key()]);
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(cluster.port(), "localhost");

    let mut env = TestEnv::new();
    manager(&mut env);
    env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
    env.set_env("INSTRUKT_DEVELOPMENT", "1");

    let machine = "0123456789abcdef";
    let reactions = "1111111111111111";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();

    // Reserve a port and run a real feedback-only receiver with zero adopted projects,
    // zero company homes, and no ingress.url.
    let base_yaml = format!(
        "schema_version: {}\nmodules: {{history: false}}\n{}\n  cluster: {{url: 'tls://localhost:{}'}}\nfeedback:\n  receiver:\n    enabled: true\n",
        instrukt_core::config::GLOBAL_SCHEMA_VERSION,
        env.nats_declaration().trim_end(),
        proxy.port
    );
    // Keep the cluster-authorized seed in secrets.env.
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
    let global = env.instrukt_home().join("instrukt.yaml");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        &global,
        format!("{base_yaml}ingress: {{computer: '{machine}', reactions: '{reactions}', port: {port}}}\n"),
    )
    .unwrap();
    drop(listener);
    let receiver = crate::fixtures::webhooks::Receiver::spawn_for_env(&env, port).unwrap();
    env.set_env("SERVICE_PID", &receiver.pid().to_string());

    // First install converges INSTRUKT_FEEDBACK + feedback-curator and installs the receiver unit.
    env.run(env.home(), ["install"]).success();
    let client = client_with_seed(&cluster.url, &seed);
    assert!(client.stream_info(FEEDBACK_STREAM).unwrap().is_some());
    assert!(
        client
            .consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)
            .unwrap()
            .is_some()
    );

    // Repeating install and --check is idempotent and healthy.
    env.run(env.home(), ["install"]).success();
    env.run(env.home(), ["install", "--check"]).success();

    // Receiver health probe (`PUT /hooks/inbound/feedback` -> 405) created zero messages.
    assert_eq!(
        client
            .stream_info(FEEDBACK_STREAM)
            .unwrap()
            .unwrap()
            .state
            .messages,
        0
    );
}

#[test]
fn inspection_leaves_reader_unchanged() {
    use crate::common::nats::{NatsServer, TlsTestPki, client_with_seed};
    use instrukt_runner::feedback::{FEEDBACK_CONSUMER, FEEDBACK_STREAM};

    let key = nkeys::KeyPair::new_user();
    let seed = key.seed().unwrap();
    let cluster = NatsServer::with_authorized_keys(&[&key.public_key()]);
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(cluster.port(), "localhost");

    let mut env = TestEnv::new();
    manager(&mut env);
    env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
    let machine = "0123456789abcdef";
    let reactions = "1111111111111111";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\ningress: {{computer: '{machine}', reactions: '{reactions}', port: 19991}}\nnats:\n  cluster: {{url: 'tls://localhost:{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\nfeedback:\n  receiver:\n    enabled: true\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            proxy.port
        ),
    )
    .unwrap();

    // `install --check` reports missing stream/reader without creating either.
    env.run(env.home(), ["install", "--check"]).failure();
    let client = client_with_seed(&cluster.url, &seed);
    assert!(client.stream_info(FEEDBACK_STREAM).unwrap().is_none());
    assert!(
        client
            .consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)
            .unwrap()
            .is_none()
    );
}

#[test]
fn incompatible_reader_keeps_its_position() {
    use crate::common::nats::{NatsServer, TlsTestPki, client_with_seed};
    use async_nats::jetstream::{consumer, stream};
    use instrukt_runner::feedback::{
        FEEDBACK_CONSUMER, FEEDBACK_STREAM, FEEDBACK_SUBJECT, desired_stream_config,
    };

    let key = nkeys::KeyPair::new_user();
    let seed = key.seed().unwrap();
    let cluster = NatsServer::with_authorized_keys(&[&key.public_key()]);
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(cluster.port(), "localhost");
    let client = client_with_seed(&cluster.url, &seed);

    // Pre-create compatible stream, then an incompatible durable consumer (finite max_deliver=3)
    // and advance its ack position to sequence 1.
    client.create_stream(desired_stream_config()).unwrap();
    client
        .ensure_consumer(
            FEEDBACK_STREAM,
            consumer::pull::Config {
                durable_name: Some(FEEDBACK_CONSUMER.into()),
                filter_subject: FEEDBACK_SUBJECT.into(),
                deliver_policy: consumer::DeliverPolicy::All,
                ack_policy: consumer::AckPolicy::Explicit,
                ack_wait: std::time::Duration::from_secs(3600),
                max_ack_pending: 16,
                max_deliver: 3,
                ..Default::default()
            },
        )
        .unwrap();
    client
        .publish(
            FEEDBACK_SUBJECT,
            instrukt_runner::transport::nats::message_id("seed-1"),
            br#"{"text":"already processed"}"#.to_vec(),
        )
        .unwrap();
    let msgs = client
        .fetch(FEEDBACK_STREAM, FEEDBACK_CONSUMER, 1, None)
        .unwrap();
    assert_eq!(msgs.len(), 1);
    instrukt_runner::transport::nats::acknowledge(&msgs[0], async_nats::jetstream::AckKind::Ack)
        .unwrap();
    let before = client
        .consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)
        .unwrap()
        .unwrap();
    assert_eq!(before.ack_floor.stream_sequence, 1);

    // Configure machine with feedback.receiver and run `instrukt install`: must fail
    // reporting incompatibility WITHOUT overwriting the consumer or resetting its position.
    let mut env = TestEnv::new();
    manager(&mut env);
    env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
    let machine = "0123456789abcdef";
    let reactions = "1111111111111111";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\ningress: {{computer: '{machine}', reactions: '{reactions}', port: 19992}}\nnats:\n  cluster: {{url: 'tls://localhost:{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\nfeedback:\n  receiver:\n    enabled: true\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            proxy.port
        ),
    )
    .unwrap();

    let failed = env.run(env.home(), ["install", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&failed.get_output().stdout).unwrap();
    let findings = report["findings"]
        .as_array()
        .expect("install --json findings array");
    let incompat = findings
        .get(1)
        .and_then(serde_json::Value::as_str)
        .expect("expected feedback cluster finding at index 1");
    insta::assert_snapshot!("incompatible_feedback_consumer", incompat);

    let after = client
        .consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)
        .unwrap()
        .unwrap();
    assert_eq!(after.config.max_deliver, 3);
    assert_eq!(after.ack_floor.stream_sequence, 1);
    let _ = stream::RetentionPolicy::WorkQueue;
}

#[test]
fn install_converges_local_nats_and_seed_when_feedback_cluster_fails() {
    use crate::common::nats::{NatsServer, TlsTestPki};
    use async_nats::jetstream::consumer::pull;
    use instrukt_runner::feedback::{
        FEEDBACK_STREAM, desired_consumer_config, desired_stream_config,
    };

    // Seedless fresh home with feedback.receiver enabled pointing at a cluster
    // whose pre-existing feedback consumer is incompatible: local NATS
    // convergence must still run first and mint INSTRUKT_NATS_SEED before
    // cluster convergence reports the deterministic incompatibility finding.
    let cluster = NatsServer::new();
    let admin = crate::common::nats::client(&cluster.url);
    admin.ensure_stream(desired_stream_config()).unwrap();
    let bad = pull::Config {
        max_deliver: 3,
        ..desired_consumer_config()
    };
    admin.ensure_consumer(FEEDBACK_STREAM, bad).unwrap();
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(cluster.port(), "localhost");

    let mut env = TestEnv::new();
    manager(&mut env);
    env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
    let machine = "0123456789abcdef";
    let reactions = "1111111111111111";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    let local_nats = NatsServer::new();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\ningress: {{computer: '{machine}', reactions: '{reactions}', port: 19995}}\nnats:\n  local: {{url: '{}', owned: false}}\n  cluster: {{url: 'tls://localhost:{}'}}\nfeedback:\n  receiver:\n    enabled: true\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            local_nats.url,
            proxy.port
        ),
    )
    .unwrap();

    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    assert!(
        !home.secrets_file().exists(),
        "precondition: fresh home starts with no secrets.env / INSTRUKT_NATS_SEED"
    );

    let failed = env.run(env.home(), ["install", "--json"]).failure();
    let report: serde_json::Value = serde_json::from_slice(&failed.get_output().stdout).unwrap();
    let resources = report["resources"]
        .as_array()
        .expect("install --json resources array");
    assert!(
        resources.iter().any(|r| r["name"].as_str() == Some("nats")
            && r["disposition"].as_str() == Some("externally_supplied")),
        "expected local NATS convergence resource even when cluster fails: {report}"
    );
    let findings = report["findings"]
        .as_array()
        .expect("install --json findings array");
    let nats_finding = findings
        .first()
        .and_then(serde_json::Value::as_str)
        .expect("expected NATS incompatibility finding");
    insta::assert_snapshot!(
        nats_finding,
        @"nats: existing feedback stream/consumer is incompatible (consumer feedback-curator max_deliver is 3, expected unlimited (-1)); resolve manually without resetting cursor"
    );
    let global = instrukt_core::config::Configuration::load_global(&home).unwrap();
    assert!(
        global.nats_seed().is_ok(),
        "local NATS convergence must have generated INSTRUKT_NATS_SEED even though feedback cluster convergence failed"
    );
}

#[test]
fn removing_feedback_preserves_other_receiver_demand() {
    use crate::common::nats::{NatsServer, TlsTestPki};

    let key = nkeys::KeyPair::new_user();
    let seed = key.seed().unwrap();
    let cluster = NatsServer::with_authorized_keys(&[&key.public_key()]);
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(cluster.port(), "localhost");

    let mut env = TestEnv::new();
    manager(&mut env);
    env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
    env.set_env("INSTRUKT_DEVELOPMENT", "1");

    let machine = "0123456789abcdef";
    let reactions = "1111111111111111";
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(
        env.instrukt_home().join("state/machine-id"),
        format!("{machine}\n"),
    )
    .unwrap();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();

    // Start receiver serving BOTH sign-in (ingress.url) AND feedback.receiver.
    let base_nats = format!(
        "schema_version: {}\nmodules: {{history: false}}\n{}\n  cluster: {{url: 'tls://localhost:{}'}}\n",
        instrukt_core::config::GLOBAL_SCHEMA_VERSION,
        env.nats_declaration().trim_end(),
        proxy.port
    );
    // Keep same seed in secrets.env as authorized on cluster.
    instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
    let global = env.instrukt_home().join("instrukt.yaml");
    std::fs::write(
        &global,
        format!("{base_nats}feedback:\n  receiver:\n    enabled: true\n"),
    )
    .unwrap();

    let receiver =
        crate::fixtures::webhooks::Receiver::start_sign_in_only_ingress(&env, machine, reactions);
    env.set_env("SERVICE_PID", &receiver.pid().to_string());
    env.run(env.home(), ["install"]).success();

    let unit = if cfg!(target_os = "macos") {
        env.home()
            .join("Library/LaunchAgents")
            .join(env.service_name(&format!("ai.instrukt.webhooks-{}.plist", receiver.port())))
    } else {
        env.home()
            .join(".config/systemd/user")
            .join(env.service_name(&format!("instrukt-webhooks-{}.socket", receiver.port())))
    };
    assert!(unit.is_file());

    // Disable feedback.receiver while keeping ingress.url: receiver unit stays installed.
    std::fs::write(
        &global,
        format!(
            "{base_nats}ingress: {{computer: '{machine}', reactions: '{reactions}', port: {}, url: 'http://127.0.0.1:{}'}}\nfeedback:\n  receiver:\n    enabled: false\n",
            receiver.port(),
            receiver.port()
        ),
    )
    .unwrap();
    env.run(env.home(), ["install"]).success();
    assert!(
        unit.is_file(),
        "removing feedback must keep receiver unit demanded by ingress.url"
    );
    env.run(env.home(), ["install", "--check"]).success();
}
