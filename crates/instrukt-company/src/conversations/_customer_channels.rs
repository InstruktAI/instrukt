//! One internal channel per customer (`instrukt company customer-channel`):
//! setting it up on request, bringing in the company's own people, and saying
//! who still lacks access (`project/instrukt/spec/feature/company/customer-channels`).
//!
//! Invariants:
//! - Which channel is a customer's is what `_customer_channel_store` holds. A
//!   name, a description or a creator is never taken for that fact.
//! - A channel is joined, recorded or invited to only after the provider
//!   established it as internal in the same command, and a new channel is
//!   recorded before anything else happens to it.
//! - Who is in a channel is what the provider's list of readers says, before
//!   and after an invitation.
//! - No provider call runs inside a state transaction.
use std::collections::{BTreeMap, BTreeSet};

use instrukt_connector::{
    ALL_MEMBERS, Account, CUSTOMER_CHANNELS, ChannelCreation, ChannelFacts, ChannelProvisioning,
    ChannelRef, ConnectorError, ReachableMember, RefusedInvitation,
};
use instrukt_core::config::Configuration;
use serde::{Deserialize, Serialize};

use super::_customer_channel_store::{self as store, CustomerRef, RecordedChannel};
use super::_outbound::{OutreachContext, ResolvedConnector, open_outreach_connector};
use super::ConversationError;
use crate::connector_host::declared_values;

/// The name this command's provider calls are counted under.
const METER_CALLER: &str = "company.customer-channel";

/// How a customer's channel came to be the one reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSource {
    Created,
    Adopted,
    Recorded,
}

/// One of the company's own people, as a report names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Colleague {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// Someone of the audience who is not in the channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingColleague {
    #[serde(flatten)]
    pub colleague: Colleague,
    /// Why, where the provider or the setting says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

/// One customer's channel after a command, and who can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomerChannelReport {
    pub company: String,
    pub connector: String,
    pub customer: CustomerRef,
    pub conversation: String,
    /// The channel's present address; its id where the provider gave none.
    pub address: String,
    pub source: ChannelSource,
    /// Whether the channel is internal, active and the agent is in it.
    pub usable: bool,
    /// Every reason it is not usable.
    pub concerns: Vec<String>,
    /// Why inviting failed as a whole, when people are missing because of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub already_in: usize,
    pub invited: Vec<Colleague>,
    pub missing: Vec<MissingColleague>,
}

impl CustomerChannelReport {
    /// Whether the channel can be used and nothing asked for failed. People
    /// can still be missing.
    pub fn succeeded(&self) -> bool {
        self.usable && self.failure.is_none()
    }
}

/// Where a customer's channel comes from when none is recorded.
#[derive(Debug, Clone, Copy)]
pub enum ChannelRequest<'a> {
    /// Create a channel with this name.
    Create(&'a str),
    /// Adopt this existing channel: `#name` or the provider's id.
    Adopt(&'a str),
}

/// Who an `invite` brings in.
#[derive(Debug, Clone, Copy)]
pub struct InviteRequest<'a> {
    /// One customer's channel, or every recorded one.
    pub customer: Option<&'a CustomerRef>,
    /// One colleague by canonical email, or everyone who is missing.
    pub member: Option<&'a str>,
}

/// Whom the company invites to its customers' channels.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Audience {
    Members,
    Named(BTreeSet<String>),
}

impl Audience {
    fn declared(values: &[String]) -> Self {
        if values.iter().any(|value| value == ALL_MEMBERS) {
            Self::Members
        } else {
            Self::Named(values.iter().map(|value| value.to_lowercase()).collect())
        }
    }

    fn takes(&self, member: &ReachableMember) -> bool {
        match self {
            Self::Members => true,
            Self::Named(emails) => member
                .email
                .as_ref()
                .is_some_and(|email| emails.contains(email)),
        }
    }
}

/// The company's messaging workspace as one command works in it.
struct Workspace {
    target: ResolvedConnector,
    /// Whom to invite; `None` while the company has customer channels off.
    audience: Option<Audience>,
}

impl Workspace {
    fn open(ctx: &OutreachContext<'_>) -> Result<Self, ConversationError> {
        let target = open_outreach_connector(ctx, METER_CALLER)?;
        let audience = Configuration::load_company(ctx.home, &target.company)?
            .connectors()?
            .into_iter()
            .find(|declared| declared.key == target.connector)
            .and_then(|declared| {
                declared_values(&declared.entry)
                    .set(CUSTOMER_CHANNELS)
                    .map(Audience::declared)
            });
        Ok(Self { target, audience })
    }

    fn provider(&self) -> Result<&dyn ChannelProvisioning, ConversationError> {
        self.target.client.channel_provisioning().ok_or_else(|| {
            refused(format!(
                "connector `{}` cannot provide customer channels",
                self.target.connector
            ))
        })
    }

    fn audience(&self) -> Result<&Audience, ConversationError> {
        self.audience.as_ref().ok_or_else(|| {
            refused(format!(
                "customer channels are off for company `{}`; they are turned on with `connectors.{}.{CUSTOMER_CHANNELS}` in the company's settings",
                self.target.company, self.target.connector
            ))
        })
    }

    /// The recorded channel, refused when another connector holds it.
    fn recorded(
        &self,
        ctx: &OutreachContext<'_>,
        customer: &CustomerRef,
    ) -> Result<Option<RecordedChannel>, ConversationError> {
        let record = store::of_customer(ctx.home, &self.target.company, customer)?;
        match record {
            Some(record) if record.connector != self.target.connector => Err(refused(format!(
                "the channel of `{customer}` belongs to connector `{}`. If the company no longer uses that one, `instrukt company customer-channel forget --customer {}` makes room for another",
                record.connector,
                customer.argument()
            ))),
            record => Ok(record),
        }
    }
}

fn refused(cause: impl Into<String>) -> ConversationError {
    ConversationError::Refused(cause.into())
}

fn ask<T>(
    call: impl std::future::Future<Output = Result<T, ConnectorError>> + Send,
) -> Result<T, ConversationError>
where
    T: Send,
{
    Ok(instrukt_outside::runtime::block_on(call).map_err(|err| refused(err.to_string()))??)
}

/// The people of the workspace, read once per command.
struct Directory(BTreeMap<String, Account>);

impl Directory {
    fn read(provider: &dyn ChannelProvisioning) -> Result<Self, ConversationError> {
        Ok(Self(
            ask(provider.directory())?
                .into_iter()
                .map(|account| (account.id().to_owned(), account))
                .collect(),
        ))
    }

    fn audience<'a>(
        &'a self,
        audience: &'a Audience,
    ) -> impl Iterator<Item = &'a ReachableMember> + 'a {
        self.0.values().filter_map(move |account| match account {
            Account::Member(member) if audience.takes(member) => Some(member),
            _ => None,
        })
    }

    /// The readers who are not the company's own people; one the directory
    /// does not list is from outside the workspace.
    fn outsiders(&self, readers: &BTreeSet<String>) -> Vec<String> {
        readers
            .iter()
            .filter_map(|id| match self.0.get(id) {
                Some(Account::Member(_) | Account::NoReader { .. }) => None,
                Some(Account::Outsider { name, .. }) => Some(name.clone()),
                None => Some(id.clone()),
            })
            .collect()
    }

    /// The configured addresses that belong to no full member.
    fn unmatched(&self, audience: &Audience) -> Vec<MissingColleague> {
        let Audience::Named(emails) = audience else {
            return Vec::new();
        };
        let known: BTreeSet<&str> = self
            .audience(audience)
            .filter_map(|member| member.email.as_deref())
            .collect();
        emails
            .iter()
            .filter(|email| !known.contains(email.as_str()))
            .map(|email| MissingColleague {
                colleague: Colleague {
                    name: email.clone(),
                    email: Some(email.clone()),
                },
                cause: Some("not a full member of this workspace".into()),
            })
            .collect()
    }
}

/// One channel as judged now: the provider's facts and its readers.
struct Judged {
    facts: ChannelFacts,
    readers: BTreeSet<String>,
    concerns: Vec<String>,
}

fn judge(
    provider: &dyn ChannelProvisioning,
    directory: &Directory,
    facts: ChannelFacts,
) -> Result<Judged, ConversationError> {
    let mut concerns: Vec<String> = facts.concerns.iter().map(ToString::to_string).collect();
    let readers: BTreeSet<String> = ask(provider.readers(&facts.id))?.into_iter().collect();
    let outsiders = directory.outsiders(&readers);
    if !outsiders.is_empty() {
        concerns.push(format!(
            "people from outside the company are in it: {}",
            outsiders.join(", ")
        ));
    }
    Ok(Judged {
        facts,
        readers,
        concerns,
    })
}

fn recorded_facts(
    provider: &dyn ChannelProvisioning,
    record: &RecordedChannel,
) -> Result<ChannelFacts, ConversationError> {
    let customer = &record.customer;
    let facts = ask(provider.channel(ChannelRef::Id(&record.channel)))?.ok_or_else(|| {
        refused(format!(
            "the recorded channel of `{customer}` ({}) cannot be found; it may be deleted or closed to the agent. A workspace administrator can look it up. Once it is certain that it is gone, `instrukt company customer-channel forget --customer {argument}` makes room for another",
            record.channel,
            argument = customer.argument()
        ))
    })?;
    if facts.workspace != record.workspace {
        return Err(refused(format!(
            "the recorded channel of `{customer}` belongs to another workspace than the one this connector is installed in now"
        )));
    }
    Ok(facts)
}

/// Enter the channel when the agent is not in it, and judge it as it then is.
fn enter(
    provider: &dyn ChannelProvisioning,
    directory: &Directory,
    judged: Judged,
) -> Result<Judged, ConversationError> {
    if judged.facts.joined || !judged.concerns.is_empty() {
        return Ok(judged);
    }
    let id = judged.facts.id;
    ask(provider.join_channel(&id))?;
    let facts = ask(provider.channel(ChannelRef::Id(&id)))?
        .ok_or_else(|| refused(format!("the channel {id} disappeared after joining it")))?;
    judge(provider, directory, facts)
}

/// What one channel's report starts from.
struct Subject<'a> {
    workspace: &'a Workspace,
    directory: &'a Directory,
    customer: &'a CustomerRef,
    source: ChannelSource,
}

impl Subject<'_> {
    /// The report of `judged`, with nobody invited.
    fn report(&self, judged: &Judged) -> CustomerChannelReport {
        let mut concerns = judged.concerns.clone();
        if concerns.is_empty() && !judged.facts.joined {
            concerns.push("the agent is not in it".into());
        }
        let mut report = CustomerChannelReport {
            company: self.workspace.target.company.to_string(),
            connector: self.workspace.target.connector.clone(),
            customer: self.customer.clone(),
            conversation: judged.facts.id.clone(),
            address: judged.facts.address.clone(),
            source: self.source,
            usable: concerns.is_empty(),
            concerns,
            failure: None,
            already_in: 0,
            invited: Vec::new(),
            missing: Vec::new(),
        };
        if let Some(audience) = &self.workspace.audience {
            for member in self.directory.audience(audience) {
                if judged.readers.contains(&member.id) {
                    report.already_in += 1;
                } else {
                    report.missing.push(MissingColleague {
                        colleague: colleague(member),
                        cause: None,
                    });
                }
            }
            report.missing.extend(self.directory.unmatched(audience));
        }
        report
    }

    /// Invite the members of `audience` that `wanted` accepts and who are not
    /// in the channel, and report who is in it afterwards.
    fn invite(
        &self,
        provider: &dyn ChannelProvisioning,
        judged: &Judged,
        audience: &Audience,
        wanted: impl Fn(&ReachableMember) -> bool,
    ) -> Result<CustomerChannelReport, ConversationError> {
        let mut report = self.report(judged);
        let absent: Vec<&ReachableMember> = self
            .directory
            .audience(audience)
            .filter(|member| wanted(member) && !judged.readers.contains(&member.id))
            .collect();
        if !report.usable || absent.is_empty() {
            return Ok(report);
        }
        let ids: Vec<String> = absent.iter().map(|member| member.id.clone()).collect();
        let answer = ask(provider.invite(&judged.facts.id, &ids));
        let after = ask(provider.readers(&judged.facts.id)).map_err(|err| {
            refused(format!(
                "people were invited to the channel of `{}` ({}), but who is in it now is not confirmed: {err}",
                self.customer, judged.facts.address
            ))
        })?;
        let after: BTreeSet<String> = after.into_iter().collect();
        let refusals = match answer {
            Ok(refusals) => refusals,
            Err(error) => {
                let missing = absent.iter().any(|member| !after.contains(&member.id));
                report.failure = missing.then(|| error.to_string());
                Vec::new()
            }
        };
        settle(&mut report, &absent, &refusals, &after);
        Ok(report)
    }
}

/// Move the invited people the channel now holds out of `report.missing`, and
/// give the others the provider's reason.
fn settle(
    report: &mut CustomerChannelReport,
    absent: &[&ReachableMember],
    refusals: &[RefusedInvitation],
    after: &BTreeSet<String>,
) {
    for member in absent {
        let person = colleague(member);
        let at = report
            .missing
            .iter()
            .position(|missing| missing.colleague == person);
        let Some(at) = at else { continue };
        if after.contains(&member.id) {
            report.missing.remove(at);
            report.invited.push(person);
        } else {
            report.missing[at].cause = refusals
                .iter()
                .find(|refusal| refusal.member == member.id)
                .map(|refusal| refusal.cause.clone());
        }
    }
}

fn colleague(member: &ReachableMember) -> Colleague {
    Colleague {
        name: member.name.clone(),
        email: member.email.clone(),
    }
}

/// The customers' channels recorded for the resolved company and connector,
/// asking the provider nothing.
pub fn recorded_customer_channels(
    ctx: &OutreachContext<'_>,
) -> Result<Vec<RecordedChannel>, ConversationError> {
    let target = open_outreach_connector(ctx, METER_CALLER)?;
    let mut records = store::of_company(ctx.home, &target.company)?;
    records.retain(|record| record.connector == target.connector);
    Ok(records)
}

/// `customer`'s channel as the provider shows it now.
pub fn show_customer_channel(
    ctx: &OutreachContext<'_>,
    customer: &CustomerRef,
) -> Result<CustomerChannelReport, ConversationError> {
    let workspace = Workspace::open(ctx)?;
    let provider = workspace.provider()?;
    let record = workspace
        .recorded(ctx, customer)?
        .ok_or_else(|| no_channel(customer))?;
    let facts = recorded_facts(provider, &record)?;
    let directory = Directory::read(provider)?;
    let judged = judge(provider, &directory, facts)?;
    Ok(Subject {
        workspace: &workspace,
        directory: &directory,
        customer,
        source: ChannelSource::Recorded,
    }
    .report(&judged))
}

/// Forget which channel is `customer`'s, also one that was recorded through a
/// connector the company no longer has; whether one was recorded.
pub fn forget_customer_channel(
    ctx: &OutreachContext<'_>,
    customer: &CustomerRef,
) -> Result<bool, ConversationError> {
    let target = open_outreach_connector(ctx, METER_CALLER)?;
    store::forget(ctx.home, &target.company, customer)
}

/// Reuse `customer`'s recorded channel, or create or adopt one as `request`
/// says and invite the company's audience to it.
pub fn ensure_customer_channel(
    ctx: &OutreachContext<'_>,
    customer: &CustomerRef,
    request: Option<ChannelRequest<'_>>,
) -> Result<CustomerChannelReport, ConversationError> {
    let workspace = Workspace::open(ctx)?;
    let provider = workspace.provider()?;
    let audience = workspace.audience()?;
    if let Some(record) = workspace.recorded(ctx, customer)? {
        if let Some(ChannelRequest::Adopt(named)) = request {
            refuse_another_channel(provider, &record, named)?;
        }
        let facts = recorded_facts(provider, &record)?;
        let directory = Directory::read(provider)?;
        let judged = judge(provider, &directory, facts)?;
        let judged = enter(provider, &directory, judged)?;
        return Ok(Subject {
            workspace: &workspace,
            directory: &directory,
            customer,
            source: ChannelSource::Recorded,
        }
        .report(&judged));
    }
    let Some(request) = request else {
        return Err(refused(format!(
            "no channel is recorded for `{customer}`; create one with `--name <name>`, or adopt the channel a person confirmed with `--channel <#name | id>`"
        )));
    };
    // Before anything changes at the provider: who may be invited, and who
    // counts as an outsider, must be known completely.
    let directory = Directory::read(provider)?;
    let (source, judged) = match request {
        ChannelRequest::Create(name) => {
            let id = create(ctx, &workspace, provider, customer, name)?;
            let judged = ask(provider.channel(ChannelRef::Id(&id)))
                .and_then(|facts| facts.ok_or_else(|| refused("the provider does not show it")))
                .and_then(|facts| judge(provider, &directory, facts))
                .map_err(|err| {
                    refused(format!(
                        "the channel {id} was created and recorded for `{customer}`, but nobody was invited: {err}. Go on with `instrukt company customer-channel invite --customer {}`",
                        customer.argument()
                    ))
                })?;
            (ChannelSource::Created, judged)
        }
        ChannelRequest::Adopt(named) => (
            ChannelSource::Adopted,
            adopt(ctx, &workspace, provider, &directory, customer, named)?,
        ),
    };
    let judged = enter(provider, &directory, judged)?;
    Subject {
        workspace: &workspace,
        directory: &directory,
        customer,
        source,
    }
    .invite(provider, &judged, audience, |_| true)
}

/// Create the channel and record it as `customer`'s; its id.
fn create(
    ctx: &OutreachContext<'_>,
    workspace: &Workspace,
    provider: &dyn ChannelProvisioning,
    customer: &CustomerRef,
    name: &str,
) -> Result<String, ConversationError> {
    let name = name.trim().trim_start_matches('#');
    match ask(provider.create_channel(name))? {
        ChannelCreation::NameTaken => Err(name_taken(ctx, workspace, provider, customer, name)),
        ChannelCreation::Created {
            id,
            workspace: team,
        } => {
            let record = RecordedChannel {
                customer: customer.clone(),
                connector: workspace.target.connector.clone(),
                workspace: team,
                channel: id.clone(),
            };
            store::record(ctx.home, &workspace.target.company, &record, ctx.now).map_err(
                |err| {
                    refused(format!(
                        "the channel #{name} ({id}) was created but is not recorded as the one of `{customer}`, and nobody was invited: {err}"
                    ))
                },
            )?;
            Ok(id)
        }
    }
}

/// Take the channel a person confirmed, once it is established to be internal
/// and nobody else's, and record it as `customer`'s.
fn adopt(
    ctx: &OutreachContext<'_>,
    workspace: &Workspace,
    provider: &dyn ChannelProvisioning,
    directory: &Directory,
    customer: &CustomerRef,
    named: &str,
) -> Result<Judged, ConversationError> {
    let facts = ask(provider.channel(channel_ref(named)))?.ok_or_else(|| {
        refused(format!(
            "the agent finds no channel `{named}`; a private one shows only once the agent is in it, and cannot be a customer's channel"
        ))
    })?;
    let company = &workspace.target.company;
    if let Some(other) = store::of_channel(ctx.home, company, &facts.workspace, &facts.id)? {
        return Err(refused(format!(
            "{} is already the channel of `{}`",
            facts.address, other.customer
        )));
    }
    let judged = judge(provider, directory, facts)?;
    if !judged.concerns.is_empty() {
        return Err(refused(format!(
            "{} cannot be a customer's channel: {}",
            judged.facts.address,
            judged.concerns.join("; ")
        )));
    }
    store::record(
        ctx.home,
        company,
        &RecordedChannel {
            customer: customer.clone(),
            connector: workspace.target.connector.clone(),
            workspace: judged.facts.workspace.clone(),
            channel: judged.facts.id.clone(),
        },
        ctx.now,
    )?;
    Ok(judged)
}

fn channel_ref(named: &str) -> ChannelRef<'_> {
    let named = named.trim();
    named
        .strip_prefix('#')
        .map_or(ChannelRef::Id(named), ChannelRef::Name)
}

fn refuse_another_channel(
    provider: &dyn ChannelProvisioning,
    record: &RecordedChannel,
    named: &str,
) -> Result<(), ConversationError> {
    let same = match channel_ref(named) {
        ChannelRef::Id(id) => id == record.channel,
        by_name => ask(provider.channel(by_name))?.is_some_and(|facts| facts.id == record.channel),
    };
    if same {
        return Ok(());
    }
    Err(refused(format!(
        "`{customer}` already has the channel {}. If a person confirmed that `{named}` takes its place, run `instrukt company customer-channel forget --customer {argument}` first",
        record.channel,
        customer = record.customer,
        argument = record.customer.argument()
    )))
}

/// Why nothing was created under a taken name, and what a person can confirm.
fn name_taken(
    ctx: &OutreachContext<'_>,
    workspace: &Workspace,
    provider: &dyn ChannelProvisioning,
    customer: &CustomerRef,
    name: &str,
) -> ConversationError {
    let nothing = format!("nothing was created for `{customer}`: the name `#{name}` is taken");
    let facts = match ask(provider.channel(ChannelRef::Name(name))) {
        Ok(Some(facts)) => facts,
        Ok(None) => {
            return refused(format!(
                "{nothing} by a channel the agent cannot see, such as a private one; choose another name"
            ));
        }
        Err(err) => {
            return refused(format!(
                "{nothing}, and the channel that has it could not be read: {err}"
            ));
        }
    };
    match store::of_channel(
        ctx.home,
        &workspace.target.company,
        &facts.workspace,
        &facts.id,
    ) {
        Ok(Some(other)) => {
            return refused(format!(
                "{nothing} by the channel of `{}`; choose another name",
                other.customer
            ));
        }
        Ok(None) => {}
        Err(err) => return err,
    }
    if !facts.concerns.is_empty() {
        let concerns: Vec<String> = facts.concerns.iter().map(ToString::to_string).collect();
        return refused(format!(
            "{nothing} by the channel {}, which cannot be a customer's channel: {}",
            facts.id,
            concerns.join("; ")
        ));
    }
    let origin = if facts.created_here {
        " The agent created it, possibly in an earlier attempt that was cut off."
    } else {
        ""
    };
    refused(format!(
        "{nothing} by the channel {id}.{origin} The name alone does not show whose it is. Once a person confirms that it is this customer's, adopt it with `--channel {id}`; otherwise choose another name",
        id = facts.id
    ))
}

fn no_channel(customer: &CustomerRef) -> ConversationError {
    refused(format!("no channel is recorded for `{customer}`"))
}

/// What came of inviting to one customer's channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InviteOutcome {
    Read(CustomerChannelReport),
    /// The channel could not be read or invited to.
    Failed {
        customer: CustomerRef,
        conversation: String,
        failure: String,
    },
}

impl InviteOutcome {
    /// Whether the channel can be used and nothing asked for failed.
    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Read(report) if report.succeeded())
    }
}

/// Invite who is missing to one customer's channel or to every recorded one.
pub fn invite_to_customer_channels(
    ctx: &OutreachContext<'_>,
    request: InviteRequest<'_>,
) -> Result<Vec<InviteOutcome>, ConversationError> {
    let workspace = Workspace::open(ctx)?;
    let provider = workspace.provider()?;
    let audience = workspace.audience()?;
    let records = match request.customer {
        Some(customer) => vec![
            workspace
                .recorded(ctx, customer)?
                .ok_or_else(|| no_channel(customer))?,
        ],
        None => {
            let mut records = store::of_company(ctx.home, &workspace.target.company)?;
            records.retain(|record| record.connector == workspace.target.connector);
            records
        }
    };
    let directory = Directory::read(provider)?;
    let member = request.member.map(|email| email.trim().to_lowercase());
    if let Some(email) = &member
        && !directory
            .audience(audience)
            .any(|member| member.email.as_ref() == Some(email))
    {
        return Err(refused(format!(
            "nobody was invited: `{email}` is not a full member of this workspace whom the company invites to customer channels"
        )));
    }
    let wanted = |person: &ReachableMember| member.is_none() || person.email == member;
    let bring_in = |record: &RecordedChannel| {
        let facts = recorded_facts(provider, record)?;
        let judged = judge(provider, &directory, facts)?;
        let judged = enter(provider, &directory, judged)?;
        Subject {
            workspace: &workspace,
            directory: &directory,
            customer: &record.customer,
            source: ChannelSource::Recorded,
        }
        .invite(provider, &judged, audience, wanted)
    };
    Ok(records
        .iter()
        .map(|record| match bring_in(record) {
            Ok(report) => InviteOutcome::Read(report),
            Err(err) => InviteOutcome::Failed {
                customer: record.customer.clone(),
                conversation: record.channel.clone(),
                failure: err.to_string(),
            },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use instrukt_connector::{Account, ReachableMember};

    use super::{Audience, Directory};

    fn directory() -> Directory {
        let member = |id: &str, email: &str| {
            Account::Member(ReachableMember {
                id: id.into(),
                name: id.into(),
                email: Some(email.into()),
                is_admin: false,
            })
        };
        Directory(
            [
                member("U1", "kim@example.com"),
                member("U2", "robin@example.com"),
                Account::Outsider {
                    id: "U3".into(),
                    name: "Sam Guest".into(),
                },
                Account::NoReader { id: "U4".into() },
            ]
            .into_iter()
            .map(|account| (account.id().to_owned(), account))
            .collect(),
        )
    }

    #[test]
    fn a_guest_and_a_reader_the_workspace_does_not_list_are_outsiders() {
        let readers: BTreeSet<String> = ["U1", "U3", "U4", "U9"].map(String::from).into();
        assert_eq!(directory().outsiders(&readers), ["Sam Guest", "U9"]);
    }

    #[test]
    fn a_named_audience_takes_its_full_members_and_names_the_address_of_nobody() {
        let audience = Audience::declared(&["Kim@example.com".into(), "gone@example.com".into()]);
        let directory = directory();
        let taken: Vec<&str> = directory
            .audience(&audience)
            .map(|member| member.id.as_str())
            .collect();
        assert_eq!(taken, ["U1"]);
        let unmatched: Vec<String> = directory
            .unmatched(&audience)
            .into_iter()
            .map(|missing| missing.colleague.name)
            .collect();
        assert_eq!(unmatched, ["gone@example.com"]);
    }
}
