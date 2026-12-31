//! `project/instrukt/spec/feature/runner/task-timing`: `instrukt
//! install` registers the generic wake-up — `instrukt tick` every minute —
//! with the machine's scheduler, and the wake-up it registers is what
//! `instrukt ticks status` then reports.
//!
//! The scheduler's own commands (`launchctl`, `systemctl`, `crontab`) are
//! recording stubs the test puts first on `PATH`; the registration file
//! lands in the temporary home. Nothing reaches the real scheduler.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::flavor;
use crate::fixtures::work;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use common::TestEnv;
use flavor::Tracked;

/// Stands in for each scheduler's command under that command's name: it
/// records its calls and the registered units beside itself. The text names no
/// folder, so it is the same in every test: macOS assesses a program whose text
/// it has not seen before running it.
const SCHEDULER: &str = r##"#!/bin/sh
dir=${0%/*}
name=${0##*/}
unit_named() { u=${1##*/}; printf '%s' "${u%.plist}"; }
last() { for a in "$@"; do u=$a; done; printf '%s' "$u"; }
case "$name $*" in
  "$name --user show --property=UnitPath --value")
    echo 'systemctl --user show --property=UnitPath --value' >> "$dir/calls"
    printf '"%s"\n' "$SYSTEMD_UNIT_PATH"
    exit 0 ;;
  "launchctl list")
    printf 'PID\tStatus\tLabel\n'
    for p in "$dir"/unit-*; do
      [ -f "$p" ] && printf '%s\t0\t%s\n' "$SERVICE_PID" "${p##*/unit-}"
    done
    exit 0 ;;
esac
case "$name ${1:-} ${2:-}" in
  "systemctl "*" list-units")
    for p in "$dir"/unit-*; do
      [ -f "$p" ] && printf '%s loaded active running\n' "${p##*/unit-}"
    done
    exit 0 ;;
  "systemctl "*" show")
    [ -f "$dir/unit-$3" ] && loaded=1 || loaded=
    case "${4:-}" in
      --property=LoadState) [ "$loaded" ] && echo loaded || echo not-found; exit 0 ;;
      --property=MainPID) [ "$loaded" ] && echo "$SERVICE_PID" || echo 0; exit 0 ;;
    esac ;;
  "systemctl "*" is-active") [ -f "$dir/unit-$3" ]; exit $? ;;
  "systemctl "*" enable") touch "$dir/unit-$(last "$@")" ;;
  "systemctl "*" disable") rm -f "$dir/unit-$(last "$@")" ;;
  "launchctl list "*) [ -f "$dir/unit-$2" ]; exit $? ;;
  "launchctl load "*) touch "$dir/unit-$(unit_named "${3:-$2}")" ;;
  "launchctl unload "*) rm -f "$dir/unit-$(unit_named "$2")" ;;
esac
echo "$name${*:+ $*}" >> "$dir/calls"
case "$name ${1:-}" in
  "crontab -") cat > "$dir/crontab" ;;
  "crontab -l") cat "$dir/crontab" 2>/dev/null || exit 1 ;;
esac
"##;

/// Recording stand-ins for the schedulers' commands, in `<test>/registrar`.
fn registrar_stubs(env: &mut TestEnv) -> PathBuf {
    env.remove_env("INSTRUKT_CRONTAB_FILE");
    env.set_env("SERVICE_PID", &std::process::id().to_string());
    let dir = env.path("registrar");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["launchctl", "systemctl", "crontab"] {
        let path = dir.join(name);
        std::fs::write(&path, SCHEDULER).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The user's systemd manager starts at boot without a login.
    let loginctl = dir.join("loginctl");
    std::fs::write(
        &loginctl,
        "#!/bin/sh\nif [ \"$1\" = show-user ]; then echo yes; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&loginctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The developer is signed in to GitHub's CLI; the scheduler's wake-up
    // carries no token of its own.
    let gh = dir.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\nif [ \"$1 $2\" = \"auth token\" ]; then echo test-token; else exit 1; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let pin = include_str!("../../../instrukt-blueprint/graphify.version").trim();
    let uv = dir.join("uv");
    std::fs::write(
        &uv,
        format!(
            r#"#!/bin/sh
set -eu
mkdir -p "$UV_TOOL_DIR/graphifyy" "$UV_TOOL_BIN_DIR"
cat > "$UV_TOOL_BIN_DIR/graphify" <<'TOOL'
#!/bin/sh
echo 'graphify {pin}'
TOOL
chmod +x "$UV_TOOL_BIN_DIR/graphify"
"#
        ),
    )
    .unwrap();
    std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    dir
}

/// What the registration runs, with the environment it declares.
struct Registered {
    program: Vec<String>,
    env: Vec<(String, String)>,
}

fn between<'t>(text: &'t str, open: &str, close: &str) -> Vec<&'t str> {
    text.split(open)
        .skip(1)
        .filter_map(|part| part.split_once(close).map(|(inner, _)| inner))
        .collect()
}

#[cfg(target_os = "macos")]
fn registered(env: &TestEnv, calls: &str) -> Registered {
    let plist_path = env
        .home()
        .join("Library/LaunchAgents")
        .join(env.service_name("ai.instrukt.tick.plist"));
    let runner_plist_path = env
        .home()
        .join("Library/LaunchAgents")
        .join(env.service_name("ai.instrukt.runner.plist"));
    let plist = std::fs::read_to_string(&plist_path).unwrap();
    insta::assert_snapshot!(
        calls
            .replace(plist_path.to_str().unwrap(), "<plist>")
            .replace(runner_plist_path.to_str().unwrap(), "<runner-plist>"),
        @r"
    crontab -l
    crontab -l
    crontab -l
    launchctl load -w <runner-plist>
    crontab -l
    launchctl unload <plist>
    launchctl load -w <plist>
    "
    );
    let interval: u32 = between(&plist, "<key>StartInterval</key>", "</integer>")[0]
        .trim()
        .trim_start_matches("<integer>")
        .parse()
        .unwrap();
    assert_eq!(interval, 60, "every minute");
    let arguments = between(&plist, "<key>ProgramArguments</key>", "</array>")[0];
    let program = between(arguments, "<string>", "</string>")
        .into_iter()
        .map(str::to_owned)
        .collect();
    let variables = between(&plist, "<key>EnvironmentVariables</key>", "</dict>")[0];
    let keys = between(variables, "<key>", "</key>");
    let values = between(variables, "<string>", "</string>");
    Registered {
        program,
        env: keys
            .into_iter()
            .zip(values)
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }
}

#[cfg(not(target_os = "macos"))]
fn registered(env: &TestEnv, calls: &str) -> Registered {
    let mut unit_path_seen = false;
    let registration = calls
        .lines()
        .filter(|line| {
            if *line == "systemctl --user show --property=UnitPath --value" {
                let first = !unit_path_seen;
                unit_path_seen = true;
                first
            } else {
                *line != "crontab -l"
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(registration, @r"
    systemctl --user show --property=UnitPath --value
    systemctl --user daemon-reload
    systemctl --user enable --now instrukt-runner-[HOME].service
    systemctl --user daemon-reload
    systemctl --user enable --now instrukt-tick-[HOME].timer
    ");
    let units = env.home().join(".config/systemd/user");
    let timer =
        std::fs::read_to_string(units.join(env.service_name("instrukt-tick.timer"))).unwrap();
    let on_calendar = between(&timer, "OnCalendar=", "\n")[0];
    insta::assert_snapshot!(on_calendar, @"*-*-* *:*:00");
    let service =
        std::fs::read_to_string(units.join(env.service_name("instrukt-tick.service"))).unwrap();
    let exec = between(&service, "ExecStart=", "\n")[0];
    let (program, rest) = exec[1..].split_once('"').unwrap();
    Registered {
        program: std::iter::once(program.to_owned())
            .chain(rest.split_whitespace().map(str::to_owned))
            .collect(),
        env: service
            .lines()
            .filter_map(|line| line.strip_prefix("Environment="))
            .map(|value| {
                let assignment = if value.starts_with('"') {
                    serde_json::from_str::<String>(value).unwrap()
                } else {
                    value.to_owned()
                };
                let (key, value) = assignment.split_once('=').unwrap();
                (key.to_owned(), value.to_owned())
            })
            .collect(),
    }
}

/// Fires the registered wake-up as the scheduler would at `at`: its
/// program, in the environment it declares, with the clock at `at`.
fn run_registered(env: &TestEnv, registered: &Registered, cwd: &Path, at: &str) {
    if let Some((_, home)) = registered
        .env
        .iter()
        .find(|(key, _)| key == "INSTRUKT_HOME")
    {
        common::github::sync_auth_clock(Path::new(home).parent().unwrap(), Some(at));
    }
    let (program, args) = registered.program.split_first().unwrap();
    let output = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(registered.env.iter().map(|(k, v)| (k, v)))
        .env(
            instrukt_core::fsx::FENCE_VARIABLE,
            env.injected(instrukt_core::fsx::FENCE_VARIABLE).unwrap(),
        )
        .env(
            "GIT_CONFIG_GLOBAL",
            env.injected("GIT_CONFIG_GLOBAL").unwrap(),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("INSTRUKT_NOW", at)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the registered wake-up failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Redacts dynamic todo identity from an addressed task wake while preserving
/// the deterministic occurrence timestamp and approved plan digest.
fn redact_wake(project: &Tracked, slug: &str, text: &str) -> String {
    let shown: serde_json::Value =
        serde_json::from_str(&project.todo(["show", slug, "--json"])).unwrap();
    let id = shown["record"]["id"].as_str().unwrap();
    text.replace(id, "<todo-id>")
}

fn stalled_attention_count(project: &Tracked, slug: &str) -> usize {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let mut stmt = db
        .prepare("SELECT payload FROM events WHERE name='runner.attention.execution_stalled'")
        .unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str::<serde_json::Value>(&row.unwrap()).unwrap())
        .filter(|payload| payload["todo"] == slug)
        .count()
}

fn task_firing_occurrences(project: &Tracked, slug: &str) -> Vec<String> {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let mut stmt = db
        .prepare(
            "SELECT s.fact, s.evidence FROM stamps s JOIN todos t ON t.id = s.todo_id WHERE t.slug = ?1 ORDER BY s.sequence",
        )
        .unwrap();
    stmt.query_map([slug], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })
    .unwrap()
    .filter_map(|row| {
        let (fact, evidence) = row.unwrap();
        if fact != "task_firing_started" {
            return None;
        }
        let payload: serde_json::Value = serde_json::from_str(&evidence).unwrap();
        Some(payload["occurrence"].as_str().unwrap().to_owned())
    })
    .collect()
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT3
#[test]
fn the_installed_wake_up_runs_due_work_under_its_missed_run_policy() {
    let mut project = Tracked::new(true);
    let stubs = registrar_stubs(&mut project.env);
    let preparer = project.authorized_task(
        "quarter-hourly-sync",
        "cron:*/15 * * * *",
        &["--catch-up", "once"],
    );

    let config_file = project.env.instrukt_home().join("instrukt.yaml");
    let config = std::fs::read_to_string(&config_file).unwrap();
    let mut settings: serde_yaml_ng::Value = serde_yaml_ng::from_str(&config).unwrap();
    settings["modules"]["history"] = false.into();
    std::fs::write(&config_file, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    crate::common::t3_readiness::update(&project.env, |snapshot| {
        if let Some(providers) = snapshot.get_mut("providers").and_then(|v| v.as_array_mut()) {
            providers.retain(|p| {
                !matches!(
                    p.get("driver").and_then(|d| d.as_str()),
                    Some("antigravity" | "cursor" | "grok")
                )
            });
        }
    });
    project.env.run(project.env.home(), ["install"]).success();
    let calls = std::fs::read_to_string(stubs.join("calls")).unwrap();
    let registered = registered(&project.env, &calls);

    // The scheduler fires the registered wake-up with nobody at a runner:
    // at 09:05 nothing is due (only the standing `integrator` published by
    // `instrukt install` may start once for the todos project); the computer
    // is then off until 11:05, past several occurrences, and one catch-up run
    // wakes the preparer in place without starting another session.
    run_registered(
        &project.env,
        &registered,
        project.env.home(),
        "2030-01-06T09:05:00Z",
    );
    let started_after_early = project.rt.started_count();
    assert!(
        project
            .rt
            .calls()
            .iter()
            .filter(|call| call.starts_with("thread start "))
            .all(|call| call.contains("A developer conversation.")
                || call.contains("--title integrator")),
        "unexpected thread start at 09:05: {:?}",
        project.rt.calls()
    );
    assert_eq!(project.rt.sent_count(&preparer), 0);
    run_registered(
        &project.env,
        &registered,
        project.env.home(),
        "2030-01-06T11:05:00Z",
    );
    assert_eq!(
        project.rt.started_count(),
        started_after_early,
        "{:?}",
        project.rt.calls()
    );
    assert_eq!(project.rt.sent_count(&preparer), 1);
    insta::assert_snapshot!(
        "installed-catch-up",
        redact_wake(
            &project,
            "quarter-hourly-sync",
            &project.rt.sent(&preparer, 1),
        )
    );
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT1
#[test]
fn an_authorized_task_is_dispatched_when_a_wake_up_arrives_at_its_time() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("weekly-status", "2030-01-06T09:00:00Z", &[]);

    // The wake-up at its time wakes the preparing conversation in place.
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 1);
    insta::assert_snapshot!(
        "task-dispatched",
        redact_wake(&project, "weekly-status", &project.rt.sent(&preparer, 1))
    );
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT2
#[test]
fn a_wake_up_after_an_outage_respects_each_tasks_missed_run_policy() {
    let mut project = Tracked::new(true);
    let sync_preparer = project.authorized_task(
        "quarter-hourly-sync",
        "cron:*/15 * * * *",
        &["--catch-up", "once"],
    );
    let refresh_preparer = project.authorized_task(
        "quarter-hourly-refresh",
        "cron:*/15 * * * *",
        &["--catch-up", "skip"],
    );
    project.tick_at("2030-01-06T09:05:00Z");
    assert_eq!(project.rt.started_count(), 2, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&sync_preparer), 0);
    assert_eq!(project.rt.sent_count(&refresh_preparer), 0);

    // Both tasks miss the same occurrences before the computer wakes again.
    project.tick_at("2030-01-06T11:05:00Z");
    assert_eq!(project.rt.started_count(), 2, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&sync_preparer), 1);
    assert_eq!(project.rt.sent_count(&refresh_preparer), 0);
    insta::assert_snapshot!(
        "missed-run-policy",
        redact_wake(
            &project,
            "quarter-hourly-sync",
            &project.rt.sent(&sync_preparer, 1),
        )
    );
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT4
#[test]
fn a_recurring_task_continues_after_success_and_holds_after_an_error() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("quarter-hourly-sync", "cron:*/15 * * * *", &[]);

    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 1);
    project.todo_in_session(
        &preparer,
        ["stamp", "quarter-hourly-sync", "--task-outcome", "success"],
    );
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T09:02:00Z");

    // Success: the next occurrence wakes the same conversation when its time arrives.
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 2);
    insta::assert_snapshot!(
        "next-occurrence",
        redact_wake(
            &project,
            "quarter-hourly-sync",
            &project.rt.sent(&preparer, 2),
        )
    );

    // An error needing the developer's judgment: held and notified against that session.
    project.todo_in_session(
        &preparer,
        [
            "stamp",
            "quarter-hourly-sync",
            "--task-outcome",
            "error",
            "--reason",
            "the sync target refused our credentials",
        ],
    );
    project.rt.set_status(&preparer, "ended failed");
    project.tick_at("2030-01-06T09:30:20Z");
    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id(&preparer))]
    );
    insta::assert_snapshot!(
        "held-after-error",
        work::redact(&project.todo(["show", "quarter-hourly-sync"]))
    );

    // Neither the occurrence due then nor a later one runs until the
    // developer resolves it.
    project.tick_at("2030-01-06T09:45:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 2);
    assert_eq!(project.rt.notifications().len(), 1);
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT5
#[test]
fn a_lost_task_start_reply_recovers_its_original_occurrence_before_later_firings() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("recover-task", "cron:*/15 * * * *", &[]);
    // Lose the addressed delivery reply right after the runtime records the
    // message and its command receipt, crashing the runner process before it
    // can commit acceptance or the start stamp.
    project.rt.fake().flag("die-after-send", true);
    project.env.set_env("INSTRUKT_NOW", "2030-01-06T09:00:20Z");
    let _ = project.env.run(project.env.home(), ["tick"]);
    project.env.remove_env("INSTRUKT_NOW");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        project.rt.sent_count(&preparer),
        1,
        "exactly one addressed turn was delivered before reply loss"
    );

    // Restart with a later occurrence due: reconcile the original 09:00:00Z
    // receipt in place without sending a second turn or advancing to 09:15:00Z.
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        project.rt.sent_count(&preparer),
        1,
        "recovery must not send a second execution"
    );
    assert_eq!(
        task_firing_occurrences(&project, "recover-task"),
        vec!["2030-01-06T09:00:00Z"],
        "recovery must reconcile only the original 09:00:00Z occurrence"
    );
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT7
#[test]
fn an_approved_unscheduled_task_wakes_its_settled_preparer_once() {
    let mut project = Tracked::new(true);
    let slug = "unscheduled-report";
    let preparer = project.authorized_task_in(slug, None, &[]);

    // First eligible pickup wakes the settled preparing conversation in place.
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 1);
    insta::assert_snapshot!(
        redact_wake(&project, slug, &project.rt.sent(&preparer, 1)),
        @"
    [Instrukt Assignment]
    Run `instrukt docs get acme/procedure/prepare-task --closure` and execute that procedure.

    slug: unscheduled-report
    $ARGUMENTS: unscheduled-report

    todo_id: <todo-id>
    task_plan_digest: sha256:ea2018b44012c8e7c174993bf8a8fc21a469c5cbc8f628ff432fad2beaa6d62e
    task_plan_sequence: 2
    occurrence: 2030-01-06T09:00:20Z
    [/Instrukt Assignment]
    "
    );
    let shown: serde_json::Value =
        serde_json::from_str(&project.todo(["show", slug, "--json"])).unwrap();
    assert_eq!(
        shown["ledger"]["claim_session"].as_str(),
        Some(format!("t3:{preparer}").as_str())
    );
    assert_eq!(
        task_firing_occurrences(&project, slug),
        vec!["2030-01-06T09:00:20Z"]
    );

    let todo_id = shown["record"]["id"].as_str().unwrap().to_owned();
    let delivered_ref = format!("{slug}@{todo_id}");
    // Recording success from the active Task session delivers the one-off task
    // with no repository commit, and the same session resolves after release too.
    project.todo_in_session(&preparer, ["stamp", slug, "--task-outcome", "success"]);
    let delivered: serde_json::Value = serde_json::from_str(
        &project.todo_in_session(&preparer, ["show", &delivered_ref, "--json"]),
    )
    .unwrap();
    assert_eq!(delivered["record"]["status"], "delivered");
    assert!(delivered["ledger"]["delivery_commit"].is_null());
    assert_eq!(delivered["ledger"]["claimed"], false);

    // Further wake-ups leave the delivered task alone.
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T09:05:00Z");
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT6
#[test]
fn recurring_occurrences_move_with_the_computers_current_timezone() {
    let cron = instrukt_runner::timing::CronSpec::parse("0 9 * * *").unwrap();
    let instant: jiff::Timestamp = "2030-07-01T07:00:00Z".parse().unwrap();
    assert!(cron.matches(
        instant,
        &jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap()
    ));
    assert!(!cron.matches(instant, &jiff::tz::TimeZone::UTC));
    let winter: jiff::Timestamp = "2030-01-01T08:00:00Z".parse().unwrap();
    assert!(cron.matches(
        winter,
        &jiff::tz::TimeZone::get("Europe/Amsterdam").unwrap()
    ));
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT8
#[test]
fn company_scheduled_procedures_evaluate_in_company_timezone_independently_of_todos() {
    let mut env = TestEnv::new();
    // Pin host timezone to UTC so the Europe/Amsterdam company schedule strictly proves
    // company-timezone evaluation even on machines whose local zone is Europe/Amsterdam.
    env.set_env("TZ", "UTC");
    let here = env.path("");
    let nats = crate::common::nats::NatsServer::new();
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

    // A configured procedure, and one whose own default schedule nobody
    // configured.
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
    for (name, default) in [("daily-check", "0 9 * * *"), ("advisory-only", "* * * * *")] {
        let schedule = format!("default_schedule: '{default}'\n");
        domain_repo.write(
            &format!("docs/domain/erpnext/procedure/{name}.md"),
            &documented::snippet("procedure", name, "A routine.", &schedule, &[], "Check.\n"),
        );
    }
    domain_repo.commit("seed domain");
    env.run(domain_repo.path(), ["sync"]).success();

    // The company keeps no todos and lives in another timezone. Three
    // entries share one schedule and differ in their policy or state.
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company_dir).unwrap();
    std::fs::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let entry = |name: &str, rest: &str| {
        format!(
            "  {name}:\n    procedure: erpnext/procedure/daily-check\n    schedule: '0 9 * * *'\n{rest}"
        )
    };
    std::fs::write(
        company_dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\ntimezone: Europe/Amsterdam\nprocedures:\n{}{}{}  event-only:\n    procedure: erpnext/procedure/advisory-only\n    subscriptions: [erpnext.invoice.*]\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION,
            entry("caught-up", "    catch_up: once\n"),
            entry("skipped", "    catch_up: skip\n"),
            entry("paused", "    enabled: false\n"),
        ),
    )
    .unwrap();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&company_dir, ["add", "company.yaml", "instrukt.yaml"]);
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

    let due_after_wake_at = |env: &mut TestEnv, instant: &str| -> Vec<(String, String, bool)> {
        env.set_env("INSTRUKT_NOW", instant);
        env.run(&here, ["tick"]).success();
        let db = instrukt_core::state_db::rusqlite::Connection::open(
            env.instrukt_home().join("state/instrukt.db"),
        )
        .unwrap();
        let mut stmt = db
            .prepare(
                "SELECT json_extract(payload, '$.entry_key'),
                        json_extract(payload, '$.occurrence'),
                        json_extract(payload, '$.catch_up')
                 FROM events
                 WHERE name = 'runner.company_procedure_due'
                 ORDER BY 2, 1",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? != 0))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    let due = |entry: &str, occurrence: &str, catch_up: bool| {
        (entry.to_owned(), occurrence.to_owned(), catch_up)
    };

    // 09:00 in Amsterdam is 08:00 UTC in winter: each entry that is on.
    let on_time = [
        due("caught-up", "2030-01-05T08:00:00Z", false),
        due("skipped", "2030-01-05T08:00:00Z", false),
    ];
    assert_eq!(due_after_wake_at(&mut env, "2030-01-05T08:00:15Z"), on_time);

    // Three occurrences were missed: the latest is caught up once, where the
    // entry's policy says so.
    let mut after = on_time.to_vec();
    after.push(due("caught-up", "2030-01-08T08:00:00Z", true));
    assert_eq!(due_after_wake_at(&mut env, "2030-01-08T12:00:00Z"), after);
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT9
#[test]
fn a_delivered_todo_owner_runs_its_prepared_scheduled_task_and_live_conflicts_surface_attention() {
    let mut project = Tracked::new(true);

    // 1. Runner dispatches a change todo and binds its todo-owner conversation.
    project.todo([
        "create",
        "build-pipeline",
        "Build the maintenance pipeline.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.tick_at("2030-01-06T08:00:00Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    let owner = project.rt.native_id("s1");

    // 2. While `build-pipeline` is still active, that same conversation directly
    //    writes and approves two tasks: one immediately due (which must fail
    //    reservation and surface runner attention because `build-pipeline` is
    //    still live) and one gated on `build-pipeline` delivery.
    project.todo_as(
        &owner,
        [
            "create",
            "live-conflict-task",
            "Should refuse while todo-owner holds an active todo.",
            "--kind",
            "task",
            "--schedule",
            "2030-01-06T08:10:00Z",
            "--approved",
        ],
    );
    project.todo_as(
        &owner,
        [
            "artifacts",
            "write",
            "live-conflict-task",
            "task-plan",
            "Run while conflicting.",
        ],
    );
    project.todo([
        "stamp",
        "live-conflict-task",
        "--task-approved",
        "--by",
        "human",
    ]);

    project.todo_as(
        &owner,
        [
            "create",
            "nightly-round",
            "Run nightly image maintenance.",
            "--kind",
            "task",
            "--schedule",
            "cron:*/15 * * * *",
            "--catch-up",
            "once",
            "--after",
            "build-pipeline",
            "--approved",
        ],
    );
    project.todo_as(
        &owner,
        [
            "artifacts",
            "write",
            "nightly-round",
            "task-plan",
            "Check updates and verify rollout.",
        ],
    );
    project.todo_as(
        &owner,
        ["stamp", "nightly-round", "--task-approved", "--by", "human"],
    );

    // Due while `build-pipeline` is still active: reservation is refused and
    // surfaces runner.attention.execution_stalled rather than failing silently.
    project.tick_at("2030-01-06T08:10:20Z");
    assert_eq!(project.rt.sent_count(&owner), 0);
    assert_eq!(
        stalled_attention_count(&project, "live-conflict-task"),
        1,
        "refused task reservation must surface runner.attention.execution_stalled"
    );
    project.todo(["remove", "live-conflict-task"]);

    // 3. Unclaim and deliver `build-pipeline`, keeping its retained todo-owner:1
    //    binding in state/instrukt.db, and settle the owner conversation.
    project.todo_as(&owner, ["update", "build-pipeline", "--unclaim"]);
    let head = project.env.git(project.repo.path(), ["rev-parse", "HEAD"]);
    project.todo(["deliver", "build-pipeline", "--commit", head.trim()]);
    project.rt.fake().settle_at(&owner, "2030-01-06T08:12:00Z");

    // 4. First catch-up occurrence wakes the former todo-owner in place without
    //    starting another thread, and the session stamps the outcome cleanly.
    project.tick_at("2030-01-06T08:32:00Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&owner), 1);
    assert_eq!(
        task_firing_occurrences(&project, "nightly-round"),
        vec!["2030-01-06T08:30:00Z"]
    );
    assert_eq!(stalled_attention_count(&project, "nightly-round"), 0);

    project.todo_in_session(
        &owner,
        ["stamp", "nightly-round", "--task-outcome", "success"],
    );
    // Between occurrences, the session still resolves cleanly without conflict.
    let between: serde_json::Value =
        serde_json::from_str(&project.todo_in_session(&owner, ["show", "nightly-round", "--json"]))
            .unwrap();
    assert_eq!(between["record"]["status"], "active");
    assert_eq!(between["ledger"]["claimed"], false);

    // 5. Subsequent due occurrence wakes the same conversation again and succeeds.
    project.rt.fake().settle_at(&owner, "2030-01-06T08:35:00Z");
    project.tick_at("2030-01-06T08:47:00Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&owner), 2);
    assert_eq!(
        task_firing_occurrences(&project, "nightly-round"),
        vec!["2030-01-06T08:30:00Z", "2030-01-06T08:45:00Z"]
    );
    project.todo_in_session(
        &owner,
        ["stamp", "nightly-round", "--task-outcome", "success"],
    );
}
