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
use crate::fixtures::flavor;
use crate::fixtures::work;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::TestEnv;
use flavor::Tracked;

/// Recording stand-ins for the schedulers' commands, in `<test>/registrar`.
fn registrar_stubs(env: &mut TestEnv) -> PathBuf {
    env.remove_env("INSTRUKT_CRONTAB_FILE");
    env.set_env("SERVICE_PID", &std::process::id().to_string());
    let dir = env.path("registrar");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("calls");
    for name in ["launchctl", "systemctl", "crontab"] {
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$*\" = \"--user show --property=UnitPath --value\" ]; then printf 'systemctl --user show --property=UnitPath --value\\n' >> '{log}'; printf '\"%s\"\\n' \"$SYSTEMD_UNIT_PATH\"; exit 0; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = list-units ]; then for p in '{dir}'/unit-*; do [ -f \"$p\" ] || continue; printf '%s loaded active running\\n' \"${{p##*/unit-}}\"; done; exit 0; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = show ] && [ \"${{4:-}}\" = --property=LoadState ]; then if [ -f '{dir}/unit-'\"$3\" ]; then echo loaded; else echo not-found; fi; exit 0; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = show ] && [ \"${{4:-}}\" = --property=MainPID ]; then if [ -f '{dir}/unit-'\"$3\" ]; then echo \"$SERVICE_PID\"; else echo 0; fi; exit 0; fi\n\
             if [ \"{name}\" = launchctl ] && [ \"$*\" = list ]; then printf 'PID\\tStatus\\tLabel\\n'; for p in '{dir}'/unit-*; do [ -f \"$p\" ] || continue; printf '%s\\t0\\t%s\\n' \"$SERVICE_PID\" \"${{p##*/unit-}}\"; done; exit 0; fi\n\
             if [ \"{name}\" = launchctl ] && [ \"${{1:-}}\" = list ]; then [ -f '{dir}/unit-'\"$2\" ]; exit $?; fi\n\
             if [ \"{name}\" = launchctl ] && [ \"${{1:-}}\" = load ]; then u=\"${{3:-$2}}\"; u=\"${{u##*/}}\"; u=\"${{u%.plist}}\"; touch '{dir}/unit-'\"$u\"; fi\n\
             if [ \"{name}\" = launchctl ] && [ \"${{1:-}}\" = unload ]; then u=\"$2\"; u=\"${{u##*/}}\"; u=\"${{u%.plist}}\"; rm -f '{dir}/unit-'\"$u\"; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = is-active ]; then [ -f '{dir}/unit-'\"$3\" ]; exit $?; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = enable ]; then for a in \"$@\"; do u=\"$a\"; done; touch '{dir}/unit-'\"$u\"; fi\n\
             if [ \"{name}\" = systemctl ] && [ \"${{2:-}}\" = disable ]; then for a in \"$@\"; do u=\"$a\"; done; rm -f '{dir}/unit-'\"$u\"; fi\n\
             printf '%s' \"{name}\" >> '{log}'\n\
             for a in \"$@\"; do printf ' %s' \"$a\" >> '{log}'; done\n\
             echo >> '{log}'\n\
             if [ \"{name}\" = crontab ] && [ \"${{1:-}}\" = - ]; then cat > '{dir}/crontab'; fi\n\
             if [ \"{name}\" = crontab ] && [ \"${{1:-}}\" = -l ]; then cat '{dir}/crontab' 2>/dev/null || exit 1; fi\n",
            log = log.display(),
            dir = dir.display(),
        );
        let path = dir.join(name);
        std::fs::write(&path, script).unwrap();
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

    // A wake-up before its time leaves the task alone.
    let early = project.tick_at("2030-01-06T08:59:20Z");
    insta::assert_snapshot!(
        String::from_utf8_lossy(&early.get_output().stderr),
        @"instrukt: clock overridden to 2030-01-06T08:59:20Z"
    );
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 0);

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
    project.tick_at("2030-01-06T09:16:20Z");
    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id(&preparer))]
    );
    insta::assert_snapshot!(
        "held-after-error",
        work::redact(&project.todo(["show", "quarter-hourly-sync"]))
    );

    // No further occurrence runs until the developer resolves it.
    project.tick_at("2030-01-06T09:30:20Z");
    project.tick_at("2030-01-06T09:45:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 2);
    assert_eq!(project.rt.notifications().len(), 1);
}

#[test]
fn a_task_failure_committed_before_interrupted_reflection_is_notified_on_the_next_tick() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("quarter-hourly-sync", "cron:*/15 * * * *", &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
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

    // The first new revision is the automatic hold. Keep GitHub's answer
    // to its issue update pending so the runner cannot proceed beyond local
    // commit/reflection.
    let pause = project.github.pause_once("PATCH", "/issues/1").unwrap();
    project.env.set_env("INSTRUKT_NOW", "2030-01-06T09:01:20Z");
    let tick = crate::fixtures::conversing::Running::spawn(
        project
            .env
            .instrukt_process(project.env.home())
            .arg("tick")
            .env("INSTRUKT_NOW", "2030-01-06T09:01:20Z")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let reached = pause.wait_until_received(Duration::from_secs(30));
    drop(tick);
    drop(pause);
    assert!(reached, "the runner never reached hold reflection");

    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id(&preparer))]
    );
    project.tick_at("2030-01-06T09:30:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(project.rt.sent_count(&preparer), 1);
    assert_eq!(project.rt.notifications().len(), 1);
}

#[test]
fn a_finished_run_repeating_its_outcome_is_refused_and_leaves_the_next_runs_claim() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("quarter-hourly-sync", "cron:*/15 * * * *", &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    project.todo_in_session(
        &preparer,
        [
            "stamp",
            "quarter-hourly-sync",
            "--task-outcome",
            "success",
            "--occurrence",
            "2030-01-06T09:00:00Z",
        ],
    );
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T09:02:00Z");
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 2);

    project.env.set_env("T3CODE_THREAD_ID", &preparer);
    let repeated = project
        .env
        .instrukt(project.repo.path())
        .args([
            "todo",
            "stamp",
            "quarter-hourly-sync",
            "--task-outcome",
            "success",
            "--occurrence",
            "2030-01-06T09:00:00Z",
        ])
        .assert()
        .failure();
    project.env.remove_env("T3CODE_THREAD_ID");

    insta::assert_snapshot!(
        "stale-outcome",
        String::from_utf8_lossy(&repeated.get_output().stderr)
    );
    // The second run still holds its claim and is still running: the next occurrence waits.
    project.tick_at("2030-01-06T09:30:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 2);
}

#[test]
fn a_replayed_start_of_a_finished_run_is_refused_and_leaves_the_current_run() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("quarter-hourly-sync", "cron:*/15 * * * *", &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    project.todo_in_session(
        &preparer,
        ["stamp", "quarter-hourly-sync", "--task-outcome", "success"],
    );
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T09:02:00Z");
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 2);
    let before = project.todo(["show", "quarter-hourly-sync"]);

    // The same preparing session replays its start of the earlier finished occurrence.
    project.env.set_env("T3CODE_THREAD_ID", &preparer);
    let replayed = project
        .env
        .instrukt(project.repo.path())
        .args([
            "todo",
            "stamp",
            "quarter-hourly-sync",
            "--task-firing-started",
            "--occurrence",
            "2030-01-06T09:00:00Z",
        ])
        .assert()
        .failure();
    project.env.remove_env("T3CODE_THREAD_ID");

    insta::assert_snapshot!(
        "stale-start",
        String::from_utf8_lossy(&replayed.get_output().stderr)
    );
    assert_eq!(
        project.todo(["show", "quarter-hourly-sync"]),
        before,
        "the replayed start recorded nothing"
    );
    // The current run still records its own outcome.
    project.todo_in_session(
        &preparer,
        ["stamp", "quarter-hourly-sync", "--task-outcome", "success"],
    );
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

#[test]
fn confirmed_command_rejection_rotates_command_id_and_delivers_original_occurrence() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("reject-task", "cron:*/15 * * * *", &[]);
    let native = project.rt.fake().native_id(&preparer);
    std::fs::write(
        project
            .rt
            .state_dir()
            .join(format!("{native}.reject-next-command")),
        "1",
    )
    .unwrap();

    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        project.rt.sent_count(&preparer),
        0,
        "confirmed rejection must leave 09:00:00Z unfired"
    );

    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(project.rt.sent_count(&preparer), 1);
    assert_eq!(
        task_firing_occurrences(&project, "reject-task"),
        vec!["2030-01-06T09:00:00Z"],
        "restart after confirmed rejection must deliver the original 09:00:00Z occurrence"
    );
}

// spec: project/instrukt/spec/feature/runner/task-timing UC-TT7
#[test]
fn an_approved_unscheduled_task_wakes_its_settled_preparer_once() {
    let mut project = Tracked::new(true);
    let slug = "unscheduled-report";
    project.todo([
        "create",
        slug,
        "Post the weekly status summary.",
        "--kind",
        "task",
        "--approved",
    ]);
    // Preparation pickup binds the todo-owner driver before a plan exists;
    // unclaiming releases that Driver binding so the authorized Task occurrence
    // later continues the same session in place.
    project.tick_at("2030-01-06T08:00:00Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    let preparer = project.rt.native_id("s1");
    let plan = "Collect the week's merged work and post a summary.";
    project.todo_as(&preparer, ["artifacts", "write", slug, "task-plan", plan]);
    project.todo_as(&preparer, ["update", slug, "--unclaim"]);
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T08:05:00Z");
    assert!(project.rt.fake().settled(&preparer));
    project.todo(["stamp", slug, "--task-approved", "--by", "human"]);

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

    // Repeated pickup before outcome must neither launch another thread nor resend.
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 1);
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
    project.tick_at("2030-01-06T09:30:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

#[test]
fn delegated_preparer_wakes_in_place() {
    let mut project = Tracked::new(true);
    let (lead, child) = project.authorized_delegated_task("delegated-ok", None, &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 2, "no third thread created");
    assert_eq!(
        project.rt.sent_count(&lead),
        0,
        "lead does not run child's plan"
    );
    assert_eq!(
        project.rt.sent_count(&child),
        1,
        "released child wakes in place"
    );
    assert_eq!(
        task_firing_occurrences(&project, "delegated-ok"),
        vec!["2030-01-06T09:00:20Z"]
    );
}

#[test]
fn prefix_divergent_preparer_identity_conflicts_without_replacement() {
    let mut project = Tracked::new(true);
    // Synthetic retained evidence: delegated binding and approved version writer
    // differ by a native ID prefix only within the same runtime; both threads
    // exist as distinct addresses.
    let (_lead, prefixed_child) =
        project.authorized_delegated_task("delegated-conflict", None, &[]);
    let bare_child = format!("bare-{prefixed_child}");
    project.rt.open_session_in(&bare_child, project.repo.path());
    project
        .rt
        .fake()
        .settle_at(&bare_child, "2030-01-06T08:00:00Z");
    let prefixed_native = format!("thread:{bare_child}");
    project
        .rt
        .open_session_in(&prefixed_native, project.repo.path());
    project
        .rt
        .fake()
        .settle_at(&prefixed_native, "2030-01-06T08:00:00Z");
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let todo_id: String = db
        .query_row(
            "SELECT id FROM todos WHERE slug='delegated-conflict'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute(
        "UPDATE session_bindings SET session=?2, evidence=json_set(evidence,'$.session',?2) WHERE todo_id=?1 AND role='task-preparer'",
        [&todo_id, &format!("t3:{prefixed_native}")],
    )
    .unwrap();
    db.execute(
        "UPDATE artifact_versions SET writer=?2 WHERE todo_id=?1 AND name='task-plan'",
        [&todo_id, &format!(r#"{{"session":"t3:{bare_child}"}}"#)],
    )
    .unwrap();
    drop(db);

    let threads_before = project.rt.started_count();
    project.tick_at("2030-01-06T09:05:20Z");
    assert_eq!(
        project.rt.started_count(),
        threads_before,
        "conflict must not create a replacement thread"
    );
    assert_eq!(project.rt.message_count(&prefixed_native), 0);
    assert_eq!(project.rt.message_count(&bare_child), 0);
    assert!(
        task_firing_occurrences(&project, "delegated-conflict").is_empty(),
        "conflict must record no firing"
    );
    assert_eq!(
        stalled_attention_count(&project, "delegated-conflict"),
        1,
        "pickup must surface the conflicting preparer identity"
    );
}

#[test]
fn unscheduled_task_approved_before_prerequisite_waits_for_delivery() {
    let mut project = Tracked::new(true);
    let prereq = project.authorized_task_in("prereq-a", None, &[]);
    let task = project.authorized_task_in("after-approval-first", None, &["--after", "prereq-a"]);

    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.sent_count(&prereq), 1);
    assert_eq!(project.rt.sent_count(&task), 0);

    project.todo_in_session(&prereq, ["stamp", "prereq-a", "--task-outcome", "success"]);
    project.tick_at("2030-01-06T09:01:20Z");
    assert_eq!(project.rt.sent_count(&task), 1);
}

#[test]
fn unscheduled_task_with_delivered_prerequisite_waits_for_approval() {
    let mut project = Tracked::new(true);
    let prereq = project.authorized_task_in("prereq-b", None, &[]);
    let task = project.prepare_task("after-delivery-first", None, &["--after", "prereq-b"]);

    project.tick_at("2030-01-06T09:00:20Z");
    project.todo_in_session(&prereq, ["stamp", "prereq-b", "--task-outcome", "success"]);
    project.tick_at("2030-01-06T09:01:20Z");
    assert_eq!(project.rt.sent_count(&task), 0);

    project.todo([
        "stamp",
        "after-delivery-first",
        "--task-approved",
        "--by",
        "human",
    ]);
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.sent_count(&task), 1);
}

#[test]
fn explicit_hold_defers_unscheduled_task_pickup_until_released() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("held-task", None, &[]);
    project.todo([
        "update",
        "held-task",
        "--hold",
        "--reason",
        "waiting on review",
        "--needs-human",
        "true",
    ]);
    project.tick_at("2030-01-06T09:04:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);

    project.todo(["update", "held-task", "--release"]);
    project.tick_at("2030-01-06T09:05:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

#[test]
fn disabled_task_work_autostart_defers_task_pickup() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("gated-task", None, &[]);
    let orig_cfg = project.repo.read("instrukt.yaml");
    let disabled_task = orig_cfg.replace(
        "runner: {autostart: {enabled: true}}",
        "runner: {autostart: {enabled: true, work: {task: false}}}",
    );
    assert_ne!(disabled_task, orig_cfg);
    project.repo.write("instrukt.yaml", &disabled_task);
    project.repo.commit("chore: disable task work autostart");

    project.tick_at("2030-01-06T09:06:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);

    project.repo.write("instrukt.yaml", &orig_cfg);
    project.repo.commit("chore: re-enable autostart");
    project.tick_at("2030-01-06T09:07:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

#[test]
fn disabled_master_autostart_defers_task_pickup() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("master-gated", None, &[]);
    let orig_cfg = project.repo.read("instrukt.yaml");
    project.repo.write(
        "instrukt.yaml",
        &orig_cfg.replace(
            "runner: {autostart: {enabled: true}}",
            "runner: {autostart: {enabled: false}}",
        ),
    );
    project.repo.commit("chore: disable master autostart");

    project.tick_at("2030-01-06T09:07:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);

    project.repo.write("instrukt.yaml", &orig_cfg);
    project.repo.commit("chore: re-enable autostart");
    project.tick_at("2030-01-06T09:08:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

#[test]
fn rewriting_task_plan_to_same_bytes_requires_fresh_approval() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("revised-plan", None, &[]);
    project.todo_as(
        &preparer,
        ["artifacts", "write", "revised-plan", "task-plan", "v2 plan"],
    );
    project.todo_as(
        &preparer,
        [
            "artifacts",
            "write",
            "revised-plan",
            "task-plan",
            "Collect the week's merged work and post a summary.",
        ],
    );
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);
}

#[test]
fn foreign_claim_blocks_task_pickup() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("foreign-claimed", None, &[]);
    let bystander = project.open_settled_thread();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let machine_id = std::fs::read_to_string(project.env.instrukt_home().join("state/machine-id"))
        .unwrap()
        .trim()
        .to_owned();
    db.execute(
        "UPDATE todos SET claim_machine=?1, claim_session=?2, claim_at='2030-01-06T08:50:00Z' WHERE slug='foreign-claimed'",
        [&machine_id, &format!("t3:{bystander}")],
    )
    .unwrap();
    drop(db);

    project.tick_at("2030-01-06T09:01:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);
}

#[test]
fn human_wait_defers_task_wake_until_preparer_settles() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("human-wait", None, &[]);
    project.rt.set_status(&preparer, "needs-input");
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 0);

    project.rt.set_status(&preparer, "ended ok");
    project
        .rt
        .fake()
        .settle_at(&preparer, "2030-01-06T09:02:30Z");
    project.tick_at("2030-01-06T09:03:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
}

#[test]
fn rollout_blocks_legacy_inflight_executor_without_launching_a_replacement() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("legacy-inflight", Some("cron:*/15 * * * *"), &[]);
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let todo_id: String = db
        .query_row(
            "SELECT id FROM todos WHERE slug='legacy-inflight'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let legacy_key = format!("instrukt:task:demo/{todo_id}:2030-01-06T09%3A00%3A00Z");
    db.execute(
        "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,checkout,accepted,generation)
         VALUES ('t3',?1,'task','demo',?2,'t3:legacy-exec-1',?3,0,1)",
        [&legacy_key, &todo_id, project.repo.path().to_str().unwrap()],
    )
    .unwrap();
    drop(db);

    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(project.rt.started_count(), 1, "no new executor launched");
    assert_eq!(
        project.rt.sent_count(&preparer),
        0,
        "no parallel preparer run while legacy launch is unresolved"
    );
    assert_eq!(
        stalled_attention_count(&project, "legacy-inflight"),
        1,
        "legacy unresolved launch must surface stalled attention"
    );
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

fn insert_prior_executor_rows(
    db: &instrukt_core::state_db::rusqlite::Connection,
    slug: &str,
    occ: &str,
    with_outcome: Option<&str>,
) {
    let (todo_id, seq): (String, u64) = db
        .query_row(
            "SELECT id, sequence FROM todos WHERE slug=?1",
            [slug],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let legacy_key = format!("instrukt:task:demo/{todo_id}:{}", occ.replace(':', "%3A"));
    let released_at = with_outcome.map(|_| "2030-01-06T09:02:00Z");
    let legacy_evidence = serde_json::json!({
        "role": "task-runner",
        "session": "t3:legacy-exec-1",
        "worktree": null,
        "runtime": "t3",
        "native_placement": null,
        "assignment": "task",
        "occurrence": occ,
        "attempt": 1,
        "semantic_key": legacy_key,
        "native_assignment": null,
        "lane": "task_run",
        "start_from": null,
        "no_start_reason": null,
        "branch": null,
        "base_head": null,
        "completion_sequence": null,
        "completed_head": null,
        "failure_reason": null,
        "failure_head": null,
        "failure_workspace": null,
        "failed_at": null,
        "released_at": released_at,
        "task_run": {"kind": "prior_executor"}
    })
    .to_string();
    db.execute(
        "INSERT INTO session_bindings (todo_id, role, attempt, semantic_key, runtime, session, released_at, evidence)
         VALUES (?1, 'task-runner', 1, ?2, 't3', 't3:legacy-exec-1', ?3, ?4)",
        instrukt_core::state_db::rusqlite::params![&todo_id, &legacy_key, released_at, &legacy_evidence],
    )
    .unwrap();
    let start_seq = seq + 1;
    db.execute(
        "INSERT INTO stamps (todo_id, sequence, fact, at, actor, role, model_provenance, evidence)
         VALUES (?1, ?2, 'task_firing_started', '2030-01-06T09:00:05Z', '{\"session\":\"t3:legacy-exec-1\"}', 'task-runner', 'reported', ?3)",
        instrukt_core::state_db::rusqlite::params![todo_id, start_seq, format!(r#"{{"occurrence":"{occ}"}}"#)],
    )
    .unwrap();
    let mut final_seq = start_seq;
    if let Some(result) = with_outcome {
        final_seq = start_seq + 1;
        let reason = if result == "error" {
            serde_json::Value::String("legacy failure".into())
        } else {
            serde_json::Value::Null
        };
        let outcome_evidence = serde_json::json!({
            "occurrence": occ,
            "result": result,
            "reason": reason,
        })
        .to_string();
        db.execute(
            "INSERT INTO stamps (todo_id, sequence, fact, at, actor, role, model_provenance, evidence)
             VALUES (?1, ?2, 'task_outcome', '2030-01-06T09:02:00Z', '{\"session\":\"t3:legacy-exec-1\"}', 'task-runner', 'reported', ?3)",
            instrukt_core::state_db::rusqlite::params![todo_id, final_seq, outcome_evidence],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE todos SET sequence = ?2 WHERE id = ?1",
        instrukt_core::state_db::rusqlite::params![todo_id, final_seq],
    )
    .unwrap();
}

/// Seeds a completed `prior_executor` binding (released binding + matching
/// `task_outcome` stamp) in the current schema.
fn seed_completed_prior_executor(project: &Tracked, slug: &str, occ: &str) {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    insert_prior_executor_rows(&db, slug, occ, Some("success"));
}

fn insert_unresolved_prior_executor_binding(project: &Tracked, slug: &str, occ: &str) {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    insert_prior_executor_rows(&db, slug, occ, None);
}

#[test]
fn completed_prior_executor_one_off_task_does_not_stall_on_tick() {
    let mut project = Tracked::new(true);
    let preparer =
        project.authorized_task_in("legacy-one-off-done", Some("2030-01-06T09:00:00Z"), &[]);
    seed_completed_prior_executor(&project, "legacy-one-off-done", "2030-01-06T09:00:00Z");

    let threads_before = project.rt.started_count();
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(
        stalled_attention_count(&project, "legacy-one-off-done"),
        0,
        "completed prior-executor one-off task must not raise execution_stalled"
    );
    assert_eq!(project.rt.started_count(), threads_before);
    assert_eq!(project.rt.sent_count(&preparer), 0);
    assert_eq!(
        task_firing_occurrences(&project, "legacy-one-off-done"),
        vec!["2030-01-06T09:00:00Z"]
    );
    let shown: serde_json::Value =
        serde_json::from_str(&project.todo(["show", "legacy-one-off-done", "--json"])).unwrap();
    assert_eq!(
        shown["ledger"]["active_attempts"].as_array().unwrap().len(),
        0,
        "completed prior-executor binding must not appear in active_attempts"
    );
}

#[test]
fn completed_prior_executor_recurring_task_advances_to_next_occurrence_without_stalling() {
    let mut project = Tracked::new(true);
    let preparer =
        project.authorized_task_in("legacy-recurring-done", Some("cron:*/15 * * * *"), &[]);
    seed_completed_prior_executor(&project, "legacy-recurring-done", "2030-01-06T09:00:00Z");

    let threads_before = project.rt.started_count();
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(
        stalled_attention_count(&project, "legacy-recurring-done"),
        0,
        "completed prior-executor recurring task must not raise execution_stalled"
    );
    assert_eq!(project.rt.started_count(), threads_before);
    assert_eq!(
        project.rt.sent_count(&preparer),
        1,
        "next recurring occurrence must dispatch in place to the preparer"
    );
    assert_eq!(
        task_firing_occurrences(&project, "legacy-recurring-done"),
        vec!["2030-01-06T09:00:00Z", "2030-01-06T09:15:00Z"]
    );
}

#[test]
fn unresolved_prior_executor_task_binding_stalls_without_launching_replacement() {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task_in("legacy-prior-open", Some("cron:*/15 * * * *"), &[]);
    insert_unresolved_prior_executor_binding(&project, "legacy-prior-open", "2030-01-06T09:00:00Z");

    let threads_before = project.rt.started_count();
    project.tick_at("2030-01-06T09:15:20Z");
    assert_eq!(
        project.rt.started_count(),
        threads_before,
        "unresolved prior-executor launch must not create a replacement executor"
    );
    assert_eq!(
        project.rt.sent_count(&preparer),
        0,
        "unresolved prior-executor launch must block subsequent occurrences"
    );
    assert_eq!(
        stalled_attention_count(&project, "legacy-prior-open"),
        1,
        "unresolved prior-executor launch must surface execution_stalled"
    );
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

    // Publish one configured domain procedure plus one advisory-only procedure that
    // is NEVER configured in company.yaml (to prove default_schedule never auto-activates).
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
        "docs/domain/erpnext/procedure/daily-check.md",
        "---\ndescription: Daily check.\ndefault_schedule: '0 9 * * *'\n---\n\n# Daily Check — Procedure\n\n## Goal\n\nRun daily check.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Check.\n\n## Outputs\n\nDone.\n\n## Recovery\n\nNone.\n",
    );
    domain_repo.write(
        "docs/domain/erpnext/procedure/advisory-only.md",
        "---\ndescription: Advisory only.\ndefault_schedule: '* * * * *'\n---\n\n# Advisory Only — Procedure\n\n## Goal\n\nNever auto-run.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Never run unconfigured.\n\n## Outputs\n\nNone.\n\n## Recovery\n\nNone.\n",
    );
    domain_repo.commit("seed domain");
    env.run(domain_repo.path(), ["sync"]).success();

    // Configure company home `acme` with modules.todos: false and Europe/Amsterdam timezone.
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
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(
        &company_dir,
        ["add", ".gitignore", "company.yaml", "instrukt.yaml"],
    );
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

    let commit_company_patch = |env: &TestEnv, yaml: &str| {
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
        .success();
        env.git(&company_dir, ["add", "company.yaml"]);
        env.git(&company_dir, ["commit", "--quiet", "-m", "update schedule"]);
    };

    commit_company_patch(
        &env,
        "timezone: Europe/Amsterdam\nprocedures:\n  morning:\n    procedure: erpnext/procedure/daily-check\n    schedule: '0 9 * * *'\n    catch_up: once\n    enabled: true\n  event-only:\n    procedure: erpnext/procedure/advisory-only\n    subscriptions:\n      - erpnext.invoice.*\n    enabled: true\n",
    );

    let tick_at = |env: &mut TestEnv, instant: &str| {
        env.set_env("INSTRUKT_NOW", instant);
        env.run(&here, ["tick"]).success();
    };
    let due_events = |env: &TestEnv| -> Vec<(String, String, bool)> {
        let db = instrukt_core::state_db::rusqlite::Connection::open(
            env.instrukt_home().join("state/instrukt.db"),
        )
        .unwrap();
        let mut stmt = db
            .prepare(
                "SELECT json_extract(payload, '$.procedure'),
                        json_extract(payload, '$.occurrence'),
                        json_extract(payload, '$.catch_up')
                 FROM events
                 WHERE name = 'runner.company_procedure_due'
                 ORDER BY seq",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };

    // 1. Before 09:00 Amsterdam (07:59 UTC in winter UTC+1): no backfill on first wake.
    tick_at(&mut env, "2030-01-05T07:59:00Z");
    assert!(due_events(&env).is_empty());

    // 2. On-time at 09:00 Amsterdam (08:00:15 UTC): emits exactly one on-time event,
    //    and never emits for advisory-only.
    tick_at(&mut env, "2030-01-05T08:00:15Z");
    assert_eq!(
        due_events(&env),
        vec![(
            "erpnext/procedure/daily-check".to_owned(),
            "2030-01-05T08:00:00Z".to_owned(),
            false
        )]
    );

    // 3. After several missed occurrences with catch_up: once -> emits one catch-up event
    //    for the latest missed occurrence (2030-01-08 09:00 Amsterdam = 08:00 UTC).
    tick_at(&mut env, "2030-01-08T12:00:00Z");
    assert_eq!(
        due_events(&env),
        vec![
            (
                "erpnext/procedure/daily-check".to_owned(),
                "2030-01-05T08:00:00Z".to_owned(),
                false
            ),
            (
                "erpnext/procedure/daily-check".to_owned(),
                "2030-01-08T08:00:00Z".to_owned(),
                true
            ),
        ]
    );

    // 4. With catch_up: skip, missed occurrences emit nothing.
    commit_company_patch(&env, "procedures:\n  morning:\n    catch_up: skip\n");
    tick_at(&mut env, "2030-01-11T12:00:00Z");
    assert_eq!(due_events(&env).len(), 2);

    // 5. With enabled: false, even an on-time scheduled minute emits nothing.
    commit_company_patch(
        &env,
        "procedures:\n  morning:\n    catch_up: once\n    enabled: false\n",
    );
    tick_at(&mut env, "2030-01-12T08:00:15Z");
    assert_eq!(due_events(&env).len(), 2);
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
