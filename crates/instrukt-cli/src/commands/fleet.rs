//! The live fleet membership record and capability-removal readiness
//! (`project/instrukt/spec/domain/runner`, "Fleet query and membership";
//! `project/instrukt/spec/feature/runner/computer-fleet-compatibility`).
//! Those read only: no lock, no state or identity file, and the fleet opened
//! from the machine layer alone. What blocks a removal is the runner's
//! decision; this module words the facts.
//!
//! Beside them, the developer's build computers
//! (`project/instrukt/spec/feature/runner/build-computers`).

use std::process::ExitCode;

use clap::{Args, Subcommand};
use instrukt_core::config::{ConfigError, Configuration};
use instrukt_core::machine::{self, MachineId};
use instrukt_runner::build_computers;
use instrukt_runner::computer_fleet::{
    self, Blocking, Capability, Compatibility, LastSeen, MembersUnread, RemovalView, Unopened,
};
use instrukt_runner::interfaces::ProjectFetchState;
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
    /// The developer's other computers seen lately, and which are build computers.
    Computers {
        /// Render as JSON.
        #[arg(long)]
        json: bool,
    },
}

fn capability(value: &str) -> Result<Capability, String> {
    Capability::parse(value)
        .ok_or_else(|| "a capability is 1 to 64 of the characters A-Z a-z 0-9 . _ : -".to_owned())
}

pub fn run(args: FleetArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let command = match args.command {
        FleetCommand::Computers { json } => return computers(ctx, json),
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
        FleetCommand::Computers { .. } => unreachable!("answered without the fleet"),
    }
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
        for fetch in &said.fetches {
            let state = match &fetch.state {
                ProjectFetchState::Fetching => "fetching".to_owned(),
                ProjectFetchState::Failed { reason } => format!("could not fetch: {reason}"),
            };
            ctx.out.line(&format!("  {} · {state}", fetch.project))?;
        }
    }
    Ok(ExitCode::SUCCESS)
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
