//! Outreach through the Teams connector against a stateful Microsoft stand-in:
//! whom and which channels it finds, where a post or a reaction lands, and what
//! a personal chat gives back.
//!
//! The stand-in keeps what the real services keep apart: the Bot Connector and
//! Graph name a personal chat differently, Graph returns no `channelData`, its
//! continuation links carry chat ids unencoded, and a permission that was not
//! granted is a 403.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[path = "support/microsoft.rs"]
mod microsoft;
#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{
    CallMode, Connector, ContextDecision, ContextSelector, Declared, EarlierFact, Kind,
    MessageAddress, OriginEvidence, PostOrigin, REPLY_REFERENCE_VERSION, ReactionReceipt,
    ReplyReferenceEnvelope, RequestContext, ResolvedTarget, TargetError, TargetKind, TargetSpec,
    canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, TEAMS, TeamsDestination, TeamsEndpoint, TeamsKind, TeamsTarget,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::{SignedDuration, Timestamp};
use microsoft::MockMicrosoftServer;
use secrets::MapSecrets;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TENANT: &str = "11111111-1111-4111-8111-111111111111";
const APP: &str = "22222222-2222-4222-8222-222222222222";
const ADMIN_GROUP: &str = "77777777-7777-4777-8777-777777777777";
const ADA: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const BRAM: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const GUEST: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const SALES: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddd01";
const WORKSHOP: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddd02";
const CLOSED: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddd03";
const NOW: &str = "2026-12-10T10:00:00Z";

struct Channel {
    id: &'static str,
    name: &'static str,
    membership: &'static str,
}

#[derive(Clone, Copy)]
enum Failure {
    Status(u16),
    /// The reaction is placed and the connection drops before the answer.
    LostAnswer,
}

#[derive(Default)]
struct Tenant {
    installed_for: BTreeSet<&'static str>,
    personal_history_granted: bool,
    /// Graph messages of each personal chat, oldest first.
    personal: HashMap<String, Vec<Value>>,
    group_chats: BTreeSet<&'static str>,
    /// Channels by team; a team without an entry has not installed the app.
    channels: BTreeMap<&'static str, Vec<Channel>>,
    threads: BTreeSet<(String, String)>,
    /// `(conversation id, body)` of every post, and how the wire named it.
    posts: Vec<(String, Value)>,
    /// `(conversation id, message id)` of the messages that can be reacted to,
    /// as the Bot Connector names them.
    messages: BTreeSet<(&'static str, &'static str)>,
    /// `(conversation id, message id, reaction)` of the bot's reactions.
    reactions: Vec<(String, String, String)>,
    /// How the Bot Connector fails to answer a reaction, when it does.
    reaction_failure: Option<Failure>,
    /// Minutes after [`NOW`] at which the last message was written.
    minutes: i64,
}

impl Tenant {
    fn write(&mut self, member: &str, from: Value, body: &str, attachments: Value) -> String {
        self.minutes += 1;
        let chat = self.personal.entry(member.to_owned()).or_default();
        let id = format!("graph-{member}-{}", chat.len());
        chat.push(json!({
            "id": id,
            "messageType": "message",
            "createdDateTime": format!("2026-12-10T10:{:02}:00Z", self.minutes),
            "from": from,
            "body": { "contentType": "html", "content": body },
            "attachments": attachments,
        }));
        id
    }

    fn bot_post(&mut self, member: &str, activity: &Value) {
        let from = json!({ "application": { "id": APP, "displayName": "office", "applicationIdentityType": "bot" } });
        let card = activity.pointer("/attachments/0/content");
        let attachments = card.map_or(json!([]), |card| {
            json!([{
                "id": "card",
                "contentType": "application/vnd.microsoft.card.adaptive",
                "content": card.to_string(),
            }])
        });
        let body = activity["text"]
            .as_str()
            .unwrap_or("<attachment id=\"card\"></attachment>");
        self.write(member, from, body, attachments);
    }
}

fn lock(tenant: &Mutex<Tenant>) -> MutexGuard<'_, Tenant> {
    tenant.lock().unwrap_or_else(PoisonError::into_inner)
}

fn users() -> Vec<Value> {
    let user = |id, kind, enabled, name, mail| json!({ "id": id, "userType": kind, "accountEnabled": enabled, "displayName": name, "mail": mail });
    vec![
        user(BRAM, "Member", true, "Bram", "Bram@Acme.example"),
        user(ADA, "Member", true, "Ada", "ada@acme.example"),
        user(GUEST, "Guest", true, "Gast", "gast@outside.example"),
    ]
}

fn decoded(segment: &str) -> String {
    url::form_urlencoded::parse(format!("k={segment}").as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

fn answer(tenant: &mut Tenant, host: &str, url: &str, body: &[u8]) -> (u16, Value) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let query: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let segments: Vec<String> = path.trim_matches('/').split('/').map(decoded).collect();
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let forbidden = (403, json!({ "error": { "code": "Forbidden" } }));
    let missing = (404, json!({ "error": { "code": "NotFound" } }));
    match (host, segments.as_slice()) {
        ("login.microsoftonline.com", _) => (
            200,
            json!({ "token_type": "Bearer", "expires_in": 3600, "access_token": "token" }),
        ),
        ("smba.trafficmanager.net", [_, "v3", "conversations"]) => {
            let member = body["members"][0]["id"].as_str().unwrap_or_default();
            if tenant.installed_for.contains(member) {
                tenant.personal.entry(member.to_owned()).or_default();
                (201, json!({ "id": format!("a:{member}") }))
            } else {
                forbidden
            }
        }
        (
            "smba.trafficmanager.net",
            [
                _,
                "v3",
                "conversations",
                conversation,
                "activities",
                message,
                "reactions",
                reaction,
            ],
        ) => {
            if let Some(Failure::Status(status)) = tenant.reaction_failure {
                return (status, json!({}));
            }
            if !tenant.messages.contains(&(*conversation, *message)) {
                return missing;
            }
            let placed = (
                (*conversation).to_owned(),
                (*message).to_owned(),
                (*reaction).to_owned(),
            );
            if !tenant.reactions.contains(&placed) {
                tenant.reactions.push(placed);
            }
            (200, Value::Null)
        }
        ("smba.trafficmanager.net", [_, "v3", "conversations", conversation, "activities", ..]) => {
            tenant.posts.push(((*conversation).to_owned(), body.clone()));
            if let Some(member) = conversation.strip_prefix("a:") {
                tenant.bot_post(member, &body);
            }
            (201, json!({ "id": format!("sent-{}", tenant.posts.len()) }))
        }
        ("graph.microsoft.com", ["v1.0", "users"]) => {
            let filter = query.get("$filter").cloned().unwrap_or_default();
            let found = users().into_iter().filter(|user| {
                match filter.strip_prefix("mail eq '") {
                    Some(mail) => user["mail"]
                        .as_str()
                        .is_some_and(|own| own.eq_ignore_ascii_case(mail.trim_end_matches('\''))),
                    None => true,
                }
            });
            (200, json!({ "value": found.collect::<Vec<_>>() }))
        }
        ("graph.microsoft.com", ["v1.0", "users", id]) => users()
            .into_iter()
            .find(|user| user["id"] == *id)
            .map_or(missing, |user| (200, user)),
        ("graph.microsoft.com", ["v1.0", "groups"]) => {
            let team = |id, name| json!({ "id": id, "displayName": name });
            (
                200,
                json!({ "value": [team(SALES, "Sales"), team(WORKSHOP, "Workshop"), team(CLOSED, "Board")] }),
            )
        }
        ("graph.microsoft.com", ["v1.0", "groups", ADMIN_GROUP]) => {
            (200, json!({ "id": ADMIN_GROUP, "securityEnabled": true }))
        }
        ("graph.microsoft.com", ["v1.0", "groups", ADMIN_GROUP, "transitiveMembers"]) => {
            (200, json!({ "value": [{ "id": ADA }] }))
        }
        ("graph.microsoft.com", ["v1.0", "teams", team, "channels"]) => {
            tenant.channels.get(team).map_or(forbidden, |channels| {
                let listed: Vec<Value> = channels
                    .iter()
                    .map(|c| json!({ "id": c.id, "displayName": c.name, "membershipType": c.membership }))
                    .collect();
                (200, json!({ "value": listed }))
            })
        }
        ("graph.microsoft.com", ["v1.0", "teams", _, "channels", channel, "messages", root]) => {
            if tenant
                .threads
                .contains(&((*channel).to_owned(), (*root).to_owned()))
            {
                (
                    200,
                    json!({ "id": root, "messageType": "message", "createdDateTime": NOW }),
                )
            } else {
                missing
            }
        }
        ("graph.microsoft.com", ["v1.0", "chats", chat, "members"]) => {
            if tenant.group_chats.contains(chat) {
                (200, json!({ "value": [] }))
            } else {
                forbidden
            }
        }
        ("graph.microsoft.com", ["v1.0", "chats", chat, "messages"]) => {
            if !tenant.personal_history_granted {
                return forbidden;
            }
            let member = chat
                .strip_prefix("19:")
                .and_then(|rest| rest.strip_suffix(&format!("_{APP}@unq.gbl.spaces")));
            let Some(messages) = member.and_then(|member| tenant.personal.get(member)) else {
                return missing;
            };
            let skip: usize = query.get("$skip").and_then(|n| n.parse().ok()).unwrap_or(0);
            const PAGE: usize = 2;
            let page: Vec<&Value> = messages.iter().rev().skip(skip).take(PAGE).collect();
            let mut listed = json!({ "value": page });
            if messages.len() > skip + PAGE {
                listed["@odata.nextLink"] = json!(format!(
                    "https://graph.microsoft.com/v1.0/chats/{chat}/messages?$skip={}",
                    skip + PAGE
                ));
            }
            (200, listed)
        }
        _ => missing,
    }
}

struct Microsoft {
    tenant: Arc<Mutex<Tenant>>,
    server: MockMicrosoftServer,
}

impl Microsoft {
    fn start(tenant: Tenant) -> Result<Self, Box<dyn std::error::Error>> {
        let tenant = Arc::new(Mutex::new(tenant));
        let serving = Arc::clone(&tenant);
        let (server, _) = MockMicrosoftServer::start(Arc::new(move |host, url, headers, body| {
            let stated_empty = headers
                .iter()
                .any(|(name, value)| name == "content-length" && value == "0");
            if url.contains("/reactions/") && !stated_empty {
                return Some((411, vec![], vec![]));
            }
            let mut tenant = lock(&serving);
            let (status, value) = answer(&mut tenant, host, url, body);
            let lost = url.contains("/reactions/")
                && matches!(tenant.reaction_failure, Some(Failure::LostAnswer));
            (!lost).then(|| (status, vec![], value.to_string().into_bytes()))
        }))?;
        Ok(Self { tenant, server })
    }

    /// The connector as one fresh command opens it.
    fn connector(&self) -> Result<Box<dyn Connector>, Box<dyn std::error::Error>> {
        let now: Timestamp = NOW.parse()?;
        let gate = Gate::new(
            Arc::new(move || now),
            Arc::new(std::time::Instant::now),
            Report::to(|_| {}),
        );
        let base_url = self.server.base_url.clone();
        let lookup = move |key: &str| (key == API_URL_SETTING).then(|| base_url.clone());
        let endpoint = TeamsEndpoint::from_lookup_metered(
            &lookup,
            gate,
            CallMeter::new(),
            "company.message",
            CallMode::OneShot,
        )?;
        let mut declared = Declared::default();
        declared.insert_text("tenant_id", TENANT);
        declared.insert_text("app_id", APP);
        declared.insert_text("app_secret", "${SECRET}");
        declared.insert_set("admin_group_ids", vec![ADMIN_GROUP.to_owned()]);
        let secrets = MapSecrets::from_pairs([("${SECRET}", "value")]);
        Ok(TeamsKind::new(endpoint).open("acme", "teams", &declared, &secrets)?)
    }

    async fn resolve(
        &self,
        target: &str,
        held: Option<&str>,
    ) -> Result<ResolvedTarget, Box<dyn std::error::Error>> {
        let registration = registration(APP);
        let context = RequestContext::new(Some(&registration), held);
        Ok(self
            .connector()?
            .resolve_target(&TargetSpec::parse(target)?, context)
            .await?)
    }

    /// Resolve and post as `instrukt company message` does.
    async fn send(
        &self,
        target: &str,
        text: &str,
        origin: Option<&PostOrigin>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let resolved = self.resolve(target, None).await?;
        let registration = registration(APP);
        self.connector()?
            .answer(
                &resolved.conversation,
                text,
                origin,
                resolved.request_context(Some(&registration)),
            )
            .await?;
        Ok(())
    }

    /// React as `instrukt company react` does.
    async fn react(
        &self,
        (conversation, message): (&str, &str),
        reaction: Option<&str>,
        held: Option<&str>,
    ) -> Result<ReactionReceipt, Box<dyn std::error::Error>> {
        let registration = registration(APP);
        let address = MessageAddress {
            conversation: conversation.to_owned(),
            message: message.to_owned(),
        };
        let context = RequestContext::new(Some(&registration), held);
        Ok(self.connector()?.react(&address, reaction, context).await?)
    }

    fn reactions(&self) -> Vec<String> {
        let tenant = lock(&self.tenant);
        tenant
            .reactions
            .iter()
            .map(|(conversation, message, reaction)| format!("{conversation} {message} {reaction}"))
            .collect()
    }

    fn posted_to(&self) -> Vec<String> {
        let tenant = lock(&self.tenant);
        tenant.posts.iter().map(|(to, _)| to.clone()).collect()
    }
}

fn registration(app: &str) -> String {
    canonical_registration(
        TEAMS,
        &BTreeMap::from([
            ("app_id".to_owned(), app.to_owned()),
            ("tenant_id".to_owned(), TENANT.to_owned()),
        ]),
    )
}

/// The reference a turn of `sender`'s left behind.
fn held(
    app: &str,
    conversation: &str,
    target: TeamsTarget,
    at: Timestamp,
) -> Result<String, Box<dyn std::error::Error>> {
    let destination = TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target,
        reply_to_activity_id: "activity".to_owned(),
        bot_app_id: app.to_owned(),
        sender_aad_id: ADA.to_owned(),
        sender_name: None,
        tenant_id: TENANT.to_owned(),
    };
    Ok(serde_json::to_string(&ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: registration(app),
        conversation: conversation.to_owned(),
        activity_at: at,
        destination: serde_json::to_string(&destination)?,
    })?)
}

fn origin(answer_to: Option<&str>) -> PostOrigin {
    static NEXT_MARKER: AtomicU64 = AtomicU64::new(1);
    let sequence = NEXT_MARKER.fetch_add(1, Ordering::Relaxed);
    PostOrigin {
        version: 1,
        nonce: sequence.to_string(),
        digest: "digest".to_owned(),
        answer_to: answer_to.map(str::to_owned),
    }
}

/// Takes everything up to the message that last addressed the bot, as the
/// company core does.
#[derive(Default)]
struct UntilAddressed;

impl ContextSelector for UntilAddressed {
    fn set_limit(&mut self, _: usize) {}
    fn consider(&mut self, fact: &EarlierFact<'_>) -> ContextDecision {
        if fact.addressed {
            return ContextDecision::Stop;
        }
        assert!(fact.own);
        assert!(
            matches!(fact.origin, OriginEvidence::Present(_)),
            "a marker the connector wrote reads back whole"
        );
        ContextDecision::Take
    }
}

fn cause(result: Result<impl std::fmt::Debug, Box<dyn std::error::Error>>) -> String {
    match result {
        Err(error) => error.to_string(),
        Ok(done) => format!("not refused: {done:?}"),
    }
}

fn ada_only() -> Tenant {
    Tenant {
        installed_for: BTreeSet::from([ADA]),
        personal_history_granted: true,
        ..Tenant::default()
    }
}

#[tokio::test]
async fn a_question_sent_to_a_new_member_is_read_back_with_their_answer() -> TestResult {
    let microsoft = Microsoft::start(ada_only())?;
    let connector = microsoft.connector()?;
    microsoft.resolve("ada@acme.example", None).await?;
    assert!(!connector.direct_conversation_begun(ADA).await?);

    let asked = origin(Some("t3:asking"));
    microsoft
        .send(
            "Ada@Acme.example",
            "Office closes at six.",
            Some(&origin(None)),
        )
        .await?;
    microsoft
        .send("ada@acme.example", "Who is off?", Some(&asked))
        .await?;
    assert!(connector.direct_conversation_begun(ADA).await?);

    // An answer of the agent there and a private notice follow the question.
    let registration = registration(APP);
    let chat = format!("a:{ADA}");
    let now: Timestamp = NOW.parse()?;
    let reference = held(
        APP,
        &chat,
        TeamsTarget::Personal {
            chat_id: chat.clone(),
        },
        now,
    )?;
    let context = RequestContext::new(Some(&registration), Some(&reference));
    connector
        .answer(&chat, "An earlier answer.", Some(&origin(None)), context)
        .await?;
    connector
        .direct_message(ADA, "Sign in here: secret-link", context)
        .await?;

    let written_at = {
        let mut tenant = lock(&microsoft.tenant);
        let from = json!({ "user": { "id": ADA, "displayName": "Ada" } });
        tenant.write(ADA, from, "Only Kim.", json!([]));
        now + SignedDuration::from_mins(tenant.minutes)
    };
    // The Bot Connector names the message differently and a little later.
    let answered = held(
        APP,
        &chat,
        TeamsTarget::Personal {
            chat_id: chat.clone(),
        },
        written_at + SignedDuration::from_millis(400),
    )?;
    let captured = connector
        .capture(
            &chat,
            "1:connector-id",
            "Only Kim.",
            RequestContext::new(Some(&registration), Some(&answered)),
            &mut UntilAddressed,
        )
        .await?;
    let given: Vec<&str> = captured
        .selected_newest_first
        .iter()
        .map(|earlier| earlier.text.as_str())
        .collect();
    assert_eq!(given, ["Who is off?", "Office closes at six."]);
    Ok(())
}

#[tokio::test]
async fn without_the_chat_consent_only_what_needs_it_is_refused() -> TestResult {
    let microsoft = Microsoft::start(Tenant {
        personal_history_granted: false,
        ..ada_only()
    })?;
    let connector = microsoft.connector()?;
    let begun = connector.direct_conversation_begun(ADA).await;
    let asked = origin(Some("t3:asking"));
    let refused = [
        cause(begun.map_err(Into::into)),
        cause(
            microsoft
                .send("ada@acme.example", "Who is off?", Some(&asked))
                .await,
        ),
    ];
    insta::assert_snapshot!(refused.join("\n"), @r"
    Microsoft does not let this app read its personal chats; a tenant administrator grants `Chat.Read.WhereInstalled`
    nothing was posted: the answer could not be brought back: Microsoft does not let this app read its personal chats; a tenant administrator grants `Chat.Read.WhereInstalled`
    ");
    assert!(microsoft.posted_to().is_empty());

    // A message that needs no answer brought back goes out, and a message from
    // the member still arrives.
    microsoft.send("ada@acme.example", "Hello.", None).await?;
    let chat = format!("a:{ADA}");
    assert_eq!(microsoft.posted_to(), [chat.as_str()]);
    let registration = registration(APP);
    let reference = held(
        APP,
        &chat,
        TeamsTarget::Personal {
            chat_id: chat.clone(),
        },
        NOW.parse()?,
    )?;
    let captured = connector
        .capture(
            &chat,
            "id",
            "Hi",
            RequestContext::new(Some(&registration), Some(&reference)),
            &mut UntilAddressed,
        )
        .await?;
    assert_eq!(captured.text, "Hi");
    assert!(captured.selected_newest_first.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_chat_graph_does_not_know_is_unknown_and_never_stops_a_member() -> TestResult {
    let microsoft = Microsoft::start(Tenant {
        personal_history_granted: true,
        ..Tenant::default()
    })?;
    let connector = microsoft.connector()?;
    assert!(connector.direct_conversation_begun(ADA).await.is_err());

    let chat = format!("a:{ADA}");
    let target = TeamsTarget::Personal {
        chat_id: chat.clone(),
    };
    let registration = registration(APP);
    let reference = held(APP, &chat, target, NOW.parse()?)?;
    let context = RequestContext::new(Some(&registration), Some(&reference));
    let captured = connector
        .capture(&chat, "id", "Hi", context, &mut UntilAddressed)
        .await?;
    assert_eq!(captured.text, "Hi");
    assert!(captured.selected_newest_first.is_empty());
    Ok(())
}

#[tokio::test]
async fn only_an_installed_full_member_is_reached_by_email() -> TestResult {
    let microsoft = Microsoft::start(ada_only())?;
    let refused = [
        cause(microsoft.resolve("bram@acme.example", None).await),
        cause(microsoft.resolve("gast@outside.example", None).await),
        cause(microsoft.resolve("nobody@acme.example", None).await),
    ];
    insta::assert_snapshot!(refused.join("\n"), @r"
    Teams opens no personal chat with bram@acme.example: the app is not installed for them. They add it in Teams, or a Teams administrator installs it for them
    `gast@outside.example` is not the address of an active full member of this tenant
    `nobody@acme.example` is not the address of an active full member of this tenant
    ");
    // A private message without a held destination follows the same rule.
    let registration = registration(APP);
    let context = RequestContext::new(Some(&registration), None);
    let connector = microsoft.connector()?;
    assert!(
        connector
            .direct_message(GUEST, "link", context)
            .await
            .is_err()
    );
    assert!(
        connector
            .direct_message(BRAM, "link", context)
            .await
            .is_err()
    );
    connector.direct_message(ADA, "link", context).await?;
    assert_eq!(microsoft.posted_to(), [format!("a:{ADA}")]);
    Ok(())
}

#[tokio::test]
async fn members_are_listed_with_their_address_and_administrator_status() -> TestResult {
    let microsoft = Microsoft::start(Tenant::default())?;
    let members = microsoft.connector()?.list_members().await?;
    let listed: Vec<_> = members
        .iter()
        .map(|m| (m.name.as_str(), m.email.as_deref(), m.is_admin))
        .collect();
    assert_eq!(
        listed,
        [
            ("Ada", Some("ada@acme.example"), true),
            ("Bram", Some("bram@acme.example"), false),
        ]
    );
    Ok(())
}

const QUOTES_THREAD: &str = "19:quotes@thread.tacv2;messageid=1700";

fn two_teams() -> Tenant {
    let channel = |id, name, membership| Channel {
        id,
        name,
        membership,
    };
    Tenant {
        channels: BTreeMap::from([
            (
                SALES,
                vec![
                    channel("19:sales@thread.tacv2", "General", "standard"),
                    channel("19:quotes@thread.tacv2", "Quotes", "standard"),
                    channel("19:secret@thread.tacv2", "Margins", "private"),
                ],
            ),
            (
                WORKSHOP,
                vec![
                    channel("19:workshop@thread.tacv2", "General", "standard"),
                    channel("19:partners@thread.tacv2", "Partners", "unknownFutureValue"),
                ],
            ),
        ]),
        threads: BTreeSet::from([("19:quotes@thread.tacv2".to_owned(), "1700".to_owned())]),
        group_chats: BTreeSet::from(["19:crew@thread.v2"]),
        messages: BTreeSet::from([
            (QUOTES_THREAD, "1700"),
            (QUOTES_THREAD, "1701"),
            (QUOTES_THREAD, "1702"),
            ("19:crew@thread.v2", "1800"),
        ]),
        ..Tenant::default()
    }
}

#[tokio::test]
async fn only_standard_channels_of_teams_with_the_app_are_listed_and_found() -> TestResult {
    let microsoft = Microsoft::start(two_teams())?;
    let listed: Vec<String> = microsoft
        .connector()?
        .list_channels()
        .await?
        .into_iter()
        .map(|c| format!("{} private={} {}", c.address, c.is_private, c.id))
        .collect();
    insta::assert_snapshot!(listed.join("\n"), @r"
    #Sales/General private=false 19:sales@thread.tacv2
    #Sales/Quotes private=false 19:quotes@thread.tacv2
    #Workshop/General private=false 19:workshop@thread.tacv2
    ");

    for target in [
        "#sales/general",
        "#Quotes",
        "19:quotes@thread.tacv2;messageid=1700",
    ] {
        microsoft.send(target, "Posted.", None).await?;
    }
    assert_eq!(
        microsoft.posted_to(),
        [
            "19:sales@thread.tacv2",
            "19:quotes@thread.tacv2",
            "19:quotes@thread.tacv2;messageid=1700",
        ]
    );

    let mut refused = Vec::new();
    for target in [
        "#General",
        "#Sales/Margins",
        "19:partners@thread.tacv2",
        "#Board/General",
        "19:quotes@thread.tacv2;messageid=1699",
        "19:unknown@thread.v2",
    ] {
        refused.push(cause(microsoft.send(target, "Refused.", None).await));
    }
    insta::assert_snapshot!(refused.join("\n"), @r"
    `#General` names more than one channel: #Sales/General (19:sales@thread.tacv2), #Workshop/General (19:workshop@thread.tacv2)
    no channel `#Sales/Margins` is open to this app
    `19:partners@thread.tacv2` is neither a conversation this connector knows nor a channel open to this app; address a member by email
    Teams does not show this app the channels of `Board`: it is not installed there, or its installation lacks the `ChannelSettings.Read.Group` consent and has to be renewed with the current app package
    the thread `19:quotes@thread.tacv2;messageid=1699` no longer exists or is closed to this app
    `19:unknown@thread.v2` is neither a conversation this connector knows nor a channel open to this app; address a member by email
    ");
    assert_eq!(microsoft.posted_to().len(), 3);
    Ok(())
}

#[tokio::test]
async fn no_team_with_the_channel_consent_is_a_refusal_and_not_an_empty_list() -> TestResult {
    let microsoft = Microsoft::start(Tenant::default())?;
    let listed = microsoft.connector()?.list_channels().await;
    insta::assert_snapshot!(cause(listed.map_err(Into::into)), @"Teams shows this app the channels of no team: it is not installed there, or its installation lacks the `ChannelSettings.Read.Group` consent and has to be renewed with the current app package");
    Ok(())
}

#[tokio::test]
async fn a_held_conversation_is_confirmed_and_bound_to_its_registration() -> TestResult {
    let microsoft = Microsoft::start(two_teams())?;
    let now: Timestamp = NOW.parse()?;
    let crew = "19:crew@thread.v2";
    let group = |id: &str| TeamsTarget::GroupChat {
        chat_id: id.to_owned(),
    };
    let resolved = microsoft
        .resolve(crew, Some(&held(APP, crew, group(crew), now)?))
        .await?;
    assert_eq!(resolved.kind, TargetKind::Channel);

    // Removed from the chat since, a reference of another bot in the same
    // tenant, and no current registration at all.
    let left = "19:left@thread.v2";
    assert!(
        microsoft
            .resolve(left, Some(&held(APP, left, group(left), now)?))
            .await
            .is_err()
    );
    let other = "33333333-3333-4333-8333-333333333333";
    assert!(
        microsoft
            .resolve(crew, Some(&held(other, crew, group(crew), now)?))
            .await
            .is_err()
    );
    let connector = microsoft.connector()?;
    let unbound = connector
        .resolve_target(&TargetSpec::parse("#Quotes")?, RequestContext::default())
        .await;
    assert!(matches!(unbound, Err(TargetError::Provider(_))));

    // A destination resolved for one bot is refused by the connector of another.
    let elsewhere = registration(other);
    let posted = connector
        .answer(
            crew,
            "text",
            None,
            resolved.request_context(Some(&elsewhere)),
        )
        .await;
    assert!(posted.is_err());
    // And a shared destination never carries a private message.
    let own = registration(APP);
    let private = connector
        .direct_message(ADA, "link", resolved.request_context(Some(&own)))
        .await;
    assert!(private.is_err());
    assert!(microsoft.posted_to().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_reaction_lands_on_the_named_message_and_stays_single() -> TestResult {
    let microsoft = Microsoft::start(two_teams())?;
    let crew = "19:crew@thread.v2";
    let reference = held(
        APP,
        crew,
        TeamsTarget::GroupChat {
            chat_id: crew.to_owned(),
        },
        NOW.parse()?,
    )?;

    let reply = (QUOTES_THREAD, "1701");
    let first = microsoft.react(reply, None, None).await?;
    let again = microsoft.react(reply, None, None).await?;
    assert_eq!(first, again);
    assert_eq!(first.already_present, None);
    microsoft.react(reply, Some("like"), None).await?;
    // The channel alone holds the post its thread began with.
    microsoft
        .react(("19:quotes@thread.tacv2", "1700"), None, None)
        .await?;
    microsoft
        .react((crew, "1800"), None, Some(&reference))
        .await?;

    insta::assert_snapshot!(microsoft.reactions().join("\n"), @r"
    19:quotes@thread.tacv2;messageid=1700 1701 2705_whiteheavycheckmark
    19:quotes@thread.tacv2;messageid=1700 1701 like
    19:quotes@thread.tacv2;messageid=1700 1700 2705_whiteheavycheckmark
    19:crew@thread.v2 1800 2705_whiteheavycheckmark
    ");
    assert!(microsoft.posted_to().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_personal_chat_link_reaches_the_same_chat_of_this_bot_only() -> TestResult {
    let ada_chat: &'static str = "a:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let microsoft = Microsoft::start(Tenant {
        messages: BTreeSet::from([(ada_chat, "1700000005000")]),
        ..ada_only()
    })?;
    let connector = microsoft.connector()?;
    let link = |chat: String| {
        format!(
            "https://teams.microsoft.com/l/message/{chat}/1700000005000?context=%7B%22contextType%22%3A%22chat%22%7D"
        )
    };
    let own = connector.linked_message(&link(format!("19:{ADA}_{APP}@unq.gbl.spaces")))?;
    let placed = microsoft
        .react((&own.conversation, &own.message), None, None)
        .await?;
    assert_eq!(placed.conversation, ada_chat);

    // A chat between two people, and the chat of a guest with the bot.
    for chat in [format!("19:{ADA}_{BRAM}"), format!("19:{GUEST}_{APP}")] {
        let other = connector.linked_message(&link(format!("{chat}@unq.gbl.spaces")))?;
        let refused = microsoft
            .react((&other.conversation, &other.message), None, None)
            .await;
        assert!(refused.is_err());
    }
    assert_eq!(microsoft.reactions().len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_reaction_out_of_reach_is_refused_and_none_is_placed() -> TestResult {
    let microsoft = Microsoft::start(two_teams())?;
    let now: Timestamp = NOW.parse()?;
    let group = |app: &str, chat: &str| {
        let target = TeamsTarget::GroupChat {
            chat_id: chat.to_owned(),
        };
        held(app, chat, target, now)
    };
    let crew = "19:crew@thread.v2";
    let left = "19:left@thread.v2";
    let other_bot = "33333333-3333-4333-8333-333333333333";
    let deleted = microsoft.react((QUOTES_THREAD, "1699"), None, None).await;
    let left = microsoft
        .react((left, "1800"), None, Some(&group(APP, left)?))
        .await;
    let foreign = microsoft
        .react((crew, "1800"), None, Some(&group(other_bot, crew)?))
        .await;
    let private = microsoft
        .react(("19:secret@thread.tacv2", "1700"), None, None)
        .await;
    let unknown_name = microsoft
        .react((QUOTES_THREAD, "1701"), Some("white_check_mark:"), None)
        .await;
    let refused = [deleted, left, foreign, private, unknown_name].map(cause);
    insta::assert_snapshot!(refused.join("\n"), @r"
    Teams did not place the reaction: the message does not exist there or was deleted, or the app is no longer in that conversation
    this app is no longer in the group chat `19:left@thread.v2`
    reply reference registration does not match current registration
    `19:secret@thread.tacv2` is neither a conversation this connector knows nor a channel open to this app; address a member by email
    `white_check_mark:` is not a Teams reaction id, such as `like`; Microsoft lists them at https://learn.microsoft.com/microsoftteams/platform/agents-in-teams/teams-reactions-reference
    ");
    assert!(microsoft.reactions().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_reaction_teams_did_not_confirm_is_never_reported_as_placed() -> TestResult {
    let microsoft = Microsoft::start(two_teams())?;
    let mut refused = Vec::new();
    for failure in [
        Failure::Status(400),
        Failure::Status(403),
        Failure::Status(429),
        Failure::Status(502),
        Failure::LostAnswer,
    ] {
        lock(&microsoft.tenant).reaction_failure = Some(failure);
        refused.push(cause(
            microsoft.react((QUOTES_THREAD, "1701"), None, None).await,
        ));
    }
    insta::assert_snapshot!(refused.join("\n"), @r"
    Teams did not accept the reaction (HTTP 400); check the message id, and the reaction id against https://learn.microsoft.com/microsoftteams/platform/agents-in-teams/teams-reactions-reference
    Teams did not place the reaction: the message does not exist there or was deleted, or the app is no longer in that conversation
    Teams did not place the reaction: this app reacts too fast; ask again in a moment
    Teams did not confirm the reaction, which may have been placed; asking again cannot place it twice
    Teams did not confirm the reaction, which may have been placed; asking again cannot place it twice
    ");

    // Asking again after the lost answer places nothing twice.
    lock(&microsoft.tenant).reaction_failure = None;
    microsoft.react((QUOTES_THREAD, "1701"), None, None).await?;
    assert_eq!(microsoft.reactions().len(), 1);
    Ok(())
}
