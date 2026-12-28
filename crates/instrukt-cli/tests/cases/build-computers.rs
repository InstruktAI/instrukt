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
use instrukt_todos::work::{RemoteOperation, RemoteReply, RemoteRequest, TodoAddress, Work, send};

use crate::common::nats::NatsServer;
use crate::fixtures::history as fleet;
use crate::fixtures::work::Project;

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
            RemoteReply::ArtifactWritten { .. } | RemoteReply::AlreadyApplied { .. }
        ),
        "{reply:?}"
    );
    let log = project.ok(["artifacts", "read", "placed", "log"]);
    assert_eq!(log.trim_end(), "Written on the laptop.");
    Ok(())
}
