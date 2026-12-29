//! The live fleet membership record and capability-removal readiness
//! (`project/instrukt/spec/domain/runner`, "Fleet query and membership";
//! `project/instrukt/spec/feature/runner/computer-fleet-compatibility`).
//! Those read only: no lock, no state or identity file, and the fleet opened
//! from the machine layer alone. What blocks a removal is the runner's
//! decision; this module words the facts.
//!
//! Beside them, whether this computer can do a project's work
//! (`project/instrukt/spec/feature/runner/build-computers`), which is known
//! on the computer itself and needs no fleet.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use instrukt_core::config::{ConfigError, Configuration, Env};
use instrukt_core::git;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::PublishedRecord;
use instrukt_runner::build_computers;
use instrukt_runner::build_readiness::{self, Verdict};
use instrukt_runner::computer_fleet::{
    self, Blocking, Capability, Compatibility, LastSeen, MembersUnread, RemovalView, Unopened,
};
use serde_json::json;

use crate::context::Ctx;

#[derive(Debug, Args)]
pub struct FleetArgs {
    #[command(subcommand)]
    command: FleetCommand,
}

#[derive(Debug, Subcommand)]
enum FleetCommand {
    /// Every computer on the fleet membership record, with what it advertises.
    Members {
        /// Render as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Whether every live member advertises a capability, so what it stands for can be removed.
    CheckRemoval {
        /// The capability identifier.
        #[arg(value_parser = capability)]
        capability: Capability,
        /// Render as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The developer's other computers seen lately: which are build computers, what they are ready for, and why not.
    Computers {
        /// Render as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Which projects this computer can do the work of, as found by doing it, and why not.
    Readiness {
        /// Render as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Have an agent find out whether this computer can do a project's work: at first, or again when work failed because of the computer.
    Check {
        /// The project; the current one when omitted.
        #[arg(long)]
        project: Option<ProjectSlug>,
        /// Why, for the agent that finds out.
        #[arg(long)]
        reason: String,
    },
    /// Record that this computer can do the work of the current checkout's project.
    Ready {
        /// The files and folders that state what the project needs, from the checkout's root. A change of them ends this result.
        #[arg(long, required = true, num_args = 1..)]
        needs: Vec<String>,
    },
    /// Record that this computer cannot do a project's work, and why.
    NotReady {
        /// What stands in the way, for the project's developer.
        #[arg(long)]
        reason: String,
        /// The files and folders that state what the project needs, as for `ready`.
        #[arg(long, num_args = 1..)]
        needs: Vec<String>,
        /// The project, when its code could not be had here.
        #[arg(long, conflicts_with = "needs")]
        project: Option<ProjectSlug>,
    },
}

fn capability(value: &str) -> Result<Capability, String> {
    Capability::parse(value)
        .ok_or_else(|| "a capability is 1 to 64 of the characters A-Z a-z 0-9 . _ : -".to_owned())
}

pub fn run(args: FleetArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let command = match args.command {
        FleetCommand::Computers { json } => return computers(ctx, json),
        FleetCommand::Readiness { json } => return readiness(ctx, json),
        FleetCommand::Check { project, reason } => return check(ctx, project, &reason),
        FleetCommand::Ready { needs } => return found(ctx, None, None, &needs),
        FleetCommand::NotReady {
            reason,
            needs,
            project,
        } => return found(ctx, Some(&reason), project, &needs),
        command => command,
    };
    let fleet = match Configuration::load_global(&ctx.home) {
        // A machine configuration an earlier release left behind is refused
        // as every ordinary read refuses it, with the `instrukt install`
        // door: it says nothing about the cluster store.
        Err(error @ ConfigError::OlderSchema { .. }) => return Err(error.into()),
        loaded => loaded,
    }
    .map_err(Unopened::Unusable)
    .and_then(|config| computer_fleet::open(&config));
    match command {
        FleetCommand::Members { json } => members(ctx, fleet, json),
        FleetCommand::CheckRemoval { capability, json } => {
            let assessment = match &fleet {
                Ok(fleet) => fleet.check_capability_removal(&capability),
                Err(unopened) => {
                    computer_fleet::evaluate_removal(RemovalView::Unopened(unopened), &capability)
                }
            };
            if json {
                ctx.out.json(&json!({
                    "capability": assessment.capability,
                    "safe": assessment.safe(),
                    "blocking": assessment.blocking,
                }))?;
            } else {
                let verdict = if assessment.safe() { "safe" } else { "unsafe" };
                ctx.out.line(&format!("removing {capability}: {verdict}"))?;
                for blocking in &assessment.blocking {
                    ctx.out.line(&format!("blocked: {}", blocked(blocking)))?;
                }
            }
            Ok(if assessment.safe() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        FleetCommand::Computers { .. }
        | FleetCommand::Readiness { .. }
        | FleetCommand::Check { .. }
        | FleetCommand::Ready { .. }
        | FleetCommand::NotReady { .. } => unreachable!("answered without the fleet"),
    }
}

/// The current checkout's root and project.
fn here(ctx: &Ctx) -> anyhow::Result<(PathBuf, ProjectSlug)> {
    let root = git::worktree_root(&ctx.cwd)?
        .ok_or_else(|| anyhow::anyhow!("run this inside the project's checkout"))?;
    let project = Configuration::load(&ctx.home, Some(&root))?
        .project()?
        .ok_or_else(|| anyhow::anyhow!("this checkout belongs to no instrukt project"))?;
    Ok((root, project))
}

fn found(
    ctx: &mut Ctx,
    obstacle: Option<&str>,
    project: Option<ProjectSlug>,
    needs: &[String],
) -> anyhow::Result<ExitCode> {
    let (checkout, project) = match project {
        Some(project) => (None, project),
        None => {
            let (root, project) = here(ctx)?;
            (Some(root), project)
        }
    };
    let env = Env::from_process();
    let session = Configuration::load_global(&ctx.home)?.caller(&env)?;
    build_readiness::record(
        &ctx.home,
        &build_readiness::Found {
            project: &project,
            obstacle,
            checkout: checkout.as_deref(),
            needs,
            session: session.as_ref(),
        },
        ctx.clock.now(),
    )?;
    let verdict = if obstacle.is_some() {
        "not ready"
    } else {
        "ready"
    };
    ctx.out
        .line(&format!("this computer is {verdict} for {project}"))?;
    Ok(ExitCode::SUCCESS)
}

fn check(ctx: &mut Ctx, project: Option<ProjectSlug>, reason: &str) -> anyhow::Result<ExitCode> {
    let project = match project {
        Some(project) => project,
        None => here(ctx)?.1,
    };
    let repository = PublishedRecord::load(&ctx.home, &project)?
        .map(|record| Configuration::load(&ctx.home, Some(&record.checkout)))
        .transpose()?
        .and_then(|config| config.github_repository().ok().flatten().map(str::to_owned));
    let now = ctx.clock.now();
    build_readiness::request(
        &ctx.home,
        &project,
        repository.as_deref(),
        reason,
        true,
        now,
    )?;
    ctx.out.line(&format!(
        "an agent finds out whether this computer can do the work of {project}"
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn computers(ctx: &mut Ctx, json: bool) -> anyhow::Result<ExitCode> {
    let others = build_computers::introductions(&ctx.home, ctx.clock.now())
        .map_err(|reason| anyhow::anyhow!("no other computer is used: {reason}"))?;
    if json {
        let rows: Vec<_> = others
            .iter()
            .map(|(computer, said)| json!({"computer": computer, "says": said}))
            .collect();
        ctx.out.json(&json!({ "computers": rows }))?;
        return Ok(ExitCode::SUCCESS);
    }
    if others.is_empty() {
        ctx.out.line("no other computer was seen lately")?;
    }
    for (computer, said) in &others {
        let Some(said) = said else {
            ctx.out.line(&format!("{computer} · does not answer"))?;
            continue;
        };
        let name = said.name.as_deref().unwrap_or(computer.as_str());
        let part = if said.build_computer {
            "build computer"
        } else {
            "no build computer"
        };
        ctx.out.line(&format!("{name} · {part}"))?;
        for project in &said.projects {
            let state = match &project.reason {
                None => "ready".to_owned(),
                Some(reason) => format!("not ready: {reason}"),
            };
            ctx.out.line(&format!("  {} · {state}", project.project))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn readiness(ctx: &mut Ctx, json: bool) -> anyhow::Result<ExitCode> {
    let known = build_readiness::all(&ctx.home)?;
    if json {
        let rows: Vec<_> = known
            .iter()
            .map(|standing| {
                let (verdict, reason) = verdict(&standing.verdict);
                json!({
                    "project": standing.project, "verdict": verdict, "reason": reason,
                    "at": standing.at, "commit": standing.commit, "session": standing.session,
                })
            })
            .collect();
        ctx.out.json(&json!({ "projects": rows }))?;
        return Ok(ExitCode::SUCCESS);
    }
    if known.is_empty() {
        ctx.out
            .line("nobody found out yet what this computer can do")?;
    }
    for standing in &known {
        let (verdict, reason) = verdict(&standing.verdict);
        let reason = reason.map(|r| format!(": {r}")).unwrap_or_default();
        ctx.out.line(&format!(
            "{} · {verdict} since {}{reason}",
            standing.project, standing.at
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn verdict(verdict: &Verdict) -> (&'static str, Option<&str>) {
    match verdict {
        Verdict::Ready => ("ready", None),
        Verdict::NotReady { reason } => ("not ready", Some(reason)),
        Verdict::Checking => ("being checked", None),
    }
}

fn members(
    ctx: &mut Ctx,
    fleet: Result<computer_fleet::Fleet, Unopened>,
    json: bool,
) -> anyhow::Result<ExitCode> {
    let record = match fleet {
        Ok(fleet) => fleet.members().map_err(|unread| match unread {
            MembersUnread::Unreachable => anyhow::anyhow!("the cluster store cannot be reached"),
            MembersUnread::Refused => {
                anyhow::anyhow!("the cluster store refused reading the fleet membership record")
            }
        })?,
        Err(Unopened::NotConfigured) => {
            anyhow::bail!("no cluster NATS endpoint is configured on this computer")
        }
        Err(Unopened::Unusable(error)) => {
            return Err(
                anyhow::Error::new(error).context("the cluster NATS endpoint cannot be used")
            );
        }
    };
    // Only marks this computer's own entry: an identity that cannot be read
    // marks none.
    let this: Option<MachineId> = machine::existing_machine_id(&ctx.home).ok().flatten();
    if json {
        let members: Vec<_> = record
            .members
            .iter()
            .map(|member| {
                json!({
                    "computer": member.computer,
                    "this": this.as_ref() == Some(&member.computer),
                    "last_seen": member.last_seen,
                    "compatibility": member.compatibility,
                })
            })
            .collect();
        ctx.out
            .json(&json!({"members": members, "unidentified": record.unidentified}))?;
        return Ok(ExitCode::SUCCESS);
    }
    if record.members.is_empty() {
        ctx.out.line("no member on the fleet membership record")?;
    }
    for member in &record.members {
        let marked = if this.as_ref() == Some(&member.computer) {
            " (this computer)"
        } else {
            ""
        };
        let seen = match member.last_seen {
            LastSeen::At(at) => format!("last seen {at}"),
            LastSeen::Unknown => "last seen at an unknown time".to_owned(),
        };
        let compatibility = match &member.compatibility {
            Compatibility::Advertised(advertised) => format!(
                "version {}, channel {}, protocol {}, capabilities {}",
                advertised.version,
                advertised.channel,
                advertised.protocol_version,
                advertised
                    .capabilities
                    .iter()
                    .map(Capability::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Compatibility::Absent => "compatibility absent".to_owned(),
            Compatibility::Unreadable => "compatibility unreadable".to_owned(),
        };
        ctx.out.line(&format!(
            "{}{marked}: {seen}; {compatibility}",
            member.computer
        ))?;
    }
    if record.unidentified > 0 {
        ctx.out.line(&unidentified(record.unidentified))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// What blocks a removal, as a fact.
fn blocked(blocking: &Blocking) -> String {
    match blocking {
        Blocking::StoreNotConfigured => "no cluster NATS endpoint is configured".to_owned(),
        Blocking::StoreUnusable => "the cluster NATS endpoint cannot be used".to_owned(),
        Blocking::StoreUnreachable => "the cluster store cannot be reached".to_owned(),
        Blocking::StoreRefused => "the cluster store refused the read".to_owned(),
        Blocking::EmptyView => "the fleet membership record holds no identified member".to_owned(),
        Blocking::Unidentified { entries } => unidentified(*entries),
        Blocking::LastSeenUnknown { computer } => {
            format!("{computer}: last seen at an unknown time")
        }
        Blocking::MetadataUnreadable { computer } => {
            format!("{computer}: compatibility metadata unreadable")
        }
        Blocking::MetadataAbsent { computer } => {
            format!("{computer}: compatibility metadata absent")
        }
        Blocking::CapabilityMissing { computer } => {
            format!("{computer}: the capability is not advertised")
        }
    }
}

fn unidentified(entries: usize) -> String {
    if entries == 1 {
        "1 entry names no computer identity".to_owned()
    } else {
        format!("{entries} entries name no computer identity")
    }
}
