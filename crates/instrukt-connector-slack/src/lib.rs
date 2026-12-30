//! The Slack connector (`slack-connector` spec): one Socket Mode connection
//! per company, opened outward with the app token; Slack's record of a
//! sender decides who is answered; the accompanying messages are read from
//! the conversation; answers are posted as the Markdown the agent wrote; and
//! Slack's status line shows the agent working. Everything around these
//! operations is the connector host's (`instrukt-company`'s
//! `connector_host`); this crate knows only the connector interface
//! (`instrukt-connector`).
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CHANNEL_AGENTS, CUSTOMER_CHANNELS, CapturedSource,
    ChannelHistory, ChannelProvisioning, Connector, ConnectorError, ContextDecision, ContextScope,
    ContextSelector, DEFAULT_CONTEXT_MESSAGES, Declaration, Declared, DeliveryAdmission,
    DirectMessageError, DirectMessageReceipt, Earlier, EarlierFact, Edit, Field, IdentifierFormat,
    Inbox, Incoming, Kind, MessageAddress, OriginEvidence, OriginMalformed, Place, PostOrigin,
    ReachableChannel, ReachableMember, ReactionReceipt, RequestContext, ResolvedTarget, Rule,
    ScheduledMessage, ScheduledReceipt, SecretResolver, Sender, TargetError, TargetSpec, Transport,
    VoiceTranscript,
};
use instrukt_outside::{CallMeter, Gate, Wait};
use jiff::Timestamp;
use serde_json::Value;
use slack_morphism::SlackApiToken;

use crate::_api::Client;

use crate::_manifest::{MANIFEST, required_bot_scopes};

/// The target every log statement of the connector carries: the module the
/// host and Slack shared before the cut, so the same settings select it.
const LOG_TARGET: &str = "instrukt_runner::connectors";

/// The connector's key under `connectors`.
pub const SLACK: &str = "slack";

/// Fallback label supplied to the conversation core when optional Slack
/// display enrichment is absent.
const FALLBACK_CONVERSATION_LABEL: &str = "Slack thread";

/// Slack's own user that posts its notices; never one of the company's own.
const SLACKBOT: &str = "USLACKBOT";

/// The subtypes Slack marks its own notices with: what Slack itself writes
/// about a conversation. Every other message, in whatever form Slack records
/// it, is a message.
const NOTICES: [&str; 20] = [
    "channel_join",
    "channel_leave",
    "channel_topic",
    "channel_purpose",
    "channel_name",
    "channel_archive",
    "channel_unarchive",
    "group_join",
    "group_leave",
    "group_topic",
    "group_purpose",
    "group_name",
    "group_archive",
    "group_unarchive",
    "channel_convert_to_private",
    "channel_convert_to_public",
    "channel_posting_permissions",
    "pinned_item",
    "unpinned_item",
    "reminder_add",
];

/// The most characters Slack takes in one posted message: a longer answer is
/// posted in parts, in order.
pub const SLACK_MESSAGE_LIMIT: usize = 12_000;

/// What `context_messages` is, as its finding and editor schema say it.
const CONTEXT_MESSAGES: &str = "the largest number of earlier messages that accompany an addressed message: a positive whole number; 10 when omitted";

/// What `channel_agents` is, as its finding and editor schema say it.
const CHANNEL_AGENTS_MEANING: &str = "the channels in which one agent serves the whole channel instead of one for each thread, each by the id `instrukt company channels` shows; none when omitted";

/// What `customer_channels` is, as its finding and editor schema say it.
const CUSTOMER_CHANNELS_MEANING: &str = "turns on one public internal channel per customer, set up on request, and names who is invited: `[members]` for every full member, or a list of email addresses; off when omitted. It limits invitations, not visibility: every full member can find and read a public channel";

/// The fields a `connectors.slack` entry takes.
pub static SLACK_DECLARATION: Declaration = Declaration {
    key: SLACK,
    transport: Transport::Connection,
    message_chars: SLACK_MESSAGE_LIMIT,
    // How a company sets up its Slack app (`slack-connector` spec, The Slack app).
    setup: "Each company's workspace has its own Slack app, named `office`: Slack shows that name as the sender of every answer and in front of the status line. Create the app from the manifest below and install it to the workspace.
A further connector of this kind has an app of its own, created from the same manifest with both names in it replaced by that connector's handle without the `@`.
The manifest includes `channels:read`, `groups:read`, and `im:read` to read public channels, private channels, and direct messages alongside `files:read` and the history scopes, and `reactions:write` to place a reaction, such as a check mark, on a message when someone asks for it. `channels:manage` and `channels:join` serve customer channels alone: a company that does not turn on `customer_channels` can leave both out.
The app token is generated in the app's settings as an app-level token with the scope `connections:write`; its reference goes into `app_token`.
The bot token is issued when the app is installed to the workspace; its reference goes into `bot_token`.
After any scope change (including upgrading an existing app for `channels:read`, `groups:read`, `im:read`, `files:read`, `reactions:write`, `channels:manage`, or `channels:join`), a person who may manage the workspace's Slack apps opens the app on `api.slack.com/apps`, adds the manifest's scopes under OAuth & Permissions and reinstalls the app to the workspace. If Slack then shows another bot token than the stored one, its holder enters it through private entry (`instrukt secrets set <NAME> --company <name>`); it never goes into a message.
An app without `files:read` or `reactions:write` keeps serving: `instrukt events status` names what is missing and stops naming it once Slack grants it. To verify reactions, have the agent check off a test message and look at that message in Slack.
Where `customer_channels` is on, the same holds for `channels:manage` and `channels:join`.
Where `channel_agents` lists a channel, the app also has to receive the messages of its channels: a person who may manage the app adds `message.channels` and `message.groups` under Event Subscriptions, Subscribe to bot events. No reinstall and no new token is needed. Without them the agent of such a channel learns of an edited or removed reply, and of a new one in a thread older than thirty days, only after the next reconnect. Slack then sends the messages of every channel the app is in; instrukt keeps none of their text and passes over those of other channels.
The agent hears a channel only once it is in it: a person invites it, or it enters a customer's channel it sets up.",
    manifest: Some(MANIFEST),
    fields: &[
        Field {
            name: "app_token",
            rule: Rule::SecretReference {
                required: true,
                source: "the app-level token with the scope `connections:write`, generated in the Slack app's settings",
            },
        },
        Field {
            name: "bot_token",
            rule: Rule::SecretReference {
                required: true,
                source: "the bot token Slack issues when the app is installed to the workspace",
            },
        },
        Field {
            name: "context_messages",
            rule: Rule::PositiveCount {
                default: DEFAULT_CONTEXT_MESSAGES,
                meaning: CONTEXT_MESSAGES,
            },
        },
        Field {
            name: CUSTOMER_CHANNELS,
            rule: Rule::IdentifierSet {
                required: false,
                format: IdentifierFormat::Invitee,
                meaning: CUSTOMER_CHANNELS_MEANING,
            },
        },
        Field {
            name: CHANNEL_AGENTS,
            rule: Rule::IdentifierSet {
                required: false,
                format: IdentifierFormat::Code { first: "CG" },
                meaning: CHANNEL_AGENTS_MEANING,
            },
        },
    ],
};

/// About how often a status that stays is set again: Slack drops it after
/// two minutes. The status is a courtesy; nothing promises this timing.
pub(crate) const STATUS_INTERVAL: Duration = Duration::from_secs(30);

/// The default bound on a Slack Web API call.
const WEB_API_TIMEOUT: Duration = Duration::from_secs(30);
/// How long one status call may take.
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);

/// The setting that points the connector at a local stand-in for Slack.
/// Only a loopback address is accepted.
pub const API_URL_SETTING: &str = "INSTRUKT_SLACK_API_URL";

/// Slack's Web API.
const SLACK_API: &str = "https://slack.com/api";

#[derive(Debug, thiserror::Error)]
pub enum SlackError {
    /// A Web API failure, naming the method and Slack's error code; never a
    /// token.
    #[error("Slack {method}: {cause}")]
    Api { method: String, cause: String },
    /// The outside gate answered with a wait: Slack is unavailable for this
    /// method, with what Slack answered when a request ran.
    #[error("{}; {wait}", unavailable_cause(method, cause.as_deref()))]
    Unavailable {
        method: String,
        cause: Option<String>,
        wait: Wait,
    },
    /// A Slack response confirms the post was rejected.
    #[error("Slack {method}: {cause}")]
    RejectedPost { method: String, cause: String },
    /// Slack refused some of the invited people, each with its own reason; the
    /// call itself was accepted.
    #[error("Slack conversations.invite refused {} people", .0.len())]
    RefusedPeople(Vec<instrukt_connector::RefusedInvitation>),
    #[error(
        "`{API_URL_SETTING}` may only name a loopback address (http://127.0.0.1, http://localhost or http://[::1]); unset it to reach Slack"
    )]
    Endpoint,
    #[error("Slack offered a Socket Mode address outside its own TLS hosts; nothing was connected")]
    Socket,
}

/// The cause of an unavailable call, without the wait's rendering.
fn unavailable_cause(method: &str, cause: Option<&str>) -> String {
    match cause {
        Some(cause) => format!("Slack {method}: {cause}"),
        None => format!("Slack {method}"),
    }
}

fn uri(text: &str) -> Option<http::Uri> {
    text.parse().ok()
}

fn loopback(uri: &http::Uri) -> bool {
    matches!(
        uri.host(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    )
}

/// Where the connector reaches Slack: Slack's own TLS hosts, or a local
/// stand-in on a loopback address. Read once when the runner starts.
#[derive(Debug, Clone)]
pub struct SlackEndpoint {
    /// The outside gate every client this endpoint makes judges through.
    gate: Gate,
    /// Host-made outside-call meter counting Slack Web API, file download, and Socket Mode opens.
    meter: CallMeter,
    caller: String,
    api: String,
    local: bool,
}

impl SlackEndpoint {
    /// Slack's own hosts unless [`API_URL_SETTING`], as `lookup` reads the
    /// environment, names a loopback address; any other value refuses. Every
    /// call it makes is judged by `gate`, which keeps Slack's waits.
    pub fn from_lookup(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
    ) -> Result<Self, SlackError> {
        Self::from_lookup_metered(lookup, gate, CallMeter::new(), "connector.slack")
    }

    /// Like [`Self::from_lookup`], attaching the host-made outside-call `meter`
    /// and caller identity.
    pub fn from_lookup_metered(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
    ) -> Result<Self, SlackError> {
        match lookup(API_URL_SETTING)
            .as_deref()
            .filter(|url| !url.trim().is_empty())
        {
            None => Ok(Self {
                gate,
                meter,
                caller: caller.to_owned(),
                api: SLACK_API.into(),
                local: false,
            }),
            Some(url) => {
                let parsed = uri(url).ok_or(SlackError::Endpoint)?;
                if !matches!(parsed.scheme_str(), Some("http" | "https")) || !loopback(&parsed) {
                    return Err(SlackError::Endpoint);
                }
                Ok(Self {
                    gate,
                    meter,
                    caller: caller.to_owned(),
                    api: url.trim_end_matches('/').to_owned(),
                    local: true,
                })
            }
        }
    }

    /// Whether a Socket Mode address Slack offered may be connected to:
    /// one of Slack's TLS hosts, or the local stand-in's loopback address.
    pub(crate) fn admits_socket(&self, url: &str) -> bool {
        let Some(parsed) = uri(url) else {
            return false;
        };
        if self.local {
            return matches!(parsed.scheme_str(), Some("ws" | "wss")) && loopback(&parsed);
        }
        parsed.scheme_str() == Some("wss")
            && parsed
                .host()
                .is_some_and(|host| host == "slack.com" || host.ends_with(".slack.com"))
    }
}

/// One company's named Slack Web API, with the tokens its admitted generation
/// resolved, as its connector's opening drew them through the resolver.
pub struct SlackApi {
    company: String,
    connector: String,
    endpoint: SlackEndpoint,
    app_token: SlackApiToken,
    bot_token: SlackApiToken,
    client: Arc<Client>,
    /// How the Socket Mode handshake checks Slack's certificate: as `client` does.
    socket_tls: Arc<rustls::ClientConfig>,
    admission_client: reqwest::Client,
    download_client: reqwest::Client,
}

/// A Slack message time (`<seconds>.<micros>`) as microseconds.
fn ts_micros(ts: &str) -> Option<i64> {
    let (seconds, micros) = ts.split_once('.').unwrap_or((ts, "0"));
    let seconds: i64 = seconds.parse().ok()?;
    let micros: i64 = format!("{micros:0<6}").get(..6)?.parse().ok()?;
    seconds.checked_mul(1_000_000)?.checked_add(micros)
}

fn ts_time(ts: &str) -> Option<Timestamp> {
    Timestamp::from_microsecond(ts_micros(ts)?).ok()
}

fn message_ts(m: &Value) -> Option<i64> {
    m.get("ts").and_then(Value::as_str).and_then(ts_micros)
}

/// Slack metadata event type and payload keys carried on ordinary session posts
/// (explicit replies and direct outreach), distinct from `instrukt_private`.
pub(crate) const SESSION_POST_METADATA_EVENT: &str = "instrukt_session_post";
pub(crate) const SESSION_POST_VERSION_KEY: &str = "v";
pub(crate) const SESSION_POST_NONCE_KEY: &str = "n";
pub(crate) const SESSION_POST_DIGEST_KEY: &str = "d";
pub(crate) const SESSION_POST_ANSWER_KEY: &str = "a";

/// Slack metadata event type carried on platform voice transcript echo posts so
/// `read_context` excludes own-app echo posts from later conversation context.
pub(crate) const VOICE_TRANSCRIPT_METADATA_EVENT: &str = "instrukt_voice_transcript";

/// Whether `message` carries Slack metadata `event_type: "instrukt_private"`,
/// marking a private platform DM that must never accompany any turn to the agent.
fn is_instrukt_private(message: &Value) -> bool {
    message
        .pointer("/metadata/event_type")
        .and_then(Value::as_str)
        == Some("instrukt_private")
}

/// Whether `message` carries Slack metadata `event_type: "instrukt_voice_transcript"`,
/// marking a platform voice transcript echo post.
fn is_voice_transcript(message: &Value) -> bool {
    message
        .pointer("/metadata/event_type")
        .and_then(Value::as_str)
        == Some(VOICE_TRANSCRIPT_METADATA_EVENT)
}

fn is_bounded_lower_hex(text: &str, max_len: usize) -> bool {
    !text.is_empty()
        && text.len() <= max_len
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Decode a recognized session-post authorship marker from Slack message
/// metadata. Ordinary unmarked posts and unrelated metadata types return
/// [`OriginEvidence::Absent`].
fn decode_post_origin(message: &Value) -> OriginEvidence {
    let Some(metadata) = message.get("metadata") else {
        return OriginEvidence::Absent;
    };
    if metadata.get("event_type").and_then(Value::as_str) != Some(SESSION_POST_METADATA_EVENT) {
        return OriginEvidence::Absent;
    }
    let Some(payload) = metadata.get("event_payload").and_then(Value::as_object) else {
        return OriginEvidence::Malformed(OriginMalformed::MissingPayload);
    };
    let Some(version) = payload
        .get(SESSION_POST_VERSION_KEY)
        .and_then(Value::as_str)
        .and_then(|v| v.parse::<u8>().ok())
    else {
        return OriginEvidence::Malformed(OriginMalformed::InvalidVersion);
    };
    let Some(nonce) = payload
        .get(SESSION_POST_NONCE_KEY)
        .and_then(Value::as_str)
        .filter(|n| is_bounded_lower_hex(n, 64))
    else {
        return OriginEvidence::Malformed(OriginMalformed::InvalidNonce);
    };
    let Some(digest) = payload
        .get(SESSION_POST_DIGEST_KEY)
        .and_then(Value::as_str)
        .filter(|d| is_bounded_lower_hex(d, 128))
    else {
        return OriginEvidence::Malformed(OriginMalformed::InvalidDigest);
    };
    OriginEvidence::Present(PostOrigin {
        version,
        nonce: nonce.to_owned(),
        digest: digest.to_owned(),
        answer_to: payload
            .get(SESSION_POST_ANSWER_KEY)
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// The connector's own identity in its workspace.
#[derive(Debug, Clone)]
struct Me {
    user: String,
    bot: Option<String>,
    /// The workspace the app is installed in.
    team: String,
}

/// The subtypes of a message a person newly wrote, besides none: one that
/// carried a file, one written with `/me`, and a thread reply also sent to
/// the conversation.
const NEWLY_WRITTEN: [&str; 3] = ["file_share", "me_message", "thread_broadcast"];

/// Whether `event` is a message a person wrote, edited since or not: no
/// subtype or one of [`NEWLY_WRITTEN`]. A deletion and every other record is
/// not. What accompanies an addressed message is not filtered by this.
fn written(event: &Value) -> bool {
    let subtype = event.get("subtype").and_then(Value::as_str);
    subtype.is_none_or(|subtype| NEWLY_WRITTEN.contains(&subtype))
}

/// Slack's mark that a message was edited.
const EDITED: &str = "edited";

/// The last edit of an addressed message, which Slack marks with its time;
/// `None` when the message stands as first written.
fn addressing_edit(message: &Value) -> Result<Option<Edit>, &'static str> {
    let Some(edited) = message.get(EDITED) else {
        return Ok(None);
    };
    edited["ts"]
        .as_str()
        .and_then(ts_time)
        .map(|at| {
            Some(Edit {
                at,
                addressed: true,
            })
        })
        .ok_or("edit without a valid time")
}

/// Nonempty human sender of `message`, excluding self and bot posts.
fn human_sender<'a>(message: &'a Value, me: &Me) -> Option<&'a str> {
    if own_message(message, me) || message.get("bot_id").is_some() {
        return None;
    }
    message["user"].as_str().filter(|user| !user.is_empty())
}

/// Whether `message`'s text mentions this app's user identity (`<@U...>`).
fn mentions_agent(message: &Value, me: &Me) -> bool {
    message["text"]
        .as_str()
        .is_some_and(|text| text.contains(&format!("<@{}>", me.user)))
}

/// How a Slack record was observed, determining how it addresses this app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddressEvidence {
    /// Live Events API `app_mention` event.
    LiveAppMention,
    /// Live Events API `message` event in a direct-message (`channel_type == "im"`) channel.
    LiveDirectMessage,
    /// History record in a direct-message conversation.
    HistoryDirectMessage,
    /// History record in a channel or thread where an explicit `<@user>` tag addresses the app.
    HistoryChannelOrThread,
}

/// The nonempty human sender of `record` when it addresses `me` under
/// `evidence`, edited or not; `None` for self, bots, subtypes no person
/// writes, or unaddressed channel history records.
pub(crate) fn addressed_sender<'a>(
    record: &'a Value,
    me: &Me,
    evidence: AddressEvidence,
) -> Option<&'a str> {
    if !written(record) {
        return None;
    }
    let sender = human_sender(record, me)?;
    let addressed = match evidence {
        AddressEvidence::LiveAppMention
        | AddressEvidence::LiveDirectMessage
        | AddressEvidence::HistoryDirectMessage => true,
        AddressEvidence::HistoryChannelOrThread => mentions_agent(record, me),
    };
    addressed.then_some(sender)
}

/// Whether `message` is one of Slack's own notices about a conversation.
/// Every other message is kept, in whatever form Slack records it.
fn notice(message: &Value) -> bool {
    message
        .get("subtype")
        .and_then(Value::as_str)
        .is_some_and(|subtype| NOTICES.contains(&subtype))
}

/// Whether Slack's record shows a person who is one of the company's own:
/// an active account, no bot and not Slackbot, no guest, and of the
/// workspace the app is installed in. A record that leaves one of these
/// undecided admits no one. The name is the display name, the real name
/// when that is empty, the Slack id when Slack gives neither.
fn admission(record: &Value, me: &Me) -> Option<Sender> {
    let flag = |name: &str| record.get(name).and_then(Value::as_bool);
    let id = record.get("id").and_then(Value::as_str)?;
    let enterprise_teams = record
        .get("enterprise_user")
        .and_then(|e| e.get("teams"))
        .and_then(Value::as_array);
    let in_workspace = record.get("team_id").and_then(Value::as_str) == Some(me.team.as_str())
        || enterprise_teams.is_some_and(|teams| {
            teams
                .iter()
                .any(|team| team.as_str() == Some(me.team.as_str()))
        });
    let own = flag("deleted") == Some(false)
        && flag("is_bot") == Some(false)
        && id != SLACKBOT
        && flag("is_restricted") == Some(false)
        && flag("is_ultra_restricted") == Some(false)
        && in_workspace;
    let is_admin = flag("is_admin") == Some(true)
        || flag("is_owner") == Some(true)
        || flag("is_primary_owner") == Some(true);
    own.then(|| Sender {
        name: name(record).unwrap_or_else(|| id.to_owned()),
        email: email(record),
        is_admin,
    })
}

/// A person's canonical email address in Slack's record, trimmed and
/// lowercased; `None` when absent or empty.
fn email(record: &Value) -> Option<String> {
    record
        .get("profile")
        .and_then(|p| p.get("email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_lowercase)
}

/// A person's name in Slack's record: their display name, or their real
/// name when that is empty.
fn name(record: &Value) -> Option<String> {
    raw_profile_name(record).map(|raw| raw.trim().to_owned())
}

/// A person's unaltered profile name in Slack's record (display name, falling
/// back to real name when blank), preserving every character exactly as stored
/// without trimming or mangling; `None` when no profile name is present.
fn raw_profile_name(record: &Value) -> Option<String> {
    let profile = record.get("profile");
    [
        profile.and_then(|p| p.get("display_name")),
        profile.and_then(|p| p.get("real_name")),
        record.get("real_name"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .find(|candidate| !candidate.trim().is_empty())
    .map(str::to_owned)
}

/// Cached Slack display name and canonical email for one workspace user id.
#[derive(Debug, Clone)]
struct UserProfile {
    name: String,
    email: Option<String>,
}

/// The people's names and emails one intake pass needs, each asked of Slack
/// once. A name Slack cannot give is the Slack id.
struct Names<'a> {
    api: &'a SlackApi,
    known: &'a Mutex<HashMap<String, UserProfile>>,
}
impl Names<'_> {
    async fn of(&mut self, user: &str) -> UserProfile {
        if let Some(profile) = self
            .known
            .lock()
            .ok()
            .and_then(|known| known.get(user).cloned())
        {
            return profile;
        }
        let found = match self.api.user(user).await {
            Ok(record) => UserProfile {
                name: name(&record).unwrap_or_else(|| user.to_owned()),
                email: email(&record),
            },
            Err(_) => UserProfile {
                name: user.to_owned(),
                email: None,
            },
        };
        self.remember(user, &found.name, found.email.as_deref());
        found
    }

    fn remember(&self, user: &str, name: &str, email: Option<&str>) {
        if let Ok(mut known) = self.known.lock() {
            known.insert(
                user.to_owned(),
                UserProfile {
                    name: name.to_owned(),
                    email: email
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .map(str::to_lowercase),
                },
            );
        }
    }
}

/// Collects every distinct Slack user id referenced in `text` (`<@U...>` or
/// `<@U...|label>`) and `earlier` (`user` field + mentions in `text`).
fn referenced_users<'a>(text: &'a str, earlier: &'a [Value]) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::new();
    let mut users = Vec::new();
    let mut push = |id: &'a str| {
        if !id.is_empty() && seen.insert(id) {
            users.push(id);
        }
    };
    fn scan_mentions<'a>(mut rest: &'a str, push: &mut impl FnMut(&'a str)) {
        while let Some(start) = rest.find("<@") {
            let after = &rest[start + 2..];
            let Some(end) = after.find('>') else {
                break;
            };
            let inner = &after[..end];
            let user = inner.split('|').next().unwrap_or(inner);
            push(user);
            rest = &after[end + 1..];
        }
    }
    scan_mentions(text, &mut push);
    for m in earlier {
        if let Some(user) = m.get("user").and_then(Value::as_str) {
            push(user);
        }
        if let Some(body) = m.get("text").and_then(Value::as_str) {
            scan_mentions(body, &mut push);
        }
    }
    users
}

fn written_mentions(text: &str, mut name: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<@") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('>') {
            Some(end) => {
                let inner = &after[..end];
                let user = inner.split('|').next().unwrap_or(inner);
                out.push('@');
                out.push_str(&name(user));
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// `<channel>/<thread ts>` for a channel thread, `<channel>` for a direct
/// message.
fn split_conversation(conversation: &str) -> (&str, Option<&str>) {
    match conversation.split_once('/') {
        Some((channel, thread)) => (channel, Some(thread)),
        None => (conversation, None),
    }
}

/// The Slack kind of this process: its endpoint, built once when the runner
/// starts, and the bot identity each `(company, connector)`'s tokens answered
/// with, asked of Slack once while those tokens stay.
type IdentityKey = (String, String);
type IdentityCache = Arc<Mutex<HashMap<IdentityKey, (String, Me)>>>;

pub struct SlackKind {
    endpoint: SlackEndpoint,
    identities: IdentityCache,
}

impl SlackKind {
    pub fn new(endpoint: SlackEndpoint) -> Self {
        Self {
            endpoint,
            identities: Arc::default(),
        }
    }

    /// The Slack kind of a process whose environment `lookup` answers,
    /// judging through the host's `gate` and counting calls in `meter`: its
    /// endpoint refuses a Slack API address that is neither Slack's own nor a
    /// loopback stand-in.
    pub fn build(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        _mode: instrukt_connector::CallMode,
    ) -> Result<Box<dyn Kind>, ConnectorError> {
        SlackEndpoint::from_lookup_metered(lookup, gate, meter, caller)
            .map(|endpoint| Box::new(Self::new(endpoint)) as Box<dyn Kind>)
            .map_err(|error| ConnectorError::new(error.to_string()))
    }
}

#[async_trait::async_trait]
impl Kind for SlackKind {
    fn declaration(&self) -> &'static Declaration {
        &SLACK_DECLARATION
    }

    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let token = |field: &str| -> Result<String, ConnectorError> {
            let reference = declared.text(field).ok_or_else(|| {
                ConnectorError::new(format!(
                    "the slack connector `{connector}` declares no {field}"
                ))
            })?;
            secrets.resolve(reference)
        };
        let api = SlackApi::new(
            company,
            connector,
            &self.endpoint,
            token("app_token")?,
            token("bot_token")?,
        )
        .map_err(slack_failed)?;
        Ok(Box::new(Slack {
            api,
            context_messages: declared
                .count("context_messages")
                .unwrap_or(DEFAULT_CONTEXT_MESSAGES),
            customer_channels: declared.set(CUSTOMER_CHANNELS).is_some(),
            channel_agents: declared
                .set(CHANNEL_AGENTS)
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            identities: Arc::clone(&self.identities),
            names: Arc::default(),
        }))
    }
}

/// One company's named Slack connector.
struct Slack {
    api: SlackApi,
    context_messages: u64,
    /// Whether the company turned customer channels on for this connector.
    customer_channels: bool,
    /// The channels that have one agent each.
    channel_agents: BTreeSet<String>,
    identities: IdentityCache,
    /// The people's names and emails asked of Slack while this connector is open.
    names: Arc<Mutex<HashMap<String, UserProfile>>>,
}

impl Slack {
    fn identity_key(&self) -> (String, String) {
        (self.api.company.clone(), self.api.connector.clone())
    }

    fn cached_identity(&self) -> Option<Me> {
        let identities = self.identities.lock().ok()?;
        let (token, me) = identities.get(&self.identity_key())?;
        (token == &self.api.bot_token.token_value.0).then(|| me.clone())
    }

    /// The bot's identity in its workspace, asked of Slack once for these
    /// tokens.
    async fn me(&self) -> Result<Me, SlackError> {
        if let Some(me) = self.cached_identity() {
            return Ok(me);
        }
        let key = self.identity_key();
        let me = self.api.identity().await?;
        if let Ok(mut identities) = self.identities.lock() {
            identities.insert(key, (self.api.bot_token.token_value.0.clone(), me.clone()));
        }
        Ok(me)
    }

    fn names(&self) -> Names<'_> {
        Names {
            api: &self.api,
            known: &self.names,
        }
    }

    /// The addressed `text` and the `earlier` records, newest first, as the
    /// agent reads them, with the display facts of `conversation`.
    async fn captured(
        &self,
        conversation: &str,
        text: &str,
        earlier: &[Value],
        me: &Me,
    ) -> CapturedSource {
        let mut names = self.names();
        for user in referenced_users(text, earlier) {
            let _ = names.of(user).await;
        }
        let mut captured = cached_names(&self.names, |lookup| {
            render_context(text, earlier, me, lookup)
        });
        let (channel, thread) = split_conversation(conversation);
        let info = self
            .api
            .read("conversations.info", &[("channel", channel)])
            .await
            .ok();
        captured.display = match info {
            Some(info) => {
                let info = &info["channel"];
                if thread.is_none() {
                    match info["user"].as_str() {
                        Some(user) => {
                            let resolved = names.of(user).await.name;
                            (resolved != user).then_some(
                                instrukt_connector::ConversationDisplay::Direct(resolved),
                            )
                        }
                        None => None,
                    }
                } else {
                    info["name"]
                        .as_str()
                        .filter(|name| !name.is_empty())
                        .map(|name| {
                            instrukt_connector::ConversationDisplay::Channel(name.to_owned())
                        })
                }
            }
            None => None,
        };
        captured
    }
}

fn cached_names<T>(
    names: &Mutex<HashMap<String, UserProfile>>,
    render: impl FnOnce(&mut dyn FnMut(&str) -> UserProfile) -> T,
) -> T {
    let known = names.try_lock().ok();
    render(&mut |user| {
        known
            .as_ref()
            .and_then(|names| names.get(user))
            .cloned()
            .unwrap_or_else(|| UserProfile {
                name: user.to_owned(),
                email: None,
            })
    })
}

fn failed(error: impl std::fmt::Display) -> ConnectorError {
    ConnectorError::new(error.to_string())
}

/// A Slack failure as the interface carries it: an unavailable call with the
/// outside gate's wait, anything else as its cause.
fn slack_failed(error: SlackError) -> ConnectorError {
    match error {
        SlackError::Unavailable {
            method,
            cause,
            wait,
        } => ConnectorError::waiting(unavailable_cause(&method, cause.as_deref()), wait),
        other => failed(other),
    }
}

/// An undecided sender, its cause after `prefix`, with the outside gate's
/// wait when Slack was unavailable.
fn undecided(error: SlackError, prefix: &str) -> Admission {
    match error {
        SlackError::Unavailable {
            method,
            cause,
            wait,
        } => Admission::Undecided {
            cause: format!("{prefix}{}", unavailable_cause(&method, cause.as_deref())),
            wait: Some(wait),
        },
        other => Admission::Undecided {
            cause: format!("{prefix}{other}"),
            wait: None,
        },
    }
}

fn own_message(message: &Value, me: &Me) -> bool {
    message["bot_id"]
        .as_str()
        .is_some_and(|bot| Some(bot) == me.bot.as_deref())
        || message["user"].as_str() == Some(me.user.as_str())
}

mod _api;
mod _channels;
mod _files;
mod _history;
mod _latest;
mod _manifest;
mod _outside;
mod _reactions;
mod _scheduled;
mod _socket_mode;
mod _targets;
mod read_back;

#[async_trait::async_trait]
impl Connector for Slack {
    async fn check_permissions(
        &self,
    ) -> Result<instrukt_connector::PermissionCheck, ConnectorError> {
        let required = required_bot_scopes(self.customer_channels).map_err(|error| {
            failed(format!(
                "the Slack app manifest names no bot scopes: {error}"
            ))
        })?;
        self.api.check_scopes(&required).await.map_err(slack_failed)
    }

    async fn fetch_attachment(
        &self,
        _conversation: &str,
        _message: &str,
        attachment: &instrukt_connector::Attachment,
        max_bytes: usize,
        _context: RequestContext<'_>,
    ) -> Result<instrukt_connector::FetchedAttachment, instrukt_connector::AttachmentFetchError>
    {
        _files::fetch_attachment(&self.api, attachment, max_bytes).await
    }

    async fn read_back_page(
        &self,
        from: Timestamp,
        position: Option<String>,
    ) -> Result<instrukt_connector::ReadBackPage, instrukt_connector::ReadBackError> {
        self.history_page(from, position).await
    }

    fn limits(&self) -> instrukt_connector::Limits {
        instrukt_connector::Limits {
            message_chars: SLACK_MESSAGE_LIMIT,
            working_refresh: Some(STATUS_INTERVAL),
        }
    }

    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        _socket_mode::session(&self.api, &self.channel_agents, inbox, shutdown).await
    }

    /// Slack's record of the sender read now decides: one of the company's
    /// own, or not. Slack answering that it shows the app no such user is
    /// not one of the company's own; every other failure decides nothing.
    async fn admit(&self, sender: &str) -> Admission {
        self.admit_for_delivery(sender).await.admission
    }

    async fn admit_for_delivery(&self, sender: &str) -> DeliveryAdmission {
        let me = match self.me().await {
            Ok(me) => me,
            Err(error) => {
                return DeliveryAdmission {
                    admission: undecided(error, ""),
                    speaker_display_name: None,
                };
            }
        };
        match self.api.user(sender).await {
            Ok(record) => match admission(&record, &me) {
                Some(admitted) => {
                    self.names()
                        .remember(sender, &admitted.name, admitted.email.as_deref());
                    let speaker_display_name = raw_profile_name(&record);
                    DeliveryAdmission {
                        admission: Admission::Admitted(admitted),
                        speaker_display_name,
                    }
                }
                None => DeliveryAdmission {
                    admission: Admission::NotOwn,
                    speaker_display_name: None,
                },
            },
            Err(SlackError::Api { cause, .. })
                if cause == "user_not_found" || cause == "user_not_visible" =>
            {
                DeliveryAdmission {
                    admission: Admission::NotOwn,
                    speaker_display_name: None,
                }
            }
            Err(error) => DeliveryAdmission {
                admission: undecided(error, "who sent it cannot be looked up yet: "),
                speaker_display_name: None,
            },
        }
    }

    fn supports_voice_transcript(&self) -> bool {
        true
    }

    async fn post_voice_transcript(
        &self,
        conversation: &str,
        transcript: VoiceTranscript<'_>,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.api
            .post_voice_transcript(conversation, transcript)
            .await
            .map_err(slack_failed)
    }

    async fn capture(
        &self,
        conversation: &str,
        message: &str,
        text: &str,
        _context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        let limit = usize::try_from(self.context_messages).unwrap_or(usize::MAX);
        let me = self.me().await.map_err(slack_failed)?;
        let selected_raw = read_context(self, conversation, message, &me, limit, selector)
            .await
            .map_err(slack_failed)?;
        Ok(self.captured(conversation, text, &selected_raw, &me).await)
    }

    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        origin: Option<&PostOrigin>,
        _context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        self.api
            .answer(conversation, part, origin)
            .await
            .map_err(|error| AnswerError::new(error.to_string()))
    }

    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.api
            .post(conversation, text)
            .await
            .map_err(slack_failed)
    }

    async fn unavailable_notice(
        &self,
        conversation: &str,
        member: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.api
            .post(conversation, &format!("<@{member}> {text}"))
            .await
            .map_err(slack_failed)
    }

    async fn direct_message(
        &self,
        recipient: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        self.api
            .post_private_dm(recipient, text)
            .await
            .map_err(|error| match error {
                SlackError::Unavailable { .. } => DirectMessageError::Retryable(error.to_string()),
                other => DirectMessageError::Final(other.to_string()),
            })
    }

    /// A channel conversation's thread; a direct message's addressed message.
    fn place(&self, conversation: &str, message: &str) -> Place {
        let (channel, thread) = split_conversation(conversation);
        Place(channel.to_owned(), thread.unwrap_or(message).to_owned())
    }

    /// Show `text` on Slack's thread status line, or clear it with an empty
    /// status when `None`.
    async fn status(
        &self,
        place: &Place,
        text: Option<&str>,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.api
            .status(&place.0, &place.1, text.unwrap_or(""))
            .await
            .map_err(slack_failed)
    }

    async fn latest_when_edited(
        &self,
        conversation: &str,
        message: &str,
        edited_at: Timestamp,
        _context: RequestContext<'_>,
    ) -> Result<bool, ConnectorError> {
        _latest::latest_when_edited(self, conversation, message, edited_at).await
    }

    async fn list_members(&self) -> Result<Vec<ReachableMember>, ConnectorError> {
        _targets::list_members(self).await
    }

    fn channel_provisioning(&self) -> Option<&dyn ChannelProvisioning> {
        Some(self)
    }

    async fn list_channels(&self) -> Result<Vec<ReachableChannel>, ConnectorError> {
        _targets::list_channels(self).await
    }

    fn channel_history(&self) -> Option<&dyn ChannelHistory> {
        Some(self)
    }

    async fn resolve_target(
        &self,
        spec: &TargetSpec,
        _context: RequestContext<'_>,
    ) -> Result<ResolvedTarget, TargetError> {
        _targets::resolve_target(self, spec).await
    }

    async fn confirm_reply_destination(
        &self,
        conversation: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), TargetError> {
        _targets::confirm_reply_destination(self, conversation).await
    }

    async fn direct_conversation_begun(&self, recipient: &str) -> Result<bool, ConnectorError> {
        _targets::direct_conversation_begun(self, recipient).await
    }

    fn supports_scheduled_messages(&self) -> bool {
        true
    }

    async fn schedule_message(
        &self,
        conversation: &str,
        text: &str,
        post_at: Timestamp,
    ) -> Result<ScheduledReceipt, ConnectorError> {
        _scheduled::schedule_message(self, conversation, text, post_at).await
    }

    async fn list_scheduled_messages(
        &self,
        target: Option<&ResolvedTarget>,
    ) -> Result<Vec<ScheduledMessage>, ConnectorError> {
        _scheduled::list_scheduled_messages(self, target).await
    }

    async fn cancel_scheduled_message(
        &self,
        id: &str,
        conversation: Option<&str>,
    ) -> Result<String, ConnectorError> {
        _scheduled::cancel_scheduled_message(self, id, conversation).await
    }

    fn linked_message(&self, link: &str) -> Result<MessageAddress, ConnectorError> {
        _reactions::linked_message(link)
    }

    async fn react(
        &self,
        message: &MessageAddress,
        reaction: Option<&str>,
        _context: RequestContext<'_>,
    ) -> Result<ReactionReceipt, ConnectorError> {
        _reactions::react(self, message, reaction).await
    }
}

/// Read earlier messages strictly before `message`, driving `selector`
/// newest-first over proven contiguous ranges and returning only the raw Slack
/// records accepted with [`ContextDecision::Take`] (still newest first).
///
/// History is newest first. Replies are oldest first within a time range, so
/// visit recent ranges first and split a full range before trusting its first
/// page to contain the most recent replies; never offer an incomplete
/// oldest-first reply page until that range is exhausted (`!more`).
async fn read_context(
    slack: &Slack,
    conversation: &str,
    message: &str,
    me: &Me,
    limit: usize,
    selector: &mut dyn ContextSelector,
) -> Result<Vec<Value>, SlackError> {
    use std::collections::BTreeMap;
    use std::ops::Bound;

    selector.set_limit(limit);
    let (channel, raw_thread) = split_conversation(conversation);
    let (scope, address_evidence) = match raw_thread {
        None => (
            ContextScope::Conversation,
            AddressEvidence::HistoryDirectMessage,
        ),
        Some(thread) if thread == message => (
            ContextScope::Surrounding,
            AddressEvidence::HistoryChannelOrThread,
        ),
        Some(_) => (
            ContextScope::Conversation,
            AddressEvidence::HistoryChannelOrThread,
        ),
    };
    let thread = raw_thread.filter(|thread| *thread != message);
    let method = if thread.is_some() {
        "conversations.replies"
    } else {
        "conversations.history"
    };
    let latest = ts_micros(message).ok_or_else(|| SlackError::Api {
        method: method.into(),
        cause: "invalid message time".into(),
    })?;
    // An exclusive lower bound one tick before the root includes the root.
    let root = thread.and_then(ts_micros).map(|at| at.saturating_sub(1));
    let recent = root.map(|root| root.max(latest.saturating_sub(60_000_000)));
    let mut earlier = recent
        .zip(root)
        .filter(|(low, root)| low > root)
        .map(|(low, root)| (Some(root), low.saturating_add(1)))
        .into_iter()
        .collect::<Vec<_>>();
    let mut range = (recent, latest);
    let mut cursor = None::<String>;
    let mut messages = BTreeMap::new();
    let mut selected = Vec::new();
    let mut offered_until = latest;
    loop {
        let (lower, upper) = range;
        let latest = slack_timestamp(upper);
        let oldest = lower.map(slack_timestamp);
        let mut args = vec![
            ("channel", channel),
            ("latest", latest.as_str()),
            ("inclusive", "false"),
            ("include_all_metadata", "true"),
            ("limit", "200"),
        ];
        if let Some(oldest) = &oldest {
            args.push(("oldest", oldest));
        }
        if let Some(thread) = thread {
            args.push(("ts", thread));
        }
        if let Some(cursor) = &cursor {
            args.push(("cursor", cursor));
        }
        let body = slack.api.read(method, &args).await?;
        let page = body
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| SlackError::Api {
                method: method.into(),
                cause: "no messages".into(),
            })?;
        let next_cursor = body
            .pointer("/response_metadata/next_cursor")
            .and_then(Value::as_str)
            .filter(|cursor| !cursor.is_empty());
        let more =
            next_cursor.is_some() || body.get("has_more").and_then(Value::as_bool) == Some(true);
        for item in page {
            let Some(at) =
                message_ts(item).filter(|at| *at < upper && lower.is_none_or(|low| *at > low))
            else {
                continue;
            };
            if notice(item)
                || is_instrukt_private(item)
                || (own_message(item, me) && is_voice_transcript(item))
                || messages.contains_key(&at)
            {
                continue;
            }
            messages.insert(at, item.clone());
        }

        if thread.is_none() || !more {
            let lower_bound = lower.unwrap_or(i64::MIN);
            let mut lowest_offered = None;
            for (&at, m) in messages
                .range((Bound::Excluded(lower_bound), Bound::Excluded(offered_until)))
                .rev()
            {
                lowest_offered = Some(at);
                let own = own_message(m, me);
                let origin = if own {
                    decode_post_origin(m)
                } else {
                    OriginEvidence::Absent
                };
                let fact = EarlierFact {
                    id: m.get("ts").and_then(Value::as_str),
                    own,
                    origin: &origin,
                    addressed: m.get(EDITED).is_none()
                        && addressed_sender(m, me, address_evidence).is_some(),
                    scope,
                };
                match selector.consider(&fact) {
                    ContextDecision::Take => selected.push(m.clone()),
                    ContextDecision::Skip => {}
                    ContextDecision::Stop => return Ok(selected),
                }
            }
            if thread.is_some() {
                offered_until = lower.map_or(i64::MIN, |low| low.saturating_add(1));
            } else if let Some(lowest) = lowest_offered {
                offered_until = lowest;
            }
        }
        if !more {
            let Some(next) = earlier.pop() else {
                return Ok(selected);
            };
            range = next;
            cursor = None;
        } else if let Some(low) = lower.filter(|low| upper.saturating_sub(*low) > 2) {
            let mid = low.midpoint(upper);
            earlier.push((Some(low), mid.saturating_add(1)));
            range = (Some(mid), upper);
            cursor = None;
        } else if let Some(next) = next_cursor {
            cursor = Some(next.to_owned());
        } else if thread.is_none()
            && let Some(oldest) = page
                .iter()
                .filter_map(message_ts)
                .filter(|at| *at < upper)
                .min()
        {
            range.1 = oldest;
        } else {
            return Err(SlackError::Api {
                method: method.into(),
                cause: "missing continuation for context".into(),
            });
        }
    }
}

fn slack_timestamp(micros: i64) -> String {
    format!(
        "{}.{:06}",
        micros.div_euclid(1_000_000),
        micros.rem_euclid(1_000_000)
    )
}

fn render_context(
    text: &str,
    selected_newest_first: &[Value],
    me: &Me,
    lookup: &mut dyn FnMut(&str) -> UserProfile,
) -> CapturedSource {
    let text = written_mentions(text, |user| lookup(user).name);
    let selected_newest_first = selected_newest_first
        .iter()
        .map(|m| {
            let own = own_message(m, me);
            let user = m.get("user").and_then(Value::as_str).unwrap_or_default();
            let (speaker, email) = if user.is_empty() {
                (
                    m.get("username")
                        .or_else(|| m.get("bot_id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    None,
                )
            } else {
                let profile = lookup(user);
                (profile.name, (!own).then_some(profile.email).flatten())
            };
            Earlier {
                id: m.get("ts").and_then(Value::as_str).map(str::to_owned),
                speaker,
                email,
                own,
                at: m.get("ts").and_then(Value::as_str).and_then(ts_time),
                text: written_mentions(
                    m.get("text").and_then(Value::as_str).unwrap_or_default(),
                    |u| lookup(u).name,
                ),
                answer_to: None,
            }
        })
        .collect();
    CapturedSource {
        display: None,
        fallback_label: Some(FALLBACK_CONVERSATION_LABEL.to_owned()),
        text,
        selected_newest_first,
        attachments: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Me, SlackEndpoint, admission, notice, split_conversation, ts_micros};
    use serde_json::{Value, json};
    use std::collections::HashMap;

    fn system() -> instrukt_outside::Gate {
        instrukt_outside::Gate::new(
            std::sync::Arc::new(jiff::Timestamp::now),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::to(|_| {}),
        )
    }

    fn me() -> Me {
        Me {
            user: "UAGENT".into(),
            bot: Some("BAGENT".into()),
            team: "T1".into(),
        }
    }

    fn member() -> Value {
        json!({"id": "U1", "team_id": "T1", "deleted": false, "is_bot": false, "is_restricted": false, "is_ultra_restricted": false, "profile": {"display_name": "", "real_name": "Alex Example", "email": "alex@example.com"}})
    }

    #[test]
    fn only_a_full_member_of_the_installed_workspace_is_answered() {
        let admitted = admission(&member(), &me()).unwrap();
        assert!(admitted.email.is_some());
        let changed = |field: &str, value: Value| {
            let mut record = member();
            record[field] = value;
            admission(&record, &me())
        };
        assert_eq!(changed("deleted", json!(true)), None);
        assert_eq!(changed("is_bot", json!(true)), None);
        assert_eq!(changed("is_restricted", json!(true)), None);
        assert_eq!(changed("is_ultra_restricted", json!(true)), None);
        assert_eq!(changed("team_id", json!("T2")), None);
        assert_eq!(changed("id", json!("USLACKBOT")), None);
        // A record that leaves a deciding field undecided admits no one.
        let mut undecided = member();
        undecided
            .as_object_mut()
            .unwrap()
            .remove("is_ultra_restricted");
        assert_eq!(admission(&undecided, &me()), None);
        // In an Enterprise organization, the workspaces it lists decide.
        let mut enterprise = changed_team(member());
        enterprise["enterprise_user"] = json!({"teams": ["T9", "T1"]});
        assert!(admission(&enterprise, &me()).is_some());
    }

    fn changed_team(mut record: Value) -> Value {
        record["team_id"] = json!("E1");
        record
    }

    #[test]
    fn only_the_listed_subtypes_are_slacks_own_notices() {
        assert!(notice(&json!({"subtype": "channel_join"})));
        assert!(notice(&json!({"subtype": "reminder_add"})));
        assert!(!notice(&json!({"subtype": "thread_broadcast"})));
        assert!(!notice(&json!({"subtype": "a_form_slack_adds_later"})));
        assert!(!notice(&json!({"text": "a message"})));
    }

    #[test]
    fn slack_times_order_by_their_microseconds() {
        assert_eq!(ts_micros("1700000000.000100"), Some(1_700_000_000_000_100));
        assert!(ts_micros("1700000000.000000") < ts_micros("1700000000.0001"));
        assert_eq!(split_conversation("C1/170.1"), ("C1", Some("170.1")));
        assert_eq!(split_conversation("D1"), ("D1", None));
    }

    #[test]
    fn only_slack_or_a_loopback_stand_in_receives_tokens() {
        let lookup =
            |settings: HashMap<String, String>| move |name: &str| settings.get(name).cloned();
        let at = |url: &str| {
            let set = lookup(HashMap::from([(
                super::API_URL_SETTING.to_owned(),
                url.to_owned(),
            )]));
            SlackEndpoint::from_lookup(&set, system())
        };
        let unset = lookup(HashMap::new());
        assert_eq!(
            SlackEndpoint::from_lookup(&unset, system()).unwrap().api,
            super::SLACK_API
        );
        assert_eq!(
            at("http://127.0.0.1:9/api").unwrap().api,
            "http://127.0.0.1:9/api"
        );
        for refused in [
            "http://example.com/api",
            "https://slack.example/api",
            "ftp://127.0.0.1/",
            "nonsense",
        ] {
            assert!(at(refused).is_err(), "{refused}");
        }
        let prod = SlackEndpoint::from_lookup(&unset, system()).unwrap();
        assert!(prod.admits_socket("wss://wss-primary.slack.com/link/?ticket=abc"));
        assert!(!prod.admits_socket("ws://wss-primary.slack.com/link/?ticket=abc"));
        assert!(!prod.admits_socket("wss://evil.example/link/?ticket=abc"));
        assert!(!prod.admits_socket("ws://127.0.0.1:9000/link"));
        let local = at("http://127.0.0.1:9/api").unwrap();
        assert!(local.admits_socket("ws://127.0.0.1:9000/link"));
        assert!(!local.admits_socket("wss://wss-primary.slack.com/link/?ticket=abc"));
    }

    #[test]
    fn admission_marks_workspace_admin_owner_and_primary_owner_flags() {
        let me = Me {
            user: "UAGENT".into(),
            bot: Some("BAGENT".into()),
            team: "T1".into(),
        };
        let base = |extra: (&str, bool)| {
            let mut rec = json!({
                "id": "U1",
                "team_id": "T1",
                "deleted": false,
                "is_bot": false,
                "is_restricted": false,
                "is_ultra_restricted": false,
                "profile": {"display_name": "Steven", "email": "steven@example.com"},
            });
            rec[extra.0] = json!(extra.1);
            admission(&rec, &me).unwrap()
        };
        assert!(!base(("is_admin", false)).is_admin);
        assert!(base(("is_admin", true)).is_admin);
        assert!(base(("is_owner", true)).is_admin);
        assert!(base(("is_primary_owner", true)).is_admin);
    }

    #[test]
    fn receive_carries_the_declared_connector_name() {
        use crate::_socket_mode::receive;
        let event = json!({
            "type": "app_mention",
            "channel": "C1",
            "user": "U1",
            "text": "<@UAGENT> hello",
            "ts": "1700000001.000100"
        });
        let incoming = receive(
            "assistant-two",
            &me(),
            &event,
            serde_json::from_value(event.clone()).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(incoming.connector, "assistant-two");
        assert_eq!(incoming.conversation, "C1/1700000001.000100");
        assert_eq!(incoming.sender, "U1");
    }

    #[test]
    fn is_instrukt_private_matches_private_metadata_event() {
        let private_dm = json!({
            "ts": "1.1",
            "user": "UAGENT",
            "metadata": {"event_type": "instrukt_private"},
            "text": "sign in link"
        });
        assert!(super::is_instrukt_private(&private_dm));
    }

    #[test]
    fn is_instrukt_private_ignores_session_post_metadata_event() {
        let reply = json!({
            "ts": "1.1",
            "user": "UAGENT",
            "metadata": {"event_type": super::SESSION_POST_METADATA_EVENT},
            "text": "reply"
        });
        assert!(!super::is_instrukt_private(&reply));
    }

    #[test]
    fn is_voice_transcript_matches_only_voice_transcript_metadata_event() {
        let echo = json!({
            "ts": "1.1",
            "user": "UAGENT",
            "metadata": {"event_type": super::VOICE_TRANSCRIPT_METADATA_EVENT, "event_payload": {}},
            "text": "Anna said: hello"
        });
        assert!(super::is_voice_transcript(&echo));
        let ordinary = json!({
            "ts": "1.2",
            "user": "UAGENT",
            "metadata": {"event_type": super::SESSION_POST_METADATA_EVENT},
            "text": "reply"
        });
        assert!(!super::is_voice_transcript(&ordinary));
    }

    #[test]
    fn raw_profile_name_preserves_characters_unaltered_and_omits_blank_profiles() {
        let special = json!({
            "id": "U1",
            "profile": {"display_name": " Ann*a_B ", "real_name": "Anna"}
        });
        assert_eq!(
            super::raw_profile_name(&special).as_deref(),
            Some(" Ann*a_B ")
        );
        let fallback_real = json!({
            "id": "U2",
            "profile": {"display_name": "   ", "real_name": "Real_Name*"}
        });
        assert_eq!(
            super::raw_profile_name(&fallback_real).as_deref(),
            Some("Real_Name*")
        );
        let unnamed = json!({
            "id": "U3",
            "profile": {"display_name": "", "real_name": "   "}
        });
        assert_eq!(super::raw_profile_name(&unnamed), None);
    }

    #[test]
    fn addressed_sender_accepts_file_share_direct_message_in_history() {
        let fresh_dm = json!({
            "ts": "1.4",
            "user": "U1",
            "subtype": "file_share",
            "text": ""
        });
        assert_eq!(
            super::addressed_sender(
                &fresh_dm,
                &me(),
                super::AddressEvidence::HistoryDirectMessage
            ),
            Some("U1")
        );
    }

    #[test]
    fn unknown_subtype_is_neither_notice_nor_addressed_in_channel_history() {
        let unknown_subtype = json!({
            "ts": "1.5",
            "user": "U2",
            "subtype": "huddle_thread",
            "text": "<@UAGENT> huddle"
        });
        assert!(!notice(&unknown_subtype));
        assert_eq!(
            super::addressed_sender(
                &unknown_subtype,
                &me(),
                super::AddressEvidence::HistoryChannelOrThread
            ),
            None
        );
    }

    #[test]
    fn decode_post_origin_is_absent_without_metadata() {
        assert_eq!(
            super::decode_post_origin(&json!({"ts": "1.1", "text": "ordinary"})),
            instrukt_connector::OriginEvidence::Absent
        );
    }

    #[test]
    fn decode_post_origin_is_absent_for_unrelated_metadata_event() {
        let record = json!({
            "ts": "1.2",
            "metadata": {"event_type": "other_app_event", "event_payload": {}}
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Absent
        );
    }

    #[test]
    fn decode_post_origin_reports_missing_payload() {
        let record = json!({
            "ts": "1.3",
            "metadata": {"event_type": super::SESSION_POST_METADATA_EVENT}
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Malformed(
                instrukt_connector::OriginMalformed::MissingPayload
            )
        );
    }

    #[test]
    fn decode_post_origin_reports_invalid_version() {
        let record = json!({
            "ts": "1.4",
            "metadata": {
                "event_type": super::SESSION_POST_METADATA_EVENT,
                "event_payload": {
                    super::SESSION_POST_VERSION_KEY: "abc",
                    super::SESSION_POST_NONCE_KEY: "abcd",
                    super::SESSION_POST_DIGEST_KEY: "abcd"
                }
            }
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Malformed(
                instrukt_connector::OriginMalformed::InvalidVersion
            )
        );
    }

    #[test]
    fn decode_post_origin_reports_invalid_nonce() {
        let record = json!({
            "ts": "1.5",
            "metadata": {
                "event_type": super::SESSION_POST_METADATA_EVENT,
                "event_payload": {
                    super::SESSION_POST_VERSION_KEY: "1",
                    super::SESSION_POST_NONCE_KEY: "NOT_HEX",
                    super::SESSION_POST_DIGEST_KEY: "abcd"
                }
            }
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Malformed(
                instrukt_connector::OriginMalformed::InvalidNonce
            )
        );
    }

    #[test]
    fn decode_post_origin_reports_invalid_digest() {
        let record = json!({
            "ts": "1.6",
            "metadata": {
                "event_type": super::SESSION_POST_METADATA_EVENT,
                "event_payload": {
                    super::SESSION_POST_VERSION_KEY: "1",
                    super::SESSION_POST_NONCE_KEY: "0123456789abcdef0123456789abcdef",
                    super::SESSION_POST_DIGEST_KEY: ""
                }
            }
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Malformed(
                instrukt_connector::OriginMalformed::InvalidDigest
            )
        );
    }

    #[test]
    fn decode_post_origin_decodes_valid_marker() {
        let record = json!({
            "ts": "1.7",
            "metadata": {
                "event_type": super::SESSION_POST_METADATA_EVENT,
                "event_payload": {
                    super::SESSION_POST_VERSION_KEY: "1",
                    super::SESSION_POST_NONCE_KEY: "0123456789abcdef0123456789abcdef",
                    super::SESSION_POST_DIGEST_KEY: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                }
            }
        });
        assert_eq!(
            super::decode_post_origin(&record),
            instrukt_connector::OriginEvidence::Present(instrukt_connector::PostOrigin {
                version: 1,
                nonce: "0123456789abcdef0123456789abcdef".into(),
                digest: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
                answer_to: None,
            })
        );
    }
}
