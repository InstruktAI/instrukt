//! Todos running on another of the developer's computers
//! (`project/instrukt/spec/feature/runner/build-computers`), with the built
//! binary on the home computer and a real messaging server between them.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_runner::interfaces::ProjectRef;
use instrukt_runner::runtime::RuntimeRegistry;
use instrukt_runner::transport::peers::Peers;
use instrukt_todos::work::{
    HostedTodo, RemoteOperation, RemoteReply, RemoteRequest, TodoAddress, Work, send,
};

use crate::common::nats::NatsServer;
use crate::fixtures::history as fleet;
use crate::fixtures::work::{Computer, Project};

const HOME: &str = "aaaaaaaaaaaaaaaa";
const LAPTOP: &str = "bbbbbbbbbbbbbbbb";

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
    let cluster = NatsServer::new();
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
    .host(&HostedTodo {
        todo,
        project: demo.slug.clone(),
        slug,
        home: MachineId::parse(HOME).context("a machine id")?,
        generation,
    })?;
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
    let shown = there(&["show", "placed"]);

    assert_eq!(read.get_output().stdout, b"Written on the laptop.\n");
    let shown = String::from_utf8(shown.get_output().stdout.clone())?;
    assert!(shown.contains("t3:elsewhere"), "{shown}");
    let here = project.ok(["artifacts", "read", "placed", "log"]);
    assert_eq!(here.trim_end(), "Written on the laptop.");
    let built = laptop.repo.git(["rev-parse", "HEAD"]);
    let branch = project.repo.git(["rev-parse", "placed/work"]);
    assert_eq!(branch, built);
    Ok(())
}

#[test]
fn a_running_home_computer_records_a_command_from_the_computer_a_todo_runs_on() -> anyhow::Result<()>
{
    let cluster = NatsServer::new();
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
    let elsewhere = Peers::new(fleet::cluster_client(&project.env), laptop);

    let reply = send(
        &elsewhere,
        &MachineId::parse(HOME).context("a machine id")?,
        &RemoteRequest {
            project: demo.slug.clone(),
            todo,
            slug,
            generation,
            command: "one".into(),
            session: SessionRef::parse("t3:elsewhere")?,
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
