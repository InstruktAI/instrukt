//! `instrukt company customer-channel show|ensure|invite|forget`: one internal
//! channel per customer (`project/instrukt/spec/feature/company/customer-channels`).
use std::process::ExitCode;

use instrukt_company::conversations::{
    ChannelRequest, ChannelSource, Colleague, CustomerChannelReport, CustomerRef, InviteOutcome,
    InviteRequest, OutreachContext, ensure_customer_channel, forget_customer_channel,
    invite_to_customer_channels, recorded_customer_channels, show_customer_channel,
};
use instrukt_core::ids::ProjectSlug;
use serde_json::json;

use super::company::with_outreach;
use crate::context::Ctx;

/// The connector a customer channel command works through, and its output.
#[derive(Debug, clap::Args)]
pub struct Target {
    /// Target company slug (optional when bound; required with `--connector`
    /// when unbound).
    #[arg(long, value_name = "COMPANY")]
    company: Option<ProjectSlug>,
    /// Target connector key (optional when bound; required with `--company`
    /// when unbound).
    #[arg(long, value_name = "CONNECTOR")]
    connector: Option<String>,
    /// Emit the result as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Subcommand)]
pub enum CustomerChannelCommand {
    /// Show a customer's channel as it is now, whether it can be used and who
    /// is not in it. Without a customer: list the recorded channels.
    ///
    /// Fails when the channel cannot be used, naming every reason.
    Show {
        #[command(flatten)]
        target: Target,
        /// The customer in the company's own system, such as
        /// `erpnext:CUST-0001`.
        #[arg(long, value_name = "SOURCE:ID")]
        customer: Option<CustomerRef>,
    },
    /// Set up a customer's channel, when someone asked for it.
    ///
    /// Reuses the recorded channel, whatever it is called now, and then
    /// invites nobody. Without a recorded one, creates a public channel
    /// (`--name`) or adopts an existing one (`--channel`), and invites the
    /// people the company's `customer_channels` setting names.
    Ensure {
        #[command(flatten)]
        target: Target,
        /// The customer in the company's own system, such as
        /// `erpnext:CUST-0001`. A display name is no identifier.
        #[arg(long, value_name = "SOURCE:ID")]
        customer: CustomerRef,
        /// The name of the channel to create, as the company names them. A
        /// taken name is refused, never adopted.
        #[arg(long, value_name = "NAME", conflicts_with = "channel")]
        name: Option<String>,
        /// The existing channel to adopt, once a person confirmed that it is
        /// this customer's: `#name` or its id.
        #[arg(long, value_name = "CHANNEL")]
        channel: Option<String>,
    },
    /// Invite who is missing to one customer's channel, or one colleague to
    /// every customer's channel.
    #[command(group = clap::ArgGroup::new("whom").required(true).multiple(true).args(["customer", "member"]))]
    Invite {
        #[command(flatten)]
        target: Target,
        /// The customer whose channel it is. Omit it to reach every recorded
        /// channel.
        #[arg(long, value_name = "SOURCE:ID")]
        customer: Option<CustomerRef>,
        /// One colleague, by canonical email. Omit it to invite everyone who
        /// is missing.
        #[arg(long, value_name = "EMAIL")]
        member: Option<String>,
    },
    /// Forget which channel is a customer's. The channel itself stays as it
    /// is.
    Forget {
        #[command(flatten)]
        target: Target,
        /// The customer in the company's own system, such as
        /// `erpnext:CUST-0001`.
        #[arg(long, value_name = "SOURCE:ID")]
        customer: CustomerRef,
    },
}

impl CustomerChannelCommand {
    fn target(&self) -> &Target {
        match self {
            Self::Show { target, .. }
            | Self::Ensure { target, .. }
            | Self::Invite { target, .. }
            | Self::Forget { target, .. } => target,
        }
    }
}

pub fn run(command: &CustomerChannelCommand, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let target = command.target();
    let (rendered, json, succeeded) = with_outreach(
        ctx,
        target.company.as_ref(),
        target.connector.as_deref(),
        |outreach| answer(command, outreach),
    )?;
    if target.json {
        ctx.out.json(&json)?;
    } else {
        ctx.out.line(&rendered)?;
    }
    Ok(if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The command's answer for a person, as data, and whether everything it was
/// asked for succeeded on channels that can be used.
fn answer(
    command: &CustomerChannelCommand,
    outreach: &OutreachContext<'_>,
) -> anyhow::Result<(String, serde_json::Value, bool)> {
    Ok(match command {
        CustomerChannelCommand::Show { customer: None, .. } => {
            let records = recorded_customer_channels(outreach)?;
            let lines: Vec<String> = records
                .iter()
                .map(|record| format!("{}\t{}", record.customer, record.channel))
                .collect();
            let text = if lines.is_empty() {
                "(none)".into()
            } else {
                lines.join("\n")
            };
            (text, json!(records), true)
        }
        CustomerChannelCommand::Show {
            customer: Some(customer),
            ..
        } => one(&show_customer_channel(outreach, customer)?),
        CustomerChannelCommand::Ensure {
            customer,
            name,
            channel,
            ..
        } => {
            let request = match (name, channel) {
                (_, Some(channel)) => Some(ChannelRequest::Adopt(channel)),
                (Some(name), None) => Some(ChannelRequest::Create(name)),
                (None, None) => None,
            };
            one(&ensure_customer_channel(outreach, customer, request)?)
        }
        CustomerChannelCommand::Invite {
            customer, member, ..
        } => {
            let outcomes = invite_to_customer_channels(
                outreach,
                InviteRequest {
                    customer: customer.as_ref(),
                    member: member.as_deref(),
                },
            )?;
            let text = if outcomes.is_empty() {
                "No customer channel is recorded.".into()
            } else {
                outcomes
                    .iter()
                    .map(outcome_text)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            };
            let succeeded = outcomes.iter().all(InviteOutcome::succeeded);
            (text, json!(outcomes), succeeded)
        }
        CustomerChannelCommand::Forget { customer, .. } => {
            let forgotten = forget_customer_channel(outreach, customer)?;
            let text = if forgotten {
                format!(
                    "Forgot which channel is the one of {customer}. The channel stays as it is."
                )
            } else {
                format!("No channel was recorded for {customer}.")
            };
            let data = json!({"customer": customer, "forgotten": forgotten});
            (text, data, true)
        }
    })
}

fn one(report: &CustomerChannelReport) -> (String, serde_json::Value, bool) {
    (report_text(report), json!(report), report.succeeded())
}

fn outcome_text(outcome: &InviteOutcome) -> String {
    match outcome {
        InviteOutcome::Read(report) => report_text(report),
        InviteOutcome::Failed {
            customer,
            conversation,
            failure,
        } => format!("{customer}: {conversation}\nNot done: {failure}"),
    }
}

fn report_text(report: &CustomerChannelReport) -> String {
    let source = match report.source {
        ChannelSource::Created => "created",
        ChannelSource::Adopted => "adopted",
        ChannelSource::Recorded => "recorded",
    };
    let mut lines = vec![format!(
        "{}: {} ({source}, conversation {})",
        report.customer, report.address, report.conversation
    )];
    lines.extend(
        report
            .concerns
            .iter()
            .map(|concern| format!("Cannot be used: {concern}")),
    );
    if let Some(failure) = &report.failure {
        lines.push(format!("Inviting failed: {failure}"));
    }
    if !report.invited.is_empty() {
        let invited: Vec<String> = report.invited.iter().map(person).collect();
        lines.push(format!("Invited: {}", invited.join(", ")));
    }
    lines.push(format!("Already in it: {}", report.already_in));
    if !report.missing.is_empty() {
        lines.push("Not in it:".into());
        lines.extend(report.missing.iter().map(|missing| {
            let person = person(&missing.colleague);
            match &missing.cause {
                Some(cause) => format!("  {person}: {cause}"),
                None => format!("  {person}"),
            }
        }));
        if report.succeeded() {
            lines.push(format!(
                "Bring them in with `instrukt company customer-channel invite --customer {}`, when they should be in it.",
                report.customer.argument()
            ));
        }
    }
    lines.join("\n")
}

fn person(colleague: &Colleague) -> String {
    match &colleague.email {
        Some(email) if *email != colleague.name => format!("{} <{email}>", colleague.name),
        _ => colleague.name.clone(),
    }
}
