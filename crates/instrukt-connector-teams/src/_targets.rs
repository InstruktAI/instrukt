//! Whom and where a Teams connector can write on its own account: the
//! company's members, the standard channels of the teams that installed the
//! app, and the destination a post goes to.
//!
//! - A resolved destination travels in the same [`ReplyReferenceEnvelope`] as a
//!   reply destination, so posting checks registration, tenant, bot,
//!   conversation and service URL the same way for both.
//! - Every destination is confirmed by Microsoft when it is resolved. One that
//!   is not confirmed is refused, never replaced by another.
//! - What a conversation is comes from the held reference or from the listing
//!   it was found in, never from how its id looks.

use instrukt_connector::{
    ConnectorError, REPLY_REFERENCE_VERSION, ReachableChannel, ReachableMember,
    ReplyReferenceEnvelope, RequestContext, ResolvedTarget, TargetError, TargetKind, TargetSpec,
};
use serde::{Deserialize, Serialize};
use teams_protocol::{
    Clock, ConnectorClient, GraphChannel, GraphChannelMembership, GraphClient, GraphTeam,
    PROACTIVE_SERVICE_URL, ProtocolError, validate_service_url,
};
use url::Url;

use crate::_intake::{
    DestinationClaims, TeamsTarget, check_destination, check_registration,
    parse_verified_destination, resolve_team_aad_group_id,
};
use crate::_outside::{collect_bounded_pages, connector_error, page_loop_error, with_wait_scope};
use crate::_standing::{StandingConfig, administrator_ids, full_member};

/// The most teams whose channels one command reads. A larger tenant names the
/// team in the address.
const MAX_SCANNED_TEAMS: usize = 250;

/// Separates a channel's id from the first post of a thread in it, as in every
/// Teams channel conversation id this connector hands out.
const THREAD_SEPARATOR: &str = ";messageid=";

pub(crate) struct TargetInputs<'a> {
    pub registration: &'a str,
    pub standing: &'a StandingConfig,
    pub graph: &'a GraphClient,
    pub connector: &'a ConnectorClient,
    pub clock: &'a Clock,
}

/// Where a post on the bot's own account goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum OutreachTarget {
    Personal {
        chat_id: String,
        recipient: String,
    },
    GroupChat {
        chat_id: String,
    },
    /// A new post at the top of a channel.
    Channel {
        channel_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_id: Option<String>,
    },
    Thread {
        channel_id: String,
        root_id: String,
    },
}

impl OutreachTarget {
    pub(crate) fn conversation_id(&self) -> String {
        match self {
            Self::Personal { chat_id, .. } | Self::GroupChat { chat_id } => chat_id.clone(),
            Self::Channel { channel_id, .. } => channel_id.clone(),
            Self::Thread {
                channel_id,
                root_id,
            } => format!("{channel_id}{THREAD_SEPARATOR}{root_id}"),
        }
    }
}

/// The inner destination of an envelope made by [`resolve`]. It answers no
/// message, so nothing that needs an addressed message accepts it.
#[derive(Serialize, Deserialize)]
struct OutreachDestination {
    outreach: OutreachTarget,
    service_url: String,
    bot_app_id: String,
    tenant_id: String,
}

/// The outreach destination in `envelope`, checked against the open connector;
/// `None` when the envelope holds a reply destination.
pub(crate) fn outreach_destination(
    envelope: &ReplyReferenceEnvelope,
    tenant_id: &str,
    bot_app_id: &str,
) -> Result<Option<(OutreachTarget, Url)>, ConnectorError> {
    let Ok(destination) = serde_json::from_str::<OutreachDestination>(&envelope.destination) else {
        return Ok(None);
    };
    let service_url = check_destination(
        envelope,
        tenant_id,
        bot_app_id,
        DestinationClaims {
            tenant_id: &destination.tenant_id,
            bot_app_id: &destination.bot_app_id,
            conversation: &destination.outreach.conversation_id(),
            service_url: &destination.service_url,
        },
    )?;
    Ok(Some((destination.outreach, service_url)))
}

pub(crate) async fn list_members(
    inputs: &TargetInputs<'_>,
) -> Result<Vec<ReachableMember>, ConnectorError> {
    with_wait_scope(async move {
        let creds = &inputs.standing.bot_credentials;
        let administrators = administrator_ids(inputs.standing, inputs.graph).await?;
        let users = collect_bounded_pages(|next| async move {
            let page = inputs
                .graph
                .list_member_users_page(creds, next.as_deref())
                .await?;
            Ok::<_, ProtocolError>((page.items, page.next_link))
        })
        .await
        .map_err(|error| page_loop_error("the tenant's members", error))?;
        let mut members: Vec<ReachableMember> = users
            .into_iter()
            .filter_map(full_member)
            .map(|member| ReachableMember {
                is_admin: administrators.contains(&member.id.to_ascii_lowercase()),
                id: member.id,
                name: member.name,
                email: member.email.map(|email| email.to_lowercase()),
            })
            .collect();
        members.sort_by(|a, b| {
            (a.email.is_none(), &a.email, &a.name, &a.id).cmp(&(
                b.email.is_none(),
                &b.email,
                &b.name,
                &b.id,
            ))
        });
        Ok(members)
    })
    .await
}

pub(crate) async fn list_channels(
    inputs: &TargetInputs<'_>,
) -> Result<Vec<ReachableChannel>, ConnectorError> {
    with_wait_scope(async move {
        let teams = scannable(all_teams(inputs).await?)?;
        let mut reachable = Vec::new();
        let mut any_open = false;
        for team in &teams {
            if let Some(channels) = channels_of(inputs, team).await? {
                any_open = true;
                reachable.extend(channels.into_iter().map(|found| ReachableChannel {
                    address: found.address(),
                    group: Some(found.team.display_name),
                    is_private: false,
                    id: found.channel.id,
                    name: found.channel.display_name,
                }));
            }
        }
        if !any_open {
            return Err(ConnectorError::new(format!(
                "Teams shows this app the channels of no team: {NOT_READABLE}"
            )));
        }
        reachable.sort_by(|a, b| (&a.address, &a.id).cmp(&(&b.address, &b.id)));
        Ok(reachable)
    })
    .await
}

const NOT_READABLE: &str = "it is not installed there, or its installation lacks the `ChannelSettings.Read.Group` consent and has to be renewed with the current app package";

/// One channel the app can post to, with the team it is in.
struct FoundChannel {
    team: GraphTeam,
    channel: GraphChannel,
}

impl FoundChannel {
    fn address(&self) -> String {
        format!("#{}/{}", self.team.display_name, self.channel.display_name)
    }
}

async fn all_teams(inputs: &TargetInputs<'_>) -> Result<Vec<GraphTeam>, ConnectorError> {
    let creds = &inputs.standing.bot_credentials;
    collect_bounded_pages(|next| async move {
        let page = inputs.graph.list_teams_page(creds, next.as_deref()).await?;
        Ok::<_, ProtocolError>((page.items, page.next_link))
    })
    .await
    .map_err(|error| page_loop_error("the tenant's teams", error))
}

fn scannable(teams: Vec<GraphTeam>) -> Result<Vec<GraphTeam>, ConnectorError> {
    if teams.len() > MAX_SCANNED_TEAMS {
        return Err(ConnectorError::new(format!(
            "this tenant has {} teams, more than the {MAX_SCANNED_TEAMS} one command reads; name the channel as `#<team>/<channel>`",
            teams.len()
        )));
    }
    Ok(teams)
}

/// The channels of `team` the app can post to; `None` when Microsoft does not
/// let it read that team's channels. A team's installation reaches its standard
/// channels alone. The app package does not ask for private and shared ones.
async fn channels_of(
    inputs: &TargetInputs<'_>,
    team: &GraphTeam,
) -> Result<Option<Vec<FoundChannel>>, ConnectorError> {
    let creds = &inputs.standing.bot_credentials;
    let listed = collect_bounded_pages(|next| async move {
        let page = inputs
            .graph
            .list_channels_page(creds, &team.id, next.as_deref())
            .await?;
        Ok::<_, ProtocolError>((page.items, page.next_link))
    })
    .await;
    let listed = match listed {
        Ok(listed) => listed,
        Err(crate::_outside::PageLoopError::Inner(error)) if withheld(&error) => return Ok(None),
        Err(error) => return Err(page_loop_error("a team's channels", error)),
    };
    Ok(Some(
        listed
            .into_iter()
            .filter(|channel| {
                channel.membership == GraphChannelMembership::Standard && !channel.archived
            })
            .map(|channel| FoundChannel {
                team: team.clone(),
                channel,
            })
            .collect(),
    ))
}

/// Whether Microsoft answered that this app has no access, as opposed to
/// giving no answer.
fn withheld(error: &ProtocolError) -> bool {
    matches!(
        error,
        ProtocolError::Forbidden { status: 403, .. } | ProtocolError::NotFound { .. }
    )
}

/// A conversation Microsoft confirmed, and where the Bot Connector serves it.
pub(crate) struct Located {
    pub target: OutreachTarget,
    pub service_url: Url,
    display: String,
}

pub(crate) async fn resolve(
    inputs: &TargetInputs<'_>,
    spec: &TargetSpec,
    context: RequestContext<'_>,
) -> Result<ResolvedTarget, TargetError> {
    with_wait_scope(async move { resolved(inputs, locate(inputs, spec, context).await?) }).await
}

/// Confirm that a held reply destination still stands for an unattended or
/// cross-conversation reply without replacing its verified reply reference.
pub(crate) async fn confirm_reply_destination(
    inputs: &TargetInputs<'_>,
    conversation: &str,
    context: RequestContext<'_>,
) -> Result<(), TargetError> {
    with_wait_scope(async move {
        let located = resolve_held(inputs, conversation, context).await?;
        if located.target.conversation_id() != conversation {
            return Err(TargetError::NotFound(format!(
                "`{conversation}` no longer matches its verified destination"
            )));
        }
        Ok(())
    })
    .await
}

/// Find `spec` and have Microsoft confirm it, under the registration and the
/// held reference of `context`.
pub(crate) async fn locate(
    inputs: &TargetInputs<'_>,
    spec: &TargetSpec,
    context: RequestContext<'_>,
) -> Result<Located, TargetError> {
    check_registration(inputs.registration, context)?;
    match spec {
        TargetSpec::Email(email) => resolve_email(inputs, email).await,
        TargetSpec::Channel(name) => resolve_channel(inputs, name).await,
        TargetSpec::Conversation(raw) if context.reply_reference.is_some() => {
            resolve_held(inputs, raw, context).await
        }
        TargetSpec::Conversation(raw) => resolve_listed(inputs, raw).await,
    }
}

fn proactive_service_url() -> Result<Url, ConnectorError> {
    validate_service_url(PROACTIVE_SERVICE_URL).map_err(connector_error)
}

fn resolved(inputs: &TargetInputs<'_>, located: Located) -> Result<ResolvedTarget, TargetError> {
    let Located {
        target,
        service_url,
        display,
    } = located;
    let conversation = target.conversation_id();
    let kind = match &target {
        OutreachTarget::Personal { recipient, .. } => TargetKind::Direct {
            recipient: recipient.clone(),
        },
        _ => TargetKind::Channel,
    };
    let encode = |_| ConnectorError::new("cannot encode the Teams destination");
    let destination = serde_json::to_string(&OutreachDestination {
        outreach: target,
        service_url: service_url.as_str().to_owned(),
        bot_app_id: inputs.standing.bot_credentials.app_id.clone(),
        tenant_id: inputs.standing.tenant_id.clone(),
    })
    .map_err(encode)?;
    let reference = serde_json::to_string(&ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: inputs.registration.to_owned(),
        conversation: conversation.clone(),
        activity_at: (inputs.clock)(),
        destination,
    })
    .map_err(encode)?;
    Ok(ResolvedTarget {
        conversation,
        display,
        kind,
        reply_reference: Some(reference),
    })
}

async fn resolve_email(inputs: &TargetInputs<'_>, email: &str) -> Result<Located, TargetError> {
    let users = inputs
        .graph
        .find_users_by_mail(&inputs.standing.bot_credentials, email)
        .await
        .map_err(connector_error)?;
    let mut members = users.into_iter().filter_map(full_member).filter(|member| {
        member
            .email
            .as_deref()
            .is_some_and(|mail| mail.eq_ignore_ascii_case(email))
    });
    let Some(member) = members.next() else {
        return Err(TargetError::NotFound(format!(
            "`{email}` is not the address of an active full member of this tenant"
        )));
    };
    if members.next().is_some() {
        return Err(TargetError::Ambiguous(format!(
            "`{email}` is the address of more than one member of this tenant"
        )));
    }
    let service_url = proactive_service_url()?;
    let chat_id = open_personal_chat(inputs, &service_url, &member.id, email).await?;
    let target = OutreachTarget::Personal {
        chat_id,
        recipient: member.id,
    };
    Ok(Located {
        target,
        service_url,
        display: email.to_owned(),
    })
}

/// Open the personal chat with the full member `id`, called `display` in what
/// is reported.
async fn open_personal_chat(
    inputs: &TargetInputs<'_>,
    service_url: &Url,
    id: &str,
    display: &str,
) -> Result<String, TargetError> {
    inputs
        .connector
        .open_personal_chat(&inputs.standing.bot_credentials, service_url, id)
        .await
        .map_err(|error| {
            if withheld(&error) {
                TargetError::NotFound(format!(
                    "Teams opens no personal chat with {display}: the app is not installed for them. They add it in Teams, or a Teams administrator installs it for them"
                ))
            } else {
                TargetError::Provider(connector_error(error))
            }
        })
}

/// Open the personal chat with the tenant user `id` once they are known to be
/// a full member, for a private message that comes with no destination.
pub(crate) async fn personal_chat_of(
    inputs: &TargetInputs<'_>,
    id: &str,
) -> Result<(String, Url), TargetError> {
    let member = inputs
        .graph
        .get_directory_user(&inputs.standing.bot_credentials, id)
        .await
        .map_err(connector_error)?
        .and_then(full_member)
        .filter(|member| member.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| {
            TargetError::NotFound(
                "the recipient is not an active full member of this tenant".into(),
            )
        })?;
    let service_url = proactive_service_url()?;
    let display = member.email.as_deref().unwrap_or(&member.name);
    let chat_id = open_personal_chat(inputs, &service_url, &member.id, display).await?;
    Ok((chat_id, service_url))
}

async fn resolve_channel(inputs: &TargetInputs<'_>, name: &str) -> Result<Located, TargetError> {
    let wanted = name.to_lowercase();
    let teams = all_teams(inputs).await?;
    let named = |team: &GraphTeam| {
        wanted
            .strip_prefix(&team.display_name.to_lowercase())
            .is_some_and(|rest| rest.starts_with('/'))
    };
    // Teams allows no slash in a channel's name, so an address with one names
    // its team, and only that team is read.
    let with_team = wanted.contains('/');
    let teams = if with_team {
        teams.into_iter().filter(named).collect()
    } else {
        scannable(teams)?
    };
    let mut withheld_team = None;
    let mut found = Vec::new();
    for team in teams {
        match channels_of(inputs, &team).await? {
            Some(channels) => found.extend(channels.into_iter().filter(|channel| {
                if with_team {
                    channel.address()[1..].to_lowercase() == wanted
                } else {
                    channel.channel.display_name.to_lowercase() == wanted
                }
            })),
            None => withheld_team = Some(team),
        }
    }
    if found.len() > 1 {
        let mut options: Vec<String> = found
            .iter()
            .map(|channel| format!("{} ({})", channel.address(), channel.channel.id))
            .collect();
        options.sort();
        return Err(TargetError::Ambiguous(format!(
            "`#{name}` names more than one channel: {}",
            options.join(", ")
        )));
    }
    let Some(channel) = found.pop() else {
        return Err(TargetError::NotFound(match withheld_team {
            Some(team) if with_team => format!(
                "Teams does not show this app the channels of `{}`: {NOT_READABLE}",
                team.display_name
            ),
            _ => format!("no channel `#{name}` is open to this app"),
        }));
    };
    let address = channel.address();
    let target = OutreachTarget::Channel {
        channel_id: channel.channel.id,
        team_id: Some(channel.team.id),
    };
    Ok(Located {
        target,
        service_url: proactive_service_url()?,
        display: address,
    })
}

/// Resolve a conversation the host holds a verified reference for, confirming
/// that it still stands.
async fn resolve_held(
    inputs: &TargetInputs<'_>,
    raw: &str,
    context: RequestContext<'_>,
) -> Result<Located, TargetError> {
    let creds = &inputs.standing.bot_credentials;
    let (_envelope, held, service_url) = parse_verified_destination(
        inputs.registration,
        &inputs.standing.tenant_id,
        &creds.app_id,
        raw,
        context,
    )?;
    match held.target {
        TeamsTarget::Personal { .. } => {
            let (chat_id, _) = personal_chat_of(inputs, &held.sender_aad_id).await?;
            if chat_id != raw {
                return Err(TargetError::NotFound(format!(
                    "`{raw}` is no longer the personal chat with that member; address them by email"
                )));
            }
            let target = OutreachTarget::Personal {
                chat_id,
                recipient: held.sender_aad_id,
            };
            Ok(Located {
                target,
                service_url,
                display: raw.to_owned(),
            })
        }
        TeamsTarget::GroupChat { chat_id } => {
            inputs
                .graph
                .list_chat_members_page(creds, &chat_id, None)
                .await
                .map_err(|error| {
                    gone(error, || {
                        format!("this app is no longer in the group chat `{raw}`")
                    })
                })?;
            let target = OutreachTarget::GroupChat { chat_id };
            Ok(Located {
                target,
                service_url,
                display: raw.to_owned(),
            })
        }
        TeamsTarget::Channel {
            team_id,
            team_aad_group_id,
            channel_id,
            thread_root_id,
        } => {
            let team = resolve_team_aad_group_id(
                inputs.connector,
                creds,
                &service_url,
                &team_id,
                team_aad_group_id.as_deref(),
            )
            .await
            .map_err(|error| {
                gone(error, || {
                    format!("this app is no longer in the team of `{raw}`")
                })
            })?;
            confirm_thread(inputs, &team, &channel_id, &thread_root_id, raw).await?;
            let target = OutreachTarget::Thread {
                channel_id,
                root_id: thread_root_id,
            };
            Ok(Located {
                target,
                service_url,
                display: raw.to_owned(),
            })
        }
    }
}

/// Resolve a raw id the host holds no reference for: a channel this app can
/// post to, or a thread in one.
async fn resolve_listed(inputs: &TargetInputs<'_>, raw: &str) -> Result<Located, TargetError> {
    let (channel_id, root_id) = match raw.split_once(THREAD_SEPARATOR) {
        Some((channel_id, root_id)) => (channel_id, Some(root_id)),
        None => (raw, None),
    };
    for team in scannable(all_teams(inputs).await?)? {
        let channels = channels_of(inputs, &team).await?.unwrap_or_default();
        let Some(channel) = channels
            .into_iter()
            .find(|channel| channel.channel.id == channel_id)
        else {
            continue;
        };
        let address = channel.address();
        let target = match root_id {
            Some(root_id) => {
                confirm_thread(inputs, &team.id, channel_id, root_id, raw).await?;
                OutreachTarget::Thread {
                    channel_id: channel_id.to_owned(),
                    root_id: root_id.to_owned(),
                }
            }
            None => OutreachTarget::Channel {
                channel_id: channel_id.to_owned(),
                team_id: Some(team.id),
            },
        };
        return Ok(Located {
            target,
            service_url: proactive_service_url()?,
            display: address,
        });
    }
    Err(TargetError::NotFound(format!(
        "`{raw}` is neither a conversation this connector knows nor a channel open to this app; address a member by email"
    )))
}

/// Confirm that the thread under `root_id` still exists in that channel.
async fn confirm_thread(
    inputs: &TargetInputs<'_>,
    team: &str,
    channel_id: &str,
    root_id: &str,
    raw: &str,
) -> Result<(), TargetError> {
    let missing = || format!("the thread `{raw}` no longer exists or is closed to this app");
    let root = match inputs
        .graph
        .get_channel_message(&inputs.standing.bot_credentials, team, channel_id, root_id)
        .await
    {
        Ok(root) => root,
        Err(ProtocolError::Forbidden { status: 403, .. }) => {
            return Err(TargetError::NotFound(format!(
                "Teams does not let this app read messages in that channel (`{raw}`); reinstall the app with `ChannelMessage.Read.Group` consent"
            )));
        }
        Err(error) => return Err(gone(error, missing)),
    };
    if root.id != root_id || root.deleted || root.reply_to_id.is_some() {
        return Err(TargetError::NotFound(missing()));
    }
    Ok(())
}

fn gone(error: ProtocolError, cause: impl FnOnce() -> String) -> TargetError {
    if withheld(&error) {
        TargetError::NotFound(cause())
    } else {
        TargetError::Provider(connector_error(error))
    }
}
