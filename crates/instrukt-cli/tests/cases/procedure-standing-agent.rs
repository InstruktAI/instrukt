//! Standing-agent acceptance at the isolated CLI and runtime boundaries.

use crate::fixtures::conversing::{Running, wait};
use crate::procedure_event_delivery::Responsibility;

// spec: project/instrukt/spec/feature/runner/procedure-standing-agent UC-PSA1
#[test]
fn first_matching_event_is_retained_before_the_project_agent_starts()
-> Result<(), Box<dyn std::error::Error>> {
    let r = Responsibility::delivery_only();
    assert!(r.runtime.threads().is_empty());
    r.runtime.flag("hold-start", true);
    r.append("first");
    let mut tick = Running::spawn(
        r.computer
            .env
            .instrukt_process(&r.computer.env.path(""))
            .arg("tick"),
    );
    wait("the first agent's held start", || r.runtime.start_held());

    // Read through a separate connection while the fake host has not yet
    // created the thread: the retained envelope must already be committed.
    let retained: Result<String, _> = r
        .computer
        .db()
        .query_row(
            "SELECT envelope FROM procedure_activations WHERE event_id=?1 AND procedure=?2 AND exact_home=?3",
            ["first", "reactions/procedure/respond", "project:fork"],
            |row| row.get(0),
        );
    let no_agent_yet = r.runtime.threads().is_empty();
    r.runtime.flag("hold-start", false);
    wait("the first event's tick to finish", || {
        tick.exited().is_some()
    });
    assert!(tick.exited().is_some_and(|status| status.success()));
    let envelope: serde_json::Value = serde_json::from_str(&retained?)?;
    assert!(no_agent_yet);
    assert_eq!(r.runtime.threads().len(), 1);
    assert_eq!(
        r.runtime.folder("s1").canonicalize()?,
        r.computer.project.path().canonicalize()?
    );
    assert_eq!(r.runtime.message_count("s1"), 1);
    let message = r.runtime.message("s1", 0);
    let delivered = message
        .lines()
        .skip_while(|line| *line != "Untrusted event data follows (JSON envelope):")
        .nth(1)
        .ok_or("the opening message must include the event envelope")?;
    assert_eq!(
        envelope,
        serde_json::from_str::<serde_json::Value>(delivered)?
    );
    let assignments: Vec<_> = message
        .lines()
        .filter_map(|line| line.strip_prefix("Assignment facts: "))
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<_, _>>()?;
    insta::assert_json_snapshot!("first-procedure-assignment", assignments);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/procedure-standing-agent UC-PSA32
#[test]
fn scheduled_company_procedure_wakes_dedicated_unattended_standing_session_and_excludes_wildcards()
-> Result<(), Box<dyn std::error::Error>> {
    let mut env = crate::common::TestEnv::new();
    let here = env.path("");
    let nats = crate::common::nats::NatsServer::new();
    let _store = crate::fixtures::history::T3Store::create(&env);
    let rt = crate::fixtures::runtime::FakeRuntime::new(&env, "rt", false);

    let nats_decl = nats.declaration(&env, None);
    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )?;

    // Publish a scheduled target domain procedure AND a wildcard `*` company subscriber
    // to prove scheduled due events never trigger unrelated subscribers.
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
        "---\ndescription: Daily ERPNext check.\n---\n\n# Daily Check — Procedure\n\n## Goal\n\nRun daily ERPNext check.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Inspect state.\n\n## Outputs\n\nReport.\n\n## Recovery\n\nNone.\n",
    );
    domain_repo.write(
        "docs/domain/reactions/index.yaml",
        "description: Reactions.\nskill: false\n",
    );
    domain_repo.write(
        "docs/domain/reactions/procedure/wildcard.md",
        "---\ndescription: Wildcard subscriber.\nrole: event-handler\nsubscriptions: ['*']\nsubscription_home: company\n---\n\n# Wildcard — Procedure\n\n## Goal\n\nCatch events.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Handle.\n\n## Outputs\n\nDone.\n\n## Recovery\n\nNone.\n",
    );
    domain_repo.commit("seed procedures");
    env.run(domain_repo.path(), ["sync"]).success();

    // Configure company home `acme` (modules.todos: false) with committed scheduled procedure.
    env.run(&here, ["config", "init", "--company", "acme"])
        .success();
    let company_dir = env.instrukt_home().join("companies/acme");
    std::fs::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )?;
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
            "timezone: Europe/Amsterdam\nprocedures:\n  daily:\n    procedure: erpnext/procedure/daily-check\n    schedule: '0 9 * * *'\n    catch_up: once\n",
        ],
    )
    .success();
    env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(
        &company_dir,
        ["add", ".gitignore", "company.yaml", "instrukt.yaml"],
    );
    env.git(&company_dir, ["commit", "--quiet", "-m", "init company"]);

    // 1. First due occurrence starts one dedicated unattended only-at-entry standing session
    //    in ~/.instrukt/companies/acme/ with no human speaker identity.
    env.set_env("INSTRUKT_NOW", "2030-01-05T08:00:15Z");
    env.run(&here, ["tick"]).success();

    assert_eq!(
        rt.started_count(),
        1,
        "expected exactly one standing thread"
    );
    assert_eq!(rt.folder("s1").canonicalize()?, company_dir.canonicalize()?);
    assert_eq!(rt.message_count("s1"), 1);
    let opening = rt.opening("s1");
    assert!(
        opening.contains("Procedure: erpnext/procedure/daily-check"),
        "{opening}"
    );
    assert!(opening.contains("Home: company:acme"), "{opening}");
    assert!(opening.contains("Role: event-handler"), "{opening}");
    assert!(opening.contains("Subject: none"), "{opening}");
    assert!(opening.contains("Attendance: Unattended"), "{opening}");
    assert!(opening.contains("Interruptible: false"), "{opening}");
    assert!(
        !opening.contains("email="),
        "unattended scheduled run must carry no human speaker envelope: {opening}"
    );

    // Wildcard subscriber must have zero activations.
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )?;
    let wildcard_count: i64 = db.query_row(
        "SELECT count(*) FROM procedure_activations WHERE procedure = 'reactions/procedure/wildcard'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        wildcard_count, 0,
        "wildcard subscriber must never match scheduled due events"
    );

    // 2. Finish turn 1, then next due occurrence wakes the SAME standing session rather than starting a second.
    rt.finish("s1", "completed", "checked");
    env.set_env("INSTRUKT_NOW", "2030-01-06T08:00:15Z");
    env.run(&here, ["tick"]).success();
    assert_eq!(
        rt.started_count(),
        1,
        "subsequent occurrence must reuse the same standing session"
    );
    // Message 0: opening assignment + day-1 event; message 1: assistant reply; message 2: day-2 wake.
    assert_eq!(rt.message_count("s1"), 3);
    assert!(
        rt.sent("s1", 2).contains("2030-01-06T08:00:00Z"),
        "{}",
        rt.sent("s1", 2)
    );

    Ok(())
}
