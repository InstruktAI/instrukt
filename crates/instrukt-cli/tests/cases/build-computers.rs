//! Todos running on another of the developer's computers
//! (`project/instrukt/spec/feature/runner/build-computers`), with the built
//! binary on the home computer and a real messaging server between them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context as _;
use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use instrukt_runner::interfaces::{
    HostReply, HostedTodo, Offer, PeerMessage, Placements as _, ProjectRef,
};
use instrukt_runner::runtime::RuntimeRegistry;
use instrukt_runner::state::RunnerState;
use instrukt_runner::ticks;
use instrukt_runner::transport::peers::{PeerError, Peers, Question};
use instrukt_todos::evidence::Actor;
use instrukt_todos::work::review;
use instrukt_todos::work::{RemoteOperation, RemoteReply, RemoteRequest, TodoAddress, Work, send};

use crate::common::TestEnv;
use crate::common::nats::NatsServer;
use crate::common::t3_readiness::{self, _clone, _links, _room};
use crate::common::wait_until;
use crate::fixtures::documented::sync;
use crate::fixtures::flavor::{Tracked, change};
use crate::fixtures::history as fleet;
use crate::fixtures::work::{Computer, Project};

const HOME: &str = "aaaaaaaaaaaaaaaa";
const LAPTOP: &str = "bbbbbbbbbbbbbbbb";
/// A third computer of the developer.
const ASKER: &str = "cccccccccccccccc";

/// The record of `project`'s computer, read and written beside its binary.
fn record(project: &Project) -> anyhow::Result<(Work, ProjectRef)> {
    let work = Work::new(
        Home::at_user_home(project.env.home().to_path_buf()),
        Env::default(),
        Arc::new(jiff::Timestamp::now),
        RuntimeRegistry::default(),
    );
    let project = ProjectRef {
        slug: ProjectSlug::parse("demo")?,
        root: project.repo.path().to_path_buf(),
    };
    Ok((work, project))
}

/// Both computers' checkouts of the project, exchanging through one remote.
fn share_a_remote(project: &Project, laptop: &Computer) -> anyhow::Result<()> {
    let origin = project.env.path("origin.git");
    let origin = origin.to_str().context("a UTF-8 path")?;
    project.repo.git(["clone", "-q", "--bare", ".", origin]);
    for repo in [&project.repo, &laptop.repo] {
        repo.git(["config", "--replace-all", "remote.origin.url", origin]);
        repo.git([
            "config",
            "--replace-all",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        repo.git(["fetch", "-q", "origin"]);
        repo.git(["config", "branch.main.remote", "origin"]);
        repo.git(["config", "branch.main.merge", "refs/heads/main"]);
    }
    laptop.repo.git(["reset", "-q", "--hard", "origin/main"]);
    laptop.repo.git(["checkout", "-q", "-b", "placed/work"]);
    laptop
        .repo
        .git(["commit", "-q", "--allow-empty", "-m", "built on the laptop"]);
    Ok(())
}

#[test]
fn todo_commands_on_the_computer_a_todo_runs_on_act_on_its_home_record() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let project = Project::new();
    let laptop = project.other_computer();
    fleet::join_cluster(&project.env, &cluster, HOME);
    fleet::join_cluster(&laptop.env, &cluster, LAPTOP);
    share_a_remote(&project, &laptop)?;
    project.create("placed", "change", "Run me elsewhere.");
    project.ensure_synced();
    let (work, demo) = record(&project)?;
    let slug = TodoSlug::parse("placed")?;
    let generation = work.place(
        &demo,
        &slug,
        Some(&MachineId::parse(LAPTOP).context("a machine id")?),
    )?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    let todo = work.show(&demo, &address)?.record.id;
    Work::new(
        Home::at_user_home(laptop.env.home().to_path_buf()),
        Env::default(),
        Arc::new(jiff::Timestamp::now),
        RuntimeRegistry::default(),
    )
    .host(
        &MachineId::parse(HOME).context("a machine id")?,
        &HostedTodo {
            todo: todo.to_string(),
            project: demo.slug.clone(),
            slug,
            generation,
        },
    )?;
    let _runner = fleet::evaluation_runner(&project.env);
    let there = |args: &[&str]| {
        laptop
            .env
            .instrukt(laptop.repo.path())
            .env("T3CODE_THREAD_ID", "elsewhere")
            .arg("todo")
            .args(args)
            .assert()
            .success()
    };

    there(&[
        "artifacts",
        "write",
        "placed",
        "log",
        "Written on the laptop.",
    ]);
    there(&["stamp", "placed", "--build-started"]);
    let read = there(&["artifacts", "read", "placed", "log"]);
    let shown = there(&["show", "placed", "--json"]);
    let writer = work
        .show(&demo, &address)?
        .record
        .artifact("log")
        .and_then(|log| log.versions.last())
        .map(|version| version.writer.clone());

    assert_eq!(read.get_output().stdout, b"Written on the laptop.\n");
    let shown: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout)?;
    assert_eq!(shown["ledger"]["claimed"], false, "{shown:#}");
    let elsewhere = SessionRef::parse("t3:elsewhere")?;
    assert_eq!(writer, Some(Actor::Session(elsewhere)));
    let here = project.ok(["artifacts", "read", "placed", "log"]);
    assert_eq!(here.trim_end(), "Written on the laptop.");
    let built = laptop.repo.git(["rev-parse", "HEAD"]);
    let branch = project.repo.git(["rev-parse", "placed/work"]);
    assert_eq!(branch, built);
    Ok(())
}

/// Adds `runner` settings to the global layer of `env`.
fn set_runner(env: &TestEnv, setting: &str, value: serde_yaml_ng::Value) -> anyhow::Result<()> {
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut global: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path)?)?;
    let runner = global
        .get_mut("runner")
        .and_then(serde_yaml_ng::Value::as_mapping_mut)
        .context("the layer declares a runner")?;
    runner.insert(setting.into(), value);
    instrukt_core::fsx::write(&path, serde_yaml_ng::to_string(&global)?.as_bytes())?;
    Ok(())
}

/// Takes `section` out of the machine layer of `env`.
fn drop_global(env: &TestEnv, section: &str) -> anyhow::Result<()> {
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut global: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path)?)?;
    global.remove(section);
    instrukt_core::fsx::write(&path, serde_yaml_ng::to_string(&global)?.as_bytes())?;
    Ok(())
}

/// A home computer that works on one todo at once, and a laptop, both with
/// the project from one remote.
fn home_and_laptop(cluster: &NatsServer) -> anyhow::Result<(Tracked, Tracked)> {
    let home = Tracked::without_nats(true);
    let laptop = Tracked::without_nats(false);
    fleet::join_cluster(&home.env, cluster, HOME);
    fleet::join_cluster(&laptop.env, cluster, LAPTOP);
    set_runner(&home.env, "max_active_todos", 1.into())?;
    // One setting makes a build computer: it records no todos of its own.
    drop_global(&laptop.env, "llm")?;
    let origin = home.repo.git(["remote", "get-url", "origin"]);
    laptop
        .repo
        .git(["remote", "set-url", "origin", origin.trim()]);
    laptop.repo.git(["fetch", "-q", "origin"]);
    laptop.repo.git(["reset", "-q", "--hard", "origin/main"]);
    Ok((home, laptop))
}

/// Runs `instrukt fleet` in the checkout of `project`'s computer.
fn computers<const N: usize>(project: &Tracked, args: [&str; N]) -> anyhow::Result<String> {
    let run = project
        .env
        .instrukt(project.repo.path())
        .arg("fleet")
        .args(args)
        .assert()
        .success();
    Ok(String::from_utf8(run.get_output().stdout.clone())?)
}

/// The third computer, which only asks the others.
fn asker(cluster: &NatsServer) -> anyhow::Result<Peers> {
    let asker = MachineId::parse(ASKER).context("a machine id")?;
    Ok(Peers::new(cluster.client_of(ASKER), asker))
}

/// What the computer `id`, which answers the others, answers the third one
/// that would hand it a todo. Asked once: it works on one question at a time,
/// so asking again before its answer only keeps it busy.
fn offer_of(cluster: &NatsServer, id: &str) -> anyhow::Result<Offer> {
    let question = serde_json::to_vec(&PeerMessage::Offer {
        project: ProjectSlug::parse("demo")?,
        role: RoleName::parse("todo-owner")?,
        repository: None,
        chosen: false,
    })?;
    let answer = asker(cluster)?.ask(
        &MachineId::parse(id).context("a machine id")?,
        question,
        Duration::from_secs(30),
    )?;
    Ok(serde_json::from_slice(&answer)?)
}

/// `instrukt run` on the computer `id` of `project`, once it answers the
/// others and has completed its startup wake.
fn answering(cluster: &NatsServer, project: &Tracked, id: &str) -> anyhow::Result<fleet::Runner> {
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let state = RunnerState::new(&home);
    let prior_sweep = ticks::last_sweep(&state)?;
    let runner = fleet::evaluation_runner(&project.env);
    // A question from before it listens is lost, so this one is repeated: its
    // answer takes no work, and repeating it holds up nothing.
    let asker = asker(cluster)?;
    let computer = MachineId::parse(id).context("a machine id")?;
    let reach = serde_json::to_vec(&PeerMessage::Reach)?;
    wait_until(
        "answers to other computers",
        Duration::from_secs(30),
        || {
            asker
                .ask(&computer, reach.clone(), Duration::from_secs(1))
                .is_ok()
        },
    );
    wait_until("startup wake settles", Duration::from_secs(30), || {
        ticks::last_sweep(&state)
            .ok()
            .flatten()
            .is_some_and(|sweep| prior_sweep != Some(sweep))
    });
    Ok(runner)
}

// spec: project/instrukt/spec/feature/runner/build-computers UC-BC1
#[test]
fn a_todo_the_home_computer_has_no_place_for_runs_on_a_build_computer() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    let undesignated = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "first");
    change(&home, "second");

    home.tick();
    home.tick();
    assert_eq!(home.rt.started_count(), 1, "{:?}", home.rt.calls());
    assert_eq!(laptop.rt.started_count(), 0, "it is no build computer yet");

    drop(undesignated);
    set_runner(&laptop.env, "build_computer", true.into())?;
    let runner = answering(&cluster, &laptop, LAPTOP)?;
    home.tick();
    assert_eq!(laptop.rt.started_count(), 0, "T3 does not link them yet");
    assert_eq!(shown(&home, "second")?["ledger"]["claimed"], false);

    _links::link(&home.env, &laptop.env);
    home.tick();
    home.tick();

    let running = || (home.rt.started_count(), laptop.rt.started_count());
    assert_eq!(running(), (1, 1), "{:?}", laptop.rt.calls());
    let session = laptop.rt.fake().threads().remove(0);
    let service = answering(&cluster, &home, HOME)?;
    assert_eq!(laptop.rt.branch(&session).as_deref(), Some("second/work"));
    assert_eq!(shown(&home, "second")?["computer"], "Test computer");
    let checkout = laptop.rt.worktree(&session).context("its checkout")?;
    let written = laptop
        .env
        .instrukt(&checkout)
        .env("T3CODE_THREAD_ID", laptop.rt.native_id(&session))
        .args(["todo", "artifacts", "write", "second", "log", "From there."])
        .assert();
    written.success();
    assert_eq!(
        home.todo(["artifacts", "read", "second", "log"]).trim(),
        "From there."
    );

    drop(service);
    // The runner here notices that its turn ended and reminds it there.
    laptop.rt.set_status(&session, "ended ok");
    home.tick();
    home.tick();
    assert_eq!(laptop.rt.message_count(&session), 2);
    laptop.rt.set_status(&session, "running");

    // Each wake here signed in there anew; the ones no longer used go.
    assert!(_links::sign_ins(&laptop.env) > 2);
    _links::age_sign_ins(&laptop.env, 2);
    home.tick();
    let left = _links::sign_ins(&laptop.env);
    assert!(left <= 2, "{left} sign-ins are left");

    // Away is not gone: nothing replaces it, here or there.
    laptop.env.stop_readiness_server();
    home.tick();
    home.tick();
    laptop.env.readiness_server();
    home.tick();
    assert_eq!(running(), (1, 1), "{:?}", home.rt.calls());

    // Without it no todo waits for it.
    drop(runner);
    set_runner(&home.env, "max_active_todos", 2.into())?;
    change(&home, "third");
    home.tick();
    assert_eq!(running(), (2, 1), "{:?}", home.rt.calls());
    Ok(())
}

/// What a refused command says.
fn refusal(command: assert_cmd::assert::Assert) -> anyhow::Result<String> {
    let refused = command.failure();
    Ok(String::from_utf8(refused.get_output().stderr.clone())?)
}

/// The part of `text` a test is about, where the rest is another feature's.
fn first_lines(text: &str, count: usize) -> String {
    text.lines().take(count).collect::<Vec<_>>().join("\n")
}

/// `todo` as the computer of `project` has it on record.
fn shown(project: &Tracked, todo: &str) -> anyhow::Result<serde_json::Value> {
    Ok(serde_json::from_str(
        &project.todo(["show", todo, "--json"]),
    )?)
}

#[test]
fn an_orchestrator_on_a_build_computer_works_as_one_at_home() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    crate::common::agent_profiles(&home.env, "roles: {todo-owner: {github_app: author}}");
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    let laptop_service = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "there");
    change(&home, "here");
    assign(&home, "there", "test computer").success();
    home.tick();
    let session = laptop.rt.fake().threads().remove(0);
    let home_service = answering(&cluster, &home, HOME)?;
    let checkout = laptop.rt.worktree(&session).context("its checkout")?;
    let instrukt = |args: &[&str]| {
        laptop
            .env
            .instrukt(&checkout)
            .env("T3CODE_THREAD_ID", laptop.rt.native_id(&session))
            .args(args)
            .assert()
    };
    let work = || -> anyhow::Result<String> {
        let entered = instrukt(&["todo", "work", "there", "--json"]).success();
        let entered: serde_json::Value = serde_json::from_slice(&entered.get_output().stdout)?;
        Ok(entered["pickup"].as_str().unwrap_or_default().to_owned())
    };

    assert_eq!(work()?, "held by this session");
    instrukt(&["todo", "stamp", "there", "--build-started"]).success();
    std::fs::write(checkout.join("parser.rs"), "fn parse() {}\n")?;
    laptop.env.git(&checkout, ["add", "parser.rs"]);
    let message = "feat: parse lists";
    instrukt(&[
        "repo",
        "commit",
        "--todo",
        "there",
        "--review",
        "--human-involved",
        "false",
        "--message",
        message,
    ])
    .success();
    let commit = laptop.env.git(
        &checkout,
        ["log", "-1", "--format=%an%n%(trailers:key=Todo)"],
    );
    assert_eq!(commit.trim(), "instruktai-author[bot]\nTodo: there");

    let hold = ["--hold", "--reason", "Waits.", "--needs-human", "true"];
    instrukt(&[&["todo", "update", "there"][..], &hold].concat()).success();
    assert_eq!(shown(&home, "there")?["ledger"]["hold_reason"], "Waits.");
    instrukt(&["todo", "update", "there", "--release"]).success();
    let raise = |todo: &str| instrukt(&["events", "raise", todo, "--obligation", "Overlaps here."]);
    raise("there").success();
    raise("here").success();
    // The rest of the list is open to it as well.
    instrukt(&["todo", "freeze", "here"]).success();
    instrukt(&["todo", "unfreeze", "here"]).success();
    let delivered = ["todo", "deliver", "there", "--commit", &"a".repeat(40)];
    insta::assert_snapshot!(refusal(instrukt(&delivered))?, @"instrukt: `there` is recorded on your home computer, where its delivery is recorded too");

    // It hands the todo back and later takes it up again.
    instrukt(&["todo", "update", "there", "--unclaim"]).success();
    assert_eq!(shown(&home, "there")?["ledger"]["claimed"], false);
    assert_eq!(work()?, "claimed by this session");

    // A reviewer it starts there approves the commit, and it hands that over.
    let reviewing = laptop
        .env
        .instrukt(&checkout)
        .env("T3CODE_THREAD_ID", laptop.rt.native_id(&session))
        .args(["todo", "attempt", "there", "--role", "build-reviewer"])
        .args(["--procedure", "acme/procedure/review-build"])
        .args(["--args", "there", "--brief", "-"])
        .write_stdin("Review the commit.")
        .assert()
        .success();
    let reviewing: serde_json::Value = serde_json::from_slice(&reviewing.get_output().stdout)?;
    let of = |field: &str| reviewing[field].as_str().unwrap_or_default().to_owned();
    let attempt = reviewing["attempt"].to_string();
    instrukt(&[
        "todo",
        "bind",
        "there",
        "--role",
        "build-reviewer",
        "--attempt",
        &attempt,
        "--session",
        "t3:reviewer",
        "--worktree",
        &of("worktree"),
        "--branch",
        &of("branch"),
        "--base",
        &of("base"),
    ])
    .success();
    for args in [
        &["artifacts", "write", "there", "review-findings", "Sound."][..],
        &[
            "stamp",
            "there",
            "--verdict",
            "approve",
            "--phase",
            "build_review",
        ],
    ] {
        laptop
            .env
            .instrukt(&checkout)
            .env("T3CODE_THREAD_ID", "reviewer")
            .arg("todo")
            .args(args)
            .assert()
            .success();
    }
    let findings = ["verification-findings", "Nothing to run."];
    instrukt(&[&["todo", "artifacts", "write", "there"][..], &findings].concat()).success();
    instrukt(&["todo", "stamp", "there", "--verification", "tier_0_skip"]).success();
    instrukt(&["todo", "stamp", "there", "--finalize-ready"]).success();
    let built = laptop.env.git(&checkout, ["rev-parse", "HEAD"]);
    assert_eq!(home.repo.git(["rev-parse", "there/work"]), built);
    let handed = shown(&home, "there")?;
    let gate = &handed["ledger"]["gates"]["integrate_review_gate"];
    assert_eq!(gate["finalize_stamped"], true, "{gate}");
    assert_eq!(gate["status"], "ready", "{gate}");

    // Once it is on the canonical branch, nothing of it is left behind.
    home.repo
        .git(["push", "-q", "origin", &format!("{}:main", built.trim())]);
    let exchanged = || home.repo.git(["ls-remote", "origin", "refs/instrukt/*"]);
    assert_eq!(exchanged().lines().count(), 1, "{}", exchanged());
    instrukt(&["todo", "update", "there", "--unclaim"]).success();
    drop((home_service, laptop_service));
    laptop.rt.set_status(&session, "ended ok");
    home.repo.git(["fetch", "-q", "origin"]);
    home.todo(["deliver", "there", "--commit", built.trim()]);
    home.tick();
    assert_eq!(exchanged(), "");
    laptop.repo.git(["fetch", "-q", "origin"]);
    laptop.tick();
    assert!(!checkout.exists());
    Ok(())
}

/// `instrukt` in the checkout of `computer`, from the agent session `who`.
fn agent(computer: &Tracked, who: &str, args: &[&str]) -> assert_cmd::assert::Assert {
    computer
        .env
        .instrukt(computer.repo.path())
        .env("T3CODE_THREAD_ID", who)
        .args(args)
        .assert()
}

fn said(command: assert_cmd::assert::Assert) -> anyhow::Result<String> {
    let run = command.success();
    Ok(String::from_utf8(run.get_output().stdout.clone())?)
}

/// The names of the todos the computer of `project` has on record itself.
fn recorded(project: &Tracked) -> anyhow::Result<Vec<String>> {
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let clock = Arc::new(jiff::Timestamp::now);
    let work = Work::new(home, Env::default(), clock, RuntimeRegistry::default());
    let todos = work.stored_work(&ProjectSlug::parse("demo")?)?;
    let mut names: Vec<String> = todos.iter().map(|todo| todo.slug.to_string()).collect();
    names.sort();
    Ok(names)
}

/// The names `instrukt todo list` shows.
fn listed(list: &str) -> Vec<&str> {
    // Below them the home computer explains its board, once it has one.
    let todos = list.lines().take_while(|line| !line.is_empty());
    todos.filter_map(|line| line.split(' ').next()).collect()
}

/// Has the agent `who` on `computer` create the todo `slug`.
fn create(computer: &Tracked, slug: &str, kind: &str) -> assert_cmd::assert::Assert {
    let todo = ["todo", "create", slug, "Thought of there.", "--approved"];
    agent(
        computer,
        "laptop-agent",
        &[&todo[..], &["--kind", kind]].concat(),
    )
}

// spec: project/instrukt/spec/feature/work/todos UC-TD15
#[test]
fn work_starts_on_another_computer_in_the_one_list() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    home.todo([
        "create",
        "here",
        "Later.",
        "--kind",
        "change",
        "--approved",
        "--icebox",
    ]);
    let service = answering(&cluster, &home, HOME)?;

    said(create(&laptop, "more", "change"))?;
    let list = said(agent(&laptop, "laptop-agent", &["todo", "list"]))?;
    let parked = said(agent(
        &laptop,
        "laptop-agent",
        &["todo", "list", "--iceboxed"],
    ))?;
    // The laptop does nothing from here on, and the home computer picks up.
    drop(service);
    home.tick();
    let working = shown(&home, "more")?["ledger"]["claimed"].clone();
    // With the home computer gone nothing is recorded on either.
    let lost = refusal(create(&laptop, "lost", "change"))?;

    assert_eq!(
        (listed(&list), listed(&parked)),
        (vec!["more"], vec!["here"])
    );
    assert_eq!(working, true);
    assert_eq!(home.rt.fake().threads().len(), 1);
    insta::assert_snapshot!(lost, @"instrukt: your home computer keeps the todos of `demo` and cannot be reached: it does not answer; nothing was recorded");
    assert_eq!(recorded(&home)?, ["here", "more"]);
    assert_eq!(recorded(&laptop)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_todo_is_changed_and_approved_from_another_computer() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    change(&home, "here");
    let hold = ["update", "here", "--hold", "--reason", "Waits."];
    home.todo([&hold[..], &["--needs-human", "true"]].concat());
    let _service = answering(&cluster, &home, HOME)?;
    let there = |args: &[&str]| agent(&laptop, "laptop-agent", args);
    let read = |todo: &str| -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::from_str(&said(there(&[
            "todo", "show", todo, "--json",
        ]))?)?)
    };

    said(there(&[
        "todo",
        "artifacts",
        "write",
        "here",
        "log",
        "Noted there.",
    ]))?;
    assert_eq!(
        home.todo(["artifacts", "read", "here", "log"]).trim_end(),
        "Noted there."
    );
    assert_eq!(read("here")?, shown(&home, "here")?);
    said(there(&["todo", "freeze", "here"]))?;
    assert_eq!(shown(&home, "here")?["record"]["status"], "iceboxed");
    said(there(&["todo", "unfreeze", "here"]))?;
    let identity = read("here")?["record"]["id"].clone();
    let retained = format!("here@{}", identity.as_str().context("an identity")?);
    said(there(&["todo", "remove", "here"]))?;
    assert_eq!(read(&retained)?["record"]["status"], "removed");
    said(there(&["todo", "reactivate", "here"]))?;
    assert_eq!(shown(&home, "here")?["record"]["status"], "active");
    said(there(&["todo", "update", "here", "--release"]))?;
    let place = ["todo", "update", "here", "--computer", "home"];
    insta::assert_snapshot!(said(there(&place))?.trim_end(), @"here starts on your home computer next");

    // A person approves there, after an independent review, as at home.
    said(create(&laptop, "idea", "feature"))?;
    said(there(&[
        "todo",
        "artifacts",
        "write",
        "idea",
        "prd",
        "The plan.",
    ]))?;
    let approve = ["todo", "stamp", "idea", "--prd-approved", "--by", "human"];
    let approve = [
        &approve[..],
        &["--reason", "\"Yes\" (2030-01-01T00:00:00Z)"],
    ]
    .concat();
    let unreviewed = refusal(there(&approve))?;
    let report = [
        "todo",
        "artifacts",
        "write",
        "idea",
        "prd-review-findings",
        "Sound.",
    ];
    said(agent(&laptop, "reviewer", &report))?;
    let verdict = [
        "todo",
        "stamp",
        "idea",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ];
    said(agent(&laptop, "reviewer", &verdict))?;
    said(there(&approve))?;
    insta::assert_snapshot!(unreviewed, @"instrukt: approving the PRD requires a current independent `prd_review` verdict `approve` of the current prd (sha256:8fe5cea302b55eedcdf6be44565e119bad4f877508c76726e09b0d69e6c0ba5f) and `prd-review-findings`: no `prd_review` verdict is recorded");
    let gate = &shown(&home, "idea")?["ledger"]["gates"]["prd_approval"]["status"];
    assert_eq!(gate, "approved", "{gate}");
    Ok(())
}

#[test]
fn a_defect_is_reported_from_another_computer() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    let _service = answering(&cluster, &home, HOME)?;
    let there = |args: &[&str]| agent(&laptop, "laptop-agent", args);
    let read = |args: &[&str]| -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::from_str(&said(there(args))?)?)
    };

    said(there(&[
        "bugs", "suppress", "a signal", "--reason", "Known.",
    ]))?;
    let bug = ["bugs", "report", "--approved", "The parser drops a list."];
    said(there(&[&bug[..], &["--slug", "fix-list"]].concat()))?;

    let open =
        serde_json::json!([{"slug": "fix-list", "status": "active", "phase": "not started"}]);
    assert_eq!(read(&["bugs", "list", "--json"])?, open);
    let known = read(&["bugs", "suppressions", "--json"])?;
    assert_eq!(known[0]["signal"], "a signal", "{known}");
    assert_eq!(recorded(&home)?, ["fix-list"]);
    let known_at_home = home
        .env
        .instrukt(home.repo.path())
        .args(["bugs", "suppressions", "--json"])
        .output()?;
    let known_at_home: serde_json::Value = serde_json::from_slice(&known_at_home.stdout)?;
    assert_eq!(known_at_home, known);
    Ok(())
}

// spec: project/instrukt/spec/feature/work/todos UC-TD16
#[test]
fn a_project_started_on_another_computer_keeps_its_todos_there() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = (Tracked::without_nats(true), Tracked::without_nats(true));
    fleet::join_cluster(&home.env, &cluster, HOME);
    fleet::join_cluster(&laptop.env, &cluster, LAPTOP);
    set_runner(&laptop.env, "build_computer", true.into())?;
    // The home computer works on other projects and does not have this one.
    let published = Home::at_user_home(home.env.home().to_path_buf()).publication_state_dir();
    std::fs::remove_dir_all(published)?;

    // Whether the home computer has a list of it is asked once.
    let alone = refusal(create(&laptop, "first", "change"))?;
    let service = answering(&cluster, &home, HOME)?;
    said(create(&laptop, "first", "change"))?;
    drop(service);
    said(create(&laptop, "second", "change"))?;
    laptop.tick();

    insta::assert_snapshot!(alone, @"instrukt: your home computer cannot be reached, so it is not known where the todos of `demo` are kept; nothing was recorded");
    assert_eq!(laptop.rt.fake().threads().len(), 2);
    assert_eq!(recorded(&laptop)?, ["first", "second"]);

    // Set up on the home computer later, the project gets no second list.
    sync(&home.env, &home.repo);
    let _service = answering(&cluster, &laptop, LAPTOP)?;
    let doubled = ["create", "third", "Draw.", "--kind", "change", "--approved"];
    let doubled = home
        .env
        .instrukt(home.repo.path())
        .arg("todo")
        .args(doubled)
        .assert();
    insta::assert_snapshot!(refusal(doubled)?, @"instrukt: the todos of `demo` are kept on Test computer, where the project was started; use them there");
    Ok(())
}

#[test]
fn looking_at_a_list_that_has_no_todo_yet_settles_no_computer_for_it() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = (Tracked::without_nats(false), Tracked::without_nats(false));
    fleet::join_cluster(&home.env, &cluster, HOME);
    fleet::join_cluster(&laptop.env, &cluster, LAPTOP);
    set_runner(&laptop.env, "build_computer", true.into())?;
    drop_global(&laptop.env, "llm")?;
    let published = Home::at_user_home(home.env.home().to_path_buf()).publication_state_dir();
    std::fs::remove_dir_all(published)?;
    let _services = (
        answering(&cluster, &home, HOME)?,
        answering(&cluster, &laptop, LAPTOP)?,
    );

    // Only the laptop has the project, and it could not keep its list.
    said(agent(&laptop, "laptop-agent", &["todo", "list"]))?;
    let unready = refusal(create(&laptop, "first", "change"))?;
    sync(&home.env, &home.repo);
    change(&home, "at-home");
    said(create(&laptop, "there", "change"))?;

    insta::assert_snapshot!(unready, @"instrukt: todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)");
    assert_eq!(recorded(&home)?, ["at-home", "there"]);
    assert_eq!(recorded(&laptop)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn todos_from_before_a_computer_joined_are_named_and_not_worked_on() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = (Tracked::without_nats(false), Tracked::without_nats(true));
    fleet::join_cluster(&home.env, &cluster, HOME);
    fleet::join_cluster(&laptop.env, &cluster, LAPTOP);
    change(&home, "kept");
    change(&laptop, "older");
    set_runner(&laptop.env, "build_computer", true.into())?;
    // What installing says of this project and of the todos module.
    let installation = || -> anyhow::Result<Vec<String>> {
        let mut check = laptop.env.instrukt(laptop.repo.path());
        let checked = check.args(["install", "--check", "--json"]).output()?;
        let report: serde_json::Value = serde_json::from_slice(&checked.stdout)?;
        let said = ["findings", "notices"].map(|part| report[part].as_array().cloned());
        let said = said.into_iter().flatten().flatten();
        let said = said.filter_map(|line| line.as_str().map(str::to_owned));
        let ours = |line: &String| line.contains("`modules.todos`") || line.contains("demo:");
        Ok(said
            .filter(ours)
            .map(|line| laptop.env.normalized_text(&line))
            .collect())
    };
    drop_global(&laptop.env, "llm")?;
    let undecided = installation()?;

    let _service = answering(&cluster, &home, HOME)?;
    laptop.tick();
    let list = said(agent(&laptop, "laptop-agent", &["todo", "list"]))?;
    laptop.tick();
    let settled = installation()?;

    insta::assert_debug_snapshot!(undecided, @r#"
    [
        "[TMP]/home/.instrukt/instrukt.yaml `modules.todos`: todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)",
        "[TMP]/demo/instrukt.yaml `modules.todos`: todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)",
    ]
    "#);
    insta::assert_debug_snapshot!(settled, @r#"
    [
        "project demo: its todos are kept on your home computer, and open ones from before are only here: older; create anew what you still want",
    ]
    "#);
    assert_eq!(listed(&list), ["kept"]);
    assert_eq!(laptop.rt.fake().threads().len(), 0);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS6
#[test]
fn a_small_change_made_on_another_computer_is_reviewed_and_handed_in_at_home() -> anyhow::Result<()>
{
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    let service = answering(&cluster, &home, HOME)?;
    let checkout = laptop.env.path("small-change");
    let folder = checkout.to_str().context("a UTF-8 path")?;
    laptop.repo.git([
        "worktree",
        "add",
        "-q",
        "-b",
        "fix/typo",
        folder,
        "origin/main",
    ]);
    let by = |who: &str, args: &[&str], report: &str| {
        laptop
            .env
            .instrukt(&checkout)
            .env("T3CODE_THREAD_ID", who)
            .args(args)
            .write_stdin(report.to_owned())
            .assert()
    };
    std::fs::write(checkout.join("NOTES.md"), "Fixed.\n")?;
    laptop.env.git(&checkout, ["add", "NOTES.md"]);
    let commit = ["repo", "commit", "--review", "--message", "fix: a typo"];
    said(by("author", &commit, ""))?;
    let head = laptop.env.git(&checkout, ["rev-parse", "HEAD"]);
    let base = laptop.env.git(&checkout, ["rev-parse", "HEAD~1"]);
    let (head, base) = (head.trim(), base.trim());
    let verdict = ["review", "record", "--head", head, "--base", base];
    let approve = [&verdict[..], &["--verdict", "approve", "--report", "-"]].concat();

    let own = refusal(by("author", &approve, "Fine by me."))?;
    said(by("reviewer", &approve, "Sound."))?;
    said(by("author", &["repo", "submit"], ""))?;
    drop(service);

    insta::assert_snapshot!(own.replace(head, "[HEAD]"), @"instrukt: session t3:author authored reviewed commits [HEAD]; the review needs a session none of them names");
    // All integration needs is at home while the other computer is away.
    let kept = review::evidence(
        &Home::at_user_home(home.env.home().to_path_buf()),
        &ProjectSlug::parse("demo")?,
        &CommitSha::parse(head).map_err(anyhow::Error::msg)?,
    )?;
    let kept = kept
        .current()
        .map(|version| (version.verdict, version.report.as_str()));
    assert_eq!(kept, Some((review::Verdict::Approve, "Sound.")));
    assert_eq!(home.repo.git(["cat-file", "-t", head]).trim(), "commit");
    assert_eq!(submissions(&home)?, [format!("fix/typo {head}")]);
    assert_eq!(submissions(&laptop)?, Vec::<String>::new());
    assert_eq!(
        home.repo.git(["ls-remote", "origin", "refs/instrukt/*"]),
        ""
    );
    // Its own computer frees the worktree once the work is on main.
    home.repo
        .git(["push", "-q", "origin", &format!("{head}:main")]);
    laptop.repo.git(["fetch", "-q", "origin"]);
    laptop.tick();
    assert!(!checkout.exists());
    Ok(())
}

/// The branch and commit of each worktree this computer announced to its
/// integrator.
fn submissions(project: &Tracked) -> anyhow::Result<Vec<String>> {
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let db = instrukt_core::state_db::StateRead::open(&home)?.context("a state database")?;
    let mut read = db.conn().prepare(
        "SELECT json_extract(envelope, '$.data.branch') || ' ' || json_extract(envelope, '$.data.head')
         FROM events WHERE name = 'runner.worktree_submitted'",
    )?;
    let rows = read.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What `instrukt todo update` answers in the checkout of `project`.
fn assign(project: &Tracked, todo: &str, computer: &str) -> assert_cmd::assert::Assert {
    project
        .env
        .instrukt(project.repo.path())
        .args(["todo", "update", todo, "--computer", computer])
        .assert()
}

#[test]
fn no_other_computer_is_used_while_the_server_does_not_say_truly_who_speaks() -> anyhow::Result<()>
{
    // This server admits any key and lets each do everything.
    let cluster = NatsServer::new();
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);
    let _runner = fleet::evaluation_runner(&laptop.env);
    change(&home, "stays");

    home.tick();

    assert_eq!((home.rt.started_count(), laptop.rt.started_count()), (1, 0));
    let told = home
        .env
        .instrukt(home.repo.path())
        .args(["fleet", "computers"])
        .assert();
    insta::assert_snapshot!(refusal(told)?, @"instrukt: no other computer is used: the messaging server lets a computer speak or listen under another one's name");
    Ok(())
}

#[test]
fn a_build_computer_cannot_pass_another_linked_one_off_as_its_own() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    let undesignated = Tracked::without_nats(false);
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _links::link(&home.env, &undesignated.env);
    _room::load(&laptop.env, 32, 0.0);
    let honest = answering(&cluster, &laptop, LAPTOP)?;
    let Offer::Open(mut offer) = offer_of(&cluster, LAPTOP)? else {
        anyhow::bail!("the laptop takes no todo");
    };
    drop(honest);
    offer.place.environment = _links::environment(&undesignated.env.path("t3-readiness"));
    let laptop_id = MachineId::parse(LAPTOP).context("a machine id")?;
    let mut listener = Peers::new(cluster.client_of(LAPTOP), laptop_id).listen()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let offering = std::thread::spawn(move || -> Result<(), PeerError> {
        while !stopping.load(Ordering::Relaxed) {
            listener.answer_next(Duration::from_millis(200), |question: Question| {
                let answer = match serde_json::from_slice(&question.body).ok()? {
                    PeerMessage::Offer { .. } => {
                        serde_json::to_vec(&Offer::Open(offer.clone())).ok()?
                    }
                    PeerMessage::Host(_) => serde_json::to_vec(&HostReply::Hosted).ok()?,
                    _ => b"[]".to_vec(),
                };
                Some(answer)
            })?;
        }
        Ok(())
    });
    change(&home, "first");

    home.tick();

    stop.store(true, Ordering::Relaxed);
    assert!(offering.join().is_ok_and(|answered| answered.is_ok()));
    let started = [&home, &laptop, &undesignated].map(|at| at.rt.started_count());
    assert_eq!(started, [1, 0, 0], "{:?}", undesignated.rt.calls());
    Ok(())
}

#[test]
fn a_company_environment_is_no_build_computer_and_uses_none() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    let _laptop = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "stays");
    let settings = format!(
        "schema_version: {}\ncompany: acme\n",
        instrukt_core::config::COMPANY_SCHEMA_VERSION
    );
    instrukt_core::fsx::write(home.env.home().join("company.yaml"), settings.as_bytes())?;
    let run = |args: &[&str]| {
        let command = home.env.instrukt(home.repo.path()).args(args).assert();
        Ok::<_, anyhow::Error>(home.env.normalized_text(&refusal(command)?))
    };

    insta::assert_snapshot!(run(&["fleet", "computers"])?, @"instrukt: no other computer is used: this is a company's environment");
    let chosen = ["todo", "update", "stays", "--computer", LAPTOP];
    insta::assert_snapshot!(run(&chosen)?, @"instrukt: no other computer can be used here: this is a company's environment");
    set_runner(&home.env, "build_computer", true.into())?;
    let judged = home
        .env
        .instrukt(home.repo.path())
        .args(["config", "validate", "--global"])
        .assert()
        .failure();
    insta::assert_snapshot!(first_lines(&home.env.normalized_stdout(&judged), 1), @"[TMP]/home/.instrukt/instrukt.yaml: runner.build_computer: a company's environment cannot be a build computer");
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/build-computers UC-BC5
#[test]
fn a_person_can_choose_the_computer_a_todo_runs_on() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    let runner = answering(&cluster, &laptop, LAPTOP)?;
    let running = || (home.rt.started_count(), laptop.rt.started_count());
    // The laptop would decline: it is under pressure.
    _room::grade(&laptop.env, "cpu", "severe");
    change(&home, "chosen");
    change(&home, "stays");

    let told = assign(&home, "chosen", "test computer").success();
    let told = String::from_utf8(told.get_output().stdout.clone())?;
    insta::assert_snapshot!(told.trim_end(), @"chosen starts on Test computer next");
    home.tick();
    assert_eq!(running(), (1, 1), "{:?}", laptop.rt.calls());
    insta::assert_snapshot!(first_lines(&home.todo(["list"]), 2), @r#"
    chosen · change · active · claimed here · on Test computer
    stays · change · active · claimed here
    "#);
    insta::assert_snapshot!(refusal(assign(&home, "chosen", "home"))?, @"instrukt: the todo already started; its computer is chosen before that");

    // Home works on its one todo; a person's choice stands above that.
    change(&home, "here");
    assign(&home, "here", "home").success();
    home.tick();
    assert_eq!(running(), (2, 1));

    drop(runner);
    change(&home, "refused");
    insta::assert_snapshot!(refusal(assign(&home, "refused", LAPTOP))?, @"instrukt: `bbbbbbbbbbbbbbbb` is away: it does not answer");
    assert!(shown(&home, "refused")?["computer"].is_null());
    Ok(())
}

#[test]
fn a_start_whose_answer_never_came_does_not_strand_the_todo() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (mut home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);
    let _runner = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "taken");
    // It starts there, but the laptop is gone before it can say so.
    laptop.rt.start_without_printing_ids();
    home.tick();
    laptop.env.stop_readiness_server();
    assert_eq!(laptop.rt.started_count(), 1, "{:?}", laptop.rt.calls());

    let left = jiff::Timestamp::now();
    home.tick_at(&(left + jiff::SignedDuration::from_mins(80)).to_string());
    assert_eq!(home.rt.started_count(), 0, "it may come back");
    home.tick_at(&(left + jiff::SignedDuration::from_mins(91)).to_string());
    home.tick_at(&(left + jiff::SignedDuration::from_mins(92)).to_string());
    assert_eq!(home.rt.started_count(), 1, "{:?}", home.rt.calls());
    assert!(shown(&home, "taken")?["computer"].is_null());
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/build-computers UC-BC2
#[test]
fn a_build_computer_takes_a_project_it_has_the_code_of_without_a_check() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&home.env, "max_active_todos", 9.into())?;
    let unmet = || -> anyhow::Result<Vec<String>> {
        let check = laptop
            .env
            .instrukt(laptop.repo.path())
            .args(["install", "--check", "--json"])
            .output()?;
        let report: serde_json::Value = serde_json::from_slice(&check.stdout)?;
        let findings = report["findings"].as_array().context("findings")?;
        Ok(findings
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|finding| laptop.env.normalized_text(finding))
            .collect())
    };
    let undesignated = unmet()?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    // Its todos are screened at home, so installing asks for nothing of that here.
    let designated = unmet()?;
    let dropped: Vec<_> = undesignated
        .iter()
        .filter(|finding| !designated.contains(finding))
        .map(String::as_str)
        .collect();
    insta::assert_snapshot!(dropped.join("\n"), @r"
    [TMP]/home/.instrukt/instrukt.yaml `modules.todos`: todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)
    [TMP]/demo/instrukt.yaml `modules.todos`: todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)
    ");
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);

    // The project's documentation is ahead of a todo only its home knows of.
    let planned = "---\ndescription: Lists.\n---\n\n# Lists — Spec\n\n\
        ## What it is\n\nThe current lists.\n\n## Canonical fields\n\nNone.\n\n\
        <!-- planned:first -->\nDepth everywhere.\n<!-- /planned:first -->\n";
    home.repo
        .write("docs/project/spec/lists.md", planned)
        .write(
            "docs/project/index.yaml",
            "listed: [project/demo/spec/lists]\n",
        );
    home.repo.commit("docs: write ahead");
    home.repo.git(["push", "--quiet", "origin", "main"]);

    let remotes = laptop.env.path("remotes");
    std::fs::create_dir_all(remotes.join("acme"))?;
    let origin = home.repo.git(["remote", "get-url", "origin"]);
    std::os::unix::fs::symlink(origin.trim(), remotes.join("acme/demo.git"))?;
    redirect_github(&laptop.env, &remotes)?;

    let laptop_home = Home::at_user_home(laptop.env.home().to_path_buf());
    let published = laptop_home.publication_state_dir();
    std::fs::remove_dir_all(&published)?;
    t3_readiness::withdraw_project(laptop.env.home(), laptop.repo.path());
    _clone::hold(&laptop.env);

    let _runner = answering(&cluster, &laptop, LAPTOP)?;
    let running = || (home.rt.started_count(), laptop.rt.started_count());

    // Without the project's code it starts fetching through its runtime and
    // declines meanwhile, so the first todo starts at home without waiting.
    change(&home, "first");
    home.tick();
    assert_eq!(running(), (1, 0));
    change(&home, "chosen");
    insta::assert_snapshot!(
        refusal(assign(&home, "chosen", "test computer"))?,
        @"instrukt: `test computer` cannot take the todo: it is fetching `demo`"
    );
    insta::assert_snapshot!(
        computers(&home, ["computers"])?.trim_end(),
        @r"
        Test computer · build computer
          demo · fetching
        "
    );

    // Once the clone finishes in T3, the build computer's worker observes it
    // and publishes it on its own into T3's own projects folder without any
    // second offer in between.
    _clone::release(&laptop.env);
    let demo = ProjectSlug::parse("demo")?;
    wait_until(
        "build computer publishes fetched project",
        Duration::from_secs(30),
        || {
            instrukt_core::publication::PublishedRecord::load(&laptop_home, &demo)
                .ok()
                .flatten()
                .is_some()
        },
    );
    let record = instrukt_core::publication::PublishedRecord::load(&laptop_home, &demo)?
        .context("published record for fetched project")?;
    let t3_projects =
        std::path::Path::new(laptop.env.injected("T3CODE_HOME").context("T3CODE_HOME")?)
            .join("projects");
    assert!(
        record.checkout.starts_with(&t3_projects),
        "fetched checkout {} must live inside T3's projects folder {}",
        record.checkout.display(),
        t3_projects.display()
    );
    insta::assert_snapshot!(computers(&home, ["computers"])?.trim_end(), @"Test computer · build computer");
    home.todo(["freeze", "chosen"]);

    // Now the later todo starts on the build computer without any check first.
    change(&home, "second");
    home.tick();
    assert_eq!(running(), (1, 1), "{:?}", laptop.rt.calls());
    laptop.tick();
    assert_eq!(laptop.rt.fake().threads().len(), 1, "only the todo's own");
    Ok(())
}

/// Rewrites GitHub URLs in `env`'s isolated `.gitconfig` to `remotes/` so
/// clones stay offline and local.
fn redirect_github(env: &TestEnv, remotes: &std::path::Path) -> anyhow::Result<()> {
    use std::io::Write as _;
    let mut cfg = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(env.home().join(".gitconfig"))?;
    writeln!(
        cfg,
        "\n[url \"{}/\"]\n\tinsteadOf = git@github.com:\n\tinsteadOf = https://github.com/",
        remotes.display()
    )?;
    Ok(())
}

#[test]
fn a_failed_project_fetch_is_reported_and_waits_before_retrying() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);

    let remotes = laptop.env.path("remotes");
    std::fs::create_dir_all(&remotes)?;
    redirect_github(&laptop.env, &remotes)?;
    let laptop_home = Home::at_user_home(laptop.env.home().to_path_buf());
    std::fs::remove_dir_all(laptop_home.publication_state_dir())?;
    t3_readiness::withdraw_project(laptop.env.home(), laptop.repo.path());

    // Omit `github.repository` on the home checkout so the offer must derive
    // `acme/demo` from the tracked remote instead of an explicit setting.
    let config_path = home.repo.path().join("instrukt.yaml");
    let without_repo: String = std::fs::read_to_string(&config_path)?
        .lines()
        .filter(|line| !line.starts_with("github:"))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&config_path, without_repo)?;
    home.repo
        .git(["remote", "set-url", "origin", "git@127.0.0.1:acme/demo.git"]);

    let _runner = answering(&cluster, &laptop, LAPTOP)?;
    let write_tokens = || {
        laptop
            .rt
            .calls()
            .iter()
            .filter(|call| call.contains("source-control:write"))
            .count()
    };

    // Without a named repository, the build computer declines for lacking the
    // code and starts no fetch.
    assert_eq!(
        offer_of(&cluster, LAPTOP)?,
        Offer::Closed {
            reason: "it does not have the project's code".into(),
        }
    );
    assert_eq!(write_tokens(), 0);

    // With a repository derived from the tracked remote that cannot be cloned,
    // the worker records the failure on its own and waits before retrying.
    change(&home, "first");
    home.tick();
    let mut listed = String::new();
    wait_until(
        "failed fetch shown by fleet computers",
        Duration::from_secs(30),
        || {
            listed = computers(&home, ["computers"]).unwrap_or_default();
            listed.contains("demo · could not fetch: ")
        },
    );

    change(&home, "chosen");
    let denied = refusal(assign(&home, "chosen", "test computer"))?;
    assert!(
        denied.contains("it could not fetch `demo`: "),
        "unexpected refusal: {denied}"
    );

    // A later round within the cooldown must not start or retry the clone again.
    assert_eq!(write_tokens(), 1);
    change(&home, "second");
    home.tick();
    assert_eq!(
        write_tokens(),
        1,
        "a failed clone must not be retried every round"
    );
    Ok(())
}

#[test]
fn a_failed_project_publication_stays_visible_and_waits_before_retrying() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);

    // Serve a valid repository whose `instrukt.yaml` names a different project
    // slug so T3 finishes cloning and `publication::sync` rejects it.
    let wrong = laptop.env.git_repo("wrong-project");
    wrong.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: other\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    wrong.commit("init: wrong project slug");
    let remotes = laptop.env.path("remotes");
    std::fs::create_dir_all(remotes.join("acme"))?;
    let bare = remotes.join("acme/demo.git");
    wrong.git([
        "clone",
        "-q",
        "--bare",
        ".",
        bare.to_str().context("utf-8")?,
    ]);
    redirect_github(&laptop.env, &remotes)?;

    let laptop_home = Home::at_user_home(laptop.env.home().to_path_buf());
    std::fs::remove_dir_all(laptop_home.publication_state_dir())?;
    t3_readiness::withdraw_project(laptop.env.home(), laptop.repo.path());

    let _runner = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "first");
    home.tick();
    let expected = "the cloned repository is project `other`, not `demo`";
    let mut listed = String::new();
    wait_until("failed publication shown", Duration::from_secs(30), || {
        listed = computers(&home, ["computers"]).unwrap_or_default();
        listed.contains(&format!("demo · could not fetch: {expected}"))
    });

    let other = ProjectSlug::parse("other")?;
    let published = PublishedRecord::load(&laptop_home, &other)?;
    assert!(published.is_none(), "nothing of the other project is taken");

    let clone_calls = || {
        laptop
            .rt
            .calls()
            .iter()
            .filter(|call| call.contains("instrukt-project-clone"))
            .count()
    };
    let calls_before = clone_calls();

    // Subsequent offers and assignments keep reporting the publication failure
    // instead of flipping back to `fetching` or re-running the worker.
    change(&home, "chosen");
    insta::assert_snapshot!(
        refusal(assign(&home, "chosen", "test computer"))?,
        @"instrukt: `test computer` cannot take the todo: it could not fetch `demo`: the cloned repository is project `other`, not `demo`"
    );
    insta::assert_snapshot!(
        computers(&home, ["computers"])?.trim_end(),
        @r"
        Test computer · build computer
          demo · could not fetch: the cloned repository is project `other`, not `demo`
        "
    );
    change(&home, "second");
    home.tick();
    assert_eq!(
        clone_calls(),
        calls_before,
        "a failed publication must not retry on every offer within cooldown"
    );
    Ok(())
}

/// Starts a single `taken` change on the linked build computer and returns its
/// cluster, computers, background runner, and laptop worktree/session handles.
fn started_on_laptop() -> anyhow::Result<(
    NatsServer,
    Tracked,
    Tracked,
    fleet::Runner,
    String,
    std::path::PathBuf,
)> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    _room::load(&laptop.env, 32, 0.0);
    let runner = answering(&cluster, &laptop, LAPTOP)?;
    change(&home, "taken");
    home.tick();
    let session = laptop.rt.fake().threads().remove(0);
    let worktree = laptop.rt.worktree(&session).context("its worktree")?;
    let native_id = laptop.rt.native_id(&session);
    Ok((cluster, home, laptop, runner, native_id, worktree))
}

// spec: project/instrukt/spec/feature/runner/build-computers UC-BC4
#[test]
fn a_todo_goes_on_at_home_once_its_computer_was_away_for_ninety_minutes() -> anyhow::Result<()> {
    // Run the two independent UC-BC4 branches concurrently (held human-wait
    // exclusion vs active 90-minute absence transfer) so both keep full
    // 5-minute tick resolution without doubling serial wall-clock time.
    let late = std::thread::scope(|scope| -> anyhow::Result<String> {
        let held_branch = scope.spawn(|| -> anyhow::Result<()> {
            let (cluster, mut home, laptop, _runner, native_id, worktree) = started_on_laptop()?;
            let there = |args: &[&str]| {
                laptop
                    .env
                    .instrukt(&worktree)
                    .env("T3CODE_THREAD_ID", &native_id)
                    .arg("todo")
                    .args(args)
                    .assert()
            };
            // While it waits for its developer, no absence takes the todo away.
            let left = jiff::Timestamp::now();
            home.todo([
                "update",
                "taken",
                "--hold",
                "--reason",
                "Which parser?",
                "--needs-human",
                "true",
            ]);
            laptop.env.stop_readiness_server();
            for minutes in (0..=95).step_by(5) {
                let at = left + jiff::SignedDuration::from_mins(minutes);
                home.tick_at(&at.to_string());
            }
            // Release while still away: if held waiting time had counted toward
            // the 90-minute limit, the unheld away look at 100m would trigger
            // takeover immediately.
            home.todo(["update", "taken", "--release"]);
            let at = left + jiff::SignedDuration::from_mins(100);
            home.tick_at(&at.to_string());
            assert_eq!(
                home.rt.started_count(),
                0,
                "waiting time did not count toward the 90-minute absence"
            );
            laptop.env.readiness_server();
            home.tick();
            assert_eq!(home.rt.started_count(), 0, "it goes on where it was");
            let _service = answering(&cluster, &home, HOME)?;
            there(&["stamp", "taken", "--build-started"]).success();
            Ok(())
        });

        let away_branch = scope.spawn(|| -> anyhow::Result<String> {
            let (cluster, mut home, laptop, _runner, native_id, worktree) = started_on_laptop()?;
            let there = |args: &[&str]| {
                laptop
                    .env
                    .instrukt(&worktree)
                    .env("T3CODE_THREAD_ID", &native_id)
                    .arg("todo")
                    .args(args)
                    .assert()
            };
            laptop.env.git(
                &worktree,
                ["commit", "-q", "--allow-empty", "-m", "built there"],
            );
            let service = answering(&cluster, &home, HOME)?;
            there(&["stamp", "taken", "--build-started"]).success();
            drop(service);
            let built = laptop.env.git(&worktree, ["rev-parse", "HEAD"]);

            // Home sees what was done there while the laptop is still present.
            home.tick();
            home.tick();

            laptop.env.stop_readiness_server();
            let left = jiff::Timestamp::now();
            let mut look = |minutes: i64| {
                let at = left + jiff::SignedDuration::from_mins(minutes);
                home.tick_at(&at.to_string());
                home.rt.started_count()
            };
            for minutes in (0..90).step_by(5) {
                assert_eq!(look(minutes), 0, "after {minutes} minutes");
            }
            assert_eq!(look(90), 1);
            assert_eq!(look(91), 1, "one successor");
            let successor = home.rt.fake().threads().remove(0);
            let here = home.rt.worktree(&successor).context("its worktree")?;
            assert_eq!(home.rt.branch(&successor).as_deref(), Some("taken/work"));
            assert_eq!(home.env.git(&here, ["rev-parse", "HEAD"]), built);

            laptop.env.readiness_server();
            let _service = answering(&cluster, &home, HOME)?;
            laptop.env.git(
                &worktree,
                ["commit", "-q", "--allow-empty", "-m", "too late"],
            );
            let late = refusal(there(&["stamp", "taken", "--build-started"]))?;
            assert_eq!(home.env.git(&here, ["rev-parse", "HEAD"]), built);
            Ok(late)
        });

        held_branch
            .join()
            .map_err(|_| anyhow::anyhow!("held-branch thread panicked"))??;
        away_branch
            .join()
            .map_err(|_| anyhow::anyhow!("away-branch thread panicked"))?
    })?;
    insta::assert_snapshot!(late, @"instrukt: this todo was continued elsewhere while its computer was away; nothing was recorded");
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/build-computers UC-BC6
#[test]
fn a_computer_under_pressure_starts_no_todo_until_the_pressure_has_passed() -> anyhow::Result<()> {
    let home = Tracked::new(true);
    set_runner(&home.env, "max_active_todos", 2.into())?;
    change(&home, "first");
    home.tick();
    assert_eq!(home.rt.started_count(), 1);

    _room::grade(&home.env, "cpu", "elevated");
    change(&home, "second");
    home.tick();
    let running = home.rt.fake().threads().remove(0);
    assert_eq!(home.rt.started_count(), 1, "{:?}", home.rt.calls());
    assert_eq!(home.rt.message_count(&running), 1, "it goes on undisturbed");

    _room::grade(&home.env, "cpu", "none");
    home.tick();
    assert_eq!(home.rt.started_count(), 2, "{:?}", home.rt.calls());
    Ok(())
}

#[test]
fn a_todo_starts_on_the_computer_with_the_most_room() -> anyhow::Result<()> {
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&home.env, "max_active_todos", 3.into())?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    let _runner = answering(&cluster, &laptop, LAPTOP)?;
    let running = || (home.rt.started_count(), laptop.rt.started_count());

    _room::load(&home.env, 8, 0.5);
    _room::load(&laptop.env, 16, 0.1);
    change(&home, "first");
    home.tick();
    assert_eq!(running(), (0, 1), "the laptop has more room");

    _room::grade(&laptop.env, "memory", "severe");
    change(&home, "second");
    home.tick();
    assert_eq!(running(), (1, 1), "the laptop has none");
    Ok(())
}

#[test]
fn a_running_home_computer_records_a_command_from_the_computer_a_todo_runs_on() -> anyhow::Result<()>
{
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let project = Project::new();
    fleet::join_cluster(&project.env, &cluster, HOME);
    project.create("placed", "change", "Run me elsewhere.");
    project.ensure_synced();
    let (work, demo) = record(&project)?;
    let slug = TodoSlug::parse("placed")?;
    let laptop = MachineId::parse(LAPTOP).context("a machine id")?;
    let generation = work.place(&demo, &slug, Some(&laptop))?;
    let todo = work
        .show(
            &demo,
            &TodoAddress {
                slug: slug.clone(),
                identity: None,
            },
        )?
        .record
        .id;
    let _runner = fleet::evaluation_runner(&project.env);
    let elsewhere = Peers::new(cluster.client_of(LAPTOP), laptop);

    let reply = send(
        &elsewhere,
        &MachineId::parse(HOME).context("a machine id")?,
        &RemoteRequest {
            project: demo.slug.clone(),
            todo: Some(todo),
            slug: Some(slug),
            identity: None,
            generation: Some(generation),
            build_computer: false,
            command: "one".into(),
            session: Some(SessionRef::parse("t3:elsewhere")?),
            checkout: None,
            operation: RemoteOperation::WriteArtifact {
                name: "log".into(),
                content: "Written on the laptop.".into(),
            },
        },
        Duration::from_secs(5),
        12,
    )?;

    assert!(
        matches!(
            reply,
            RemoteReply::Done { .. } | RemoteReply::AlreadyApplied { .. }
        ),
        "{reply:?}"
    );
    let log = project.ok(["artifacts", "read", "placed", "log"]);
    assert_eq!(log.trim_end(), "Written on the laptop.");
    Ok(())
}

#[test]
fn unlimited_build_computer_keeps_wire_offer_compatible_and_admits_past_five() -> anyhow::Result<()>
{
    use instrukt_runner::interfaces::UNLIMITED_PLACES;

    // Mixed-version wire compatibility: an earlier home computer parses
    // `OpenOffer` with a required non-null integer `places: usize`.
    #[derive(serde::Deserialize)]
    struct LegacyOpenOffer {
        places: usize,
        idle_cores: f64,
    }

    // End-to-end: with `runner.max_active_todos` omitted on both home and build
    // computer, the build computer's live wire offer stays deserializable by an
    // earlier home computer and six ready todos start without hitting 5.
    let cluster = NatsServer::shared_by(&[HOME, LAPTOP, ASKER]);
    let (home, laptop) = home_and_laptop(&cluster)?;
    set_runner(&laptop.env, "build_computer", true.into())?;
    _links::link(&home.env, &laptop.env);
    let _runner = answering(&cluster, &laptop, LAPTOP)?;

    _room::load(&home.env, 4, 0.75);
    _room::load(&laptop.env, 16, 0.1);

    let live_offer = offer_of(&cluster, LAPTOP)?;
    let raw: serde_json::Value = serde_json::to_value(&live_offer)?;
    let legacy: LegacyOpenOffer = serde_json::from_value(raw["open"].clone())?;
    assert_eq!(legacy.places, UNLIMITED_PLACES);
    assert!(legacy.places > 5);
    assert!(legacy.idle_cores > 10.0);

    for index in 1..=6 {
        change(&home, &format!("remote-{index}"));
    }
    home.tick();
    assert_eq!(
        home.rt.started_count() + laptop.rt.started_count(),
        6,
        "home={} laptop={}",
        home.rt.started_count(),
        laptop.rt.started_count()
    );
    assert_eq!(
        laptop.rt.started_count(),
        6,
        "unlimited build computer with more idle cores should start all 6 todos"
    );
    Ok(())
}
