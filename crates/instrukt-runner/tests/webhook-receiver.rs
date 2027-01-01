//! What senders get from the loopback receiver over real connections, and what
//! the reacting computer makes of their deliveries, with a real `nats-server`
//! between the two.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use hmac::{Hmac, KeyInit as _, Mac as _};
use instrukt_core::config::{
    Admitted, COMPANY_SCHEMA_VERSION, Configuration, ConversationRouteIdentity, Current,
    GLOBAL_SCHEMA_VERSION, NatsSettings, serve,
};
use instrukt_core::digest::sha256_hex;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_core::state_db::StateRead;
use instrukt_outside::CallMeter;
use instrukt_runner::events::EventEnvelope;
use instrukt_runner::interfaces::{
    ConversationIngressRequest, ConversationIntake, ConversationIntakeError,
    ConversationVerifyOutcome,
};
use instrukt_runner::jailed::{
    HelpdeskStore, MintVerificationOutcome, VisitorChannelInput, mint_verification_token,
};
use instrukt_runner::state::RunnerState;
use instrukt_runner::transport::{EventScope, EventTransport, NatsClient};
use instrukt_runner::webhooks::{
    HELPDESK_VERIFY_PREFIX, Pass, ServeRequest, WebhookError, WebhookIntake, serve_prepared,
};
use instrukt_test_support::nats::NatsServer;
use instrukt_test_support::wait::wait_until;
use jiff::{SignedDuration, Timestamp};
use sha2::Sha256;
use tokio::sync::watch;
use tracing::field::Visit;

type Failure = Box<dyn std::error::Error>;

const SIGNED: &str = "/hooks/inbound/company/acme/erp";
const SIGN_IN: &str = "/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef";
fn signing_key() -> String {
    format!("synthetic-signing-key-{}", std::process::id())
}
/// How long a broken receiver may keep a test waiting.
const PATIENCE: Duration = Duration::from_secs(20);

/// This receiver declares no conversation route, so nothing reaches it.
struct NoConversations;

#[async_trait::async_trait]
impl ConversationIntake for NoConversations {
    fn kind_supports_handshake(&self, _: &str) -> bool {
        false
    }
    async fn verify_http(
        &self,
        _: ConversationIngressRequest<'_>,
    ) -> Result<ConversationVerifyOutcome, ConversationIntakeError> {
        Err(ConversationIntakeError::Unavailable("no route".into()))
    }
    fn validate_local_acceptance(
        &self,
        _: &Home,
        _: Option<&Admitted>,
        _: &ConversationRouteIdentity,
        _: &str,
        _: &[u8],
    ) -> Result<(), ConversationIntakeError> {
        Err(ConversationIntakeError::Unavailable("no route".into()))
    }
}

/// A running receiver that holds no home, and the computer that reacts, whose
/// company `acme` declares the signed source `erp`.
struct Receiver {
    home: Home,
    reacting: Home,
    port: u16,
    nats: NatsClient,
    stop: watch::Sender<bool>,
    serving: Option<JoinHandle<Result<(), WebhookError>>>,
    _server: NatsServer,
    _dir: tempfile::TempDir,
}

impl Receiver {
    fn start() -> Result<Self, Failure> {
        let server = NatsServer::with_jetstream()?;
        let seed = nkeys::KeyPair::new_user().seed()?;
        let nats = NatsClient::connect_local(&NatsSettings {
            local: server.url.clone(),
            cluster: None,
            seed: seed.clone(),
        })?;
        let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-receiver-"))?;
        let home = Home::at_user_home(dir.path().join("this"));
        let reacting = Home::at_user_home(dir.path().join("other"));
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let (ingress, reacts) = (machine_id(&home)?, machine_id(&reacting)?);
        // The port is the ingress computer's own.
        for (home, port) in [
            (&home, format!("port: {port}, ")),
            (&reacting, String::new()),
        ] {
            fsx::create_dir_all(home.root())?;
            fsx::write(
                home.global_config(),
                format!(
                    "schema_version: {GLOBAL_SCHEMA_VERSION}\n\
                     nats: {{local: {{url: '{}'}}, seed: '${{NATS_SEED}}'}}\n\
                     ingress: {{computer: '{ingress}', reactions: '{reacts}', {port}url: 'https://ingress.example.test'}}\n",
                    server.url,
                ),
            )?;
            secrets(home.root(), &format!("NATS_SEED={seed}\n"))?;
        }
        declare(
            &reacting,
            "acme",
            "{erp: {verify: native, secret: '${HOOK}'}}",
        )?;
        secrets(
            &company(&reacting, "acme"),
            &format!("HOOK={}\n", signing_key()),
        )?;

        let (stop, stopped) = watch::channel(false);
        let serving = std::thread::spawn({
            let home = home.clone();
            move || {
                serve_prepared(ServeRequest {
                    home: &home,
                    clock: Arc::new(|| {
                        Timestamp::UNIX_EPOCH + SignedDuration::from_secs(1_900_000_000)
                    }),
                    socket_activation: false,
                    prepared: None,
                    conversation_intake: Arc::new(NoConversations),
                    meter: CallMeter::new(),
                    shutdown: Some(stopped),
                })
            }
        });
        wait_until("the receiver", PATIENCE, || {
            serving.is_finished() || TcpStream::connect(("127.0.0.1", port)).is_ok()
        })?;
        Ok(Self {
            home,
            reacting,
            port,
            nats,
            stop,
            serving: Some(serving),
            _server: server,
            _dir: dir,
        })
    }

    fn connect(&self) -> Result<Connection, Failure> {
        let stream = TcpStream::connect(("127.0.0.1", self.port))?;
        stream.set_read_timeout(Some(PATIENCE))?;
        Ok(Connection(BufReader::new(stream)))
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// The signed delivery of `body`, as an ordinary client sends it.
    fn delivery(
        &self,
        client: &reqwest::Client,
        body: &str,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        Ok(client
            .post(self.url(SIGNED))
            .header("X-Hook-Signature", signature(body)?)
            .body(body.to_owned()))
    }

    /// One pass of `home`'s computer over the stored deliveries; the first read
    /// waits `patience` for one.
    fn pass(&self, home: &Home, patience: Option<Duration>) -> Result<Pass, Failure> {
        let transport = EventTransport::from_config(&Configuration::load_global(home)?)?;
        let computer = machine_id(home)?;
        let intake = WebhookIntake::new(
            RunnerState::new(home),
            Arc::new(transport),
            computer.as_str(),
        );
        Ok(intake.pass(patience)?)
    }

    /// How many deliveries the queue holds.
    fn stored(&self) -> Result<u64, Failure> {
        let queue = self.nats.stream_info("INSTRUKT_INBOUND")?;
        Ok(queue.map_or(0, |info| info.state.messages))
    }

    /// The events the reacting computer makes of what is stored.
    fn reacted(&self) -> Result<Vec<EventEnvelope>, Failure> {
        assert_eq!(self.pass(&self.reacting, None)?, Pass::Done);
        self.events()
    }

    /// The published events, in the order the stream holds them.
    fn events(&self) -> Result<Vec<EventEnvelope>, Failure> {
        let stream = EventScope::Cluster.stream();
        let held = self
            .nats
            .stream_info(stream)?
            .map_or(0, |info| info.state.messages);
        (1..=held)
            .map(|sequence| {
                let message = self.nats.message(stream, sequence)?.ok_or("no message")?;
                Ok(EventEnvelope::decode(std::str::from_utf8(
                    &message.payload,
                )?)?)
            })
            .collect()
    }

    /// How the receiver ended, once it has.
    fn ended(&mut self) -> Result<Result<(), WebhookError>, Failure> {
        let serving = self.serving.take().ok_or("the receiver ended before")?;
        wait_until("the receiver's end", PATIENCE, || serving.is_finished())?;
        serving.join().map_err(|_| "the receiver panicked".into())
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Some(serving) = self.serving.take() {
            serving.join().ok();
        }
    }
}

fn company(home: &Home, name: &str) -> std::path::PathBuf {
    home.root().join("companies").join(name)
}

/// Gives `home` the company `name` with `webhooks`, and no secret.
fn declare(home: &Home, name: &str, webhooks: &str) -> Result<(), Failure> {
    fsx::create_dir_all(company(home, name))?;
    fsx::write(
        company(home, name).join("company.yaml"),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: {name}\nwebhooks: {webhooks}\n"
        ),
    )?;
    Ok(())
}

fn secrets(dir: &std::path::Path, values: &str) -> Result<(), Failure> {
    use std::os::unix::fs::PermissionsExt as _;
    let file = dir.join("secrets.env");
    fsx::write(&file, values)?;
    fsx::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// One connection of a sender that writes its requests itself.
struct Connection(BufReader<TcpStream>);

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Connection {
    fn send(&mut self, bytes: impl AsRef<[u8]>) -> Result<(), Failure> {
        Ok(self.0.get_mut().write_all(bytes.as_ref())?)
    }

    /// Everything up to the next blank line.
    fn head(&mut self) -> Result<String, Failure> {
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            if self.0.read_line(&mut head)? == 0 {
                return Err(format!("the connection ended after {head:?}").into());
            }
        }
        Ok(head.to_ascii_lowercase())
    }

    fn answer(&mut self) -> Result<Answer, Failure> {
        let head = self.head()?;
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .map_or(Ok(0), |length| length.trim().parse())?;
        let mut body = vec![0; length];
        self.0.read_exact(&mut body)?;
        Ok(Answer {
            status: head.split(' ').nth(1).ok_or("no status")?.parse()?,
            head,
            body: String::from_utf8(body)?,
        })
    }

    /// Sends the head of a delivery of `body` and returns once the receiver
    /// asks for the body, so it is being handled from then on.
    fn open_delivery(&mut self, body: &str) -> Result<(), Failure> {
        self.send(format!(
            "POST {SIGNED} HTTP/1.1\r\nHost: localhost\r\nX-Hook-Signature: {}\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            signature(body)?,
            body.len()
        ))?;
        let interim = self.head()?;
        if !interim.starts_with("http/1.1 100 ") {
            return Err(format!("the body was not asked for: {interim}").into());
        }
        Ok(())
    }
}

fn signature(body: &str) -> Result<String, Failure> {
    let mut mac = Hmac::<Sha256>::new_from_slice(signing_key().as_bytes())?;
    mac.update(body.as_bytes());
    Ok(format!(
        "sha256={}",
        hex::encode(mac.finalize().into_bytes())
    ))
}

/// The native document of invoice `number`.
fn invoice(number: usize) -> String {
    format!(r#"{{"name":"invoice.paid","payload":{{"invoice":{number}}}}}"#)
}

/// Sends `requests` at the same moment; their statuses, in no order.
fn at_once(
    requests: impl IntoIterator<Item = reqwest::RequestBuilder>,
) -> Result<Vec<u16>, Failure> {
    let answers = instrukt_outside::runtime::runtime()?.block_on(async {
        let sent = requests
            .into_iter()
            .map(|request| request.timeout(PATIENCE).send());
        futures_util::future::join_all(sent).await
    });
    let mut statuses = answers
        .into_iter()
        .map(|answer| Ok(answer?.status().as_u16()))
        .collect::<Result<Vec<_>, reqwest::Error>>()?;
    statuses.sort_unstable();
    Ok(statuses)
}

#[test]
fn a_signature_covers_the_bytes_sent_in_pieces() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    // Spacing and escapes that any re-encoding of the document would change.
    let body = "{ \"payload\" : {\"note\":\"caf\\u00e9\\/\"},\r\n \"name\":\"note.kept\" }";
    let (first, rest) = body.split_at(17);
    let mut sender = receiver.connect()?;
    sender.send(format!(
        "POST {SIGNED} HTTP/1.1\r\nHost: localhost\r\nX-Hook-Signature: {}\r\nTransfer-Encoding: chunked\r\n\r\n\
         {:x}\r\n{first}\r\n{:x}\r\n{rest}\r\n0\r\n\r\n",
        signature(body)?,
        first.len(),
        rest.len()
    ))?;
    let answer = sender.answer()?;
    assert_eq!((answer.status, answer.body.as_str()), (202, "stored\n"));
    assert!(
        answer
            .head
            .contains("content-type: text/plain; charset=utf-8\r\n")
    );
    assert_eq!(receiver.reacted()?[0].data["note"], "café/");
    Ok(())
}

#[test]
fn repeats_of_one_delivery_that_arrive_together_are_published_once() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let client = reqwest::Client::new();
    let delivery = receiver.delivery(&client, &invoice(1))?;
    let statuses = at_once((0..12).filter_map(|_| delivery.try_clone()))?;
    assert_eq!(statuses, [202; 12]);
    assert_eq!(receiver.reacted()?.len(), 1);
    Ok(())
}

#[test]
fn of_returns_for_one_sign_in_that_arrive_together_one_is_kept() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let client = reqwest::Client::new();
    let statuses = at_once((0..12).map(|turn| {
        client.get(receiver.url(&format!("{SIGN_IN}?state=one-state&code=code-{turn}")))
    }))?;
    assert_eq!(statuses, [200; 12]);
    let kept = receiver.nats.stream_info("INSTRUKT_SIGN_IN")?;
    assert_eq!(kept.map(|info| info.state.last_sequence), Some(1));
    Ok(())
}

#[test]
fn of_confirmations_with_one_link_that_arrive_together_one_verifies() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let minted = mint_verification_token(
        &HelpdeskStore::new(&receiver.home),
        &VisitorChannelInput {
            company: &ProjectSlug::parse("acme")?,
            connector: "website",
            conversation: "conversation-1",
            sender_id: "visitor-1",
            sender_display: None,
            reply_context_json: None,
        },
        "visitor@example.test",
        SignedDuration::from_hours(1),
        Timestamp::UNIX_EPOCH + SignedDuration::from_secs(1_900_000_000),
    )?;
    let MintVerificationOutcome::Issued(challenge) = minted else {
        return Err("no verification link was issued".into());
    };
    let link = receiver.url(&format!("{HELPDESK_VERIFY_PREFIX}{}", challenge.raw_token));
    let client = reqwest::Client::new();
    let statuses = at_once((0..8).map(|_| client.post(&link)))?;
    assert_eq!(statuses, [200, 410, 410, 410, 410, 410, 410, 410]);
    Ok(())
}

/// A later state replaces an earlier one by the time of its event, so that is
/// when the queue stored the delivery, however late it is read.
#[test]
fn deliveries_of_one_source_are_published_in_the_order_they_were_stored() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let client = reqwest::Client::new();
    let deliveries = (0..24).map(|number| receiver.delivery(&client, &invoice(number)));
    let statuses = at_once(deliveries.collect::<Result<Vec<_>, _>>()?)?;
    assert_eq!(statuses, [202; 24]);
    let all_stored = Timestamp::now();
    let events = receiver.reacted()?;
    assert_eq!(events.len(), 24);
    assert!(events.is_sorted_by_key(|event| event.time.timestamp()));
    assert!(events[23].time.timestamp() <= all_stored);
    assert_eq!(receiver.stored()?, 0);
    Ok(())
}

/// The reacting computer's runner serves the configuration it last admitted. A
/// home added since is read for its first delivery all the same.
#[test]
fn a_delivery_waits_for_its_homes_repair_and_holds_up_no_other() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let reacting = &receiver.reacting;
    serve(
        reacting,
        &Current::new(Admitted::load(reacting)?.generation),
    );
    declare(
        reacting,
        "beta",
        "{erp: {verify: native, secret: '${BETA_HOOK}'}}",
    )?;
    let client = reqwest::Client::new();
    let for_beta = client
        .post(receiver.url("/hooks/inbound/company/beta/erp"))
        .header("X-Hook-Signature", signature(&invoice(1))?)
        .body(invoice(1));
    assert_eq!(at_once([for_beta])?, [202]);
    assert_eq!(at_once([receiver.delivery(&client, &invoice(2))?])?, [202]);

    assert_eq!(receiver.pass(&receiver.home, None)?, Pass::NotReacting);
    let homes = |events: Vec<EventEnvelope>| -> Vec<String> {
        events.into_iter().map(|event| event.home.into()).collect()
    };
    assert_eq!(homes(receiver.reacted()?), ["company:acme"]);
    assert_eq!(receiver.stored()?, 1);

    secrets(
        &company(reacting, "beta"),
        &format!("BETA_HOOK={}\n", signing_key()),
    )?;
    receiver.pass(reacting, Some(PATIENCE))?;
    assert_eq!(homes(receiver.events()?), ["company:acme", "company:beta"]);
    assert_eq!(receiver.stored()?, 0);
    Ok(())
}

/// A stranger tries more addresses than are recorded, and then the developer
/// makes a typing error.
#[test]
fn many_unknown_addresses_neither_grow_the_record_nor_displace_a_declared_one()
-> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let client = reqwest::Client::new();
    let unsigned = |path: &str| client.post(receiver.url(path)).body("{}");
    let mut sent = vec![unsigned(SIGNED), unsigned(SIGNED)];
    sent.extend((0..210).map(|n| unsigned(&format!("/hooks/inbound/company/stranger-{n}/erp"))));
    let overlong = "x".repeat(200);
    sent.push(unsigned(&format!("/hooks/inbound/company/{overlong}/erp")));
    assert!(at_once(sent)?.iter().all(|status| *status == 202));
    assert_eq!(
        at_once([unsigned("/hooks/inbound/company/acne/erp")])?,
        [202]
    );
    assert!(receiver.reacted()?.is_empty());
    assert_eq!(receiver.stored()?, 0);

    let db = StateRead::open(&receiver.reacting)?.ok_or("no state database")?;
    let count = |condition: &str| -> Result<(i64, i64), Failure> {
        Ok(db.conn().query_row(
            &format!("SELECT count(*), sum(count) FROM webhook_refusals WHERE {condition}"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    };
    assert_eq!(count("address = 'company/acme/erp'")?, (1, 2));
    assert_eq!(count("address = 'company/acne/erp'")?, (1, 1));
    assert_eq!(count("address != ''")?, (200, 201));
    assert_eq!(count("address = ''")?, (1, 13));
    Ok(())
}

/// Escaped as JSON text, this body takes more than one message can carry.
#[test]
fn a_delivery_whose_event_no_message_can_carry_does_not_stay() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    declare(
        &receiver.reacting,
        "acme",
        "{erp: {verify: hmac-sha256, header: X-Hook-Signature, secret: '${HOOK}', name: saved}}",
    )?;
    let client = reqwest::Client::new();
    let escaped_sixfold = "\u{1}".repeat(200 * 1024);
    let carried = "a".repeat(1_000_000);
    for body in [&escaped_sixfold, &carried] {
        assert_eq!(at_once([receiver.delivery(&client, body)?])?, [202]);
    }
    let events = receiver.reacted()?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data["body"], carried.as_str());
    assert_eq!(receiver.stored()?, 0);
    Ok(())
}

#[test]
fn a_delivery_being_received_is_accepted_before_the_receiver_stops() -> Result<(), Failure> {
    let mut receiver = Receiver::start()?;
    let mut sender = receiver.connect()?;
    sender.open_delivery(&invoice(1))?;
    receiver.stop.send_replace(true);
    sender.send(invoice(1))?;
    assert_eq!(sender.answer()?.status, 202);
    receiver.ended()??;
    assert_eq!(receiver.stored()?, 1);
    Ok(())
}

#[test]
fn an_open_connection_does_not_keep_a_receiver_whose_ingress_moved() -> Result<(), Failure> {
    let mut receiver = Receiver::start()?;
    let mut sender = receiver.connect()?;
    sender.send(format!("PUT {SIGN_IN} HTTP/1.1\r\nHost: localhost\r\n\r\n"))?;
    assert_eq!(sender.answer()?.status, 405);

    let config = receiver.home.global_config();
    let here = machine_id(&receiver.home)?;
    let elsewhere = machine_id(&Home::at_user_home(receiver._dir.path().join("third")))?;
    let moved = std::fs::read_to_string(&config)?.replace(here.as_str(), elsewhere.as_str());
    fsx::write(&config, moved)?;

    assert!(matches!(receiver.ended()?, Err(WebhookError::Placement)));
    Ok(())
}

/// A request of its own, which any route but the one before it answers `405`.
const NEXT: &str = "PUT /hooks/inbound/sign-in/0123456789abcdef0123456789abcdef HTTP/1.1\r\nHost: localhost\r\n\r\n";

/// Sends `request` and the next request right behind it on one connection.
/// The first is answered `status`; the next gets its own answer or none there,
/// and its own on a new connection.
fn next_request_stands_alone(request: &str, status: u16) -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let mut sender = receiver.connect()?;
    sender.send(format!("{request}{NEXT}"))?;
    assert_eq!(sender.answer()?.status, status);
    if let Ok(next) = sender.answer() {
        assert_eq!(next.status, 405, "{}", next.head);
    }
    let mut sender = receiver.connect()?;
    sender.send(NEXT)?;
    assert_eq!(sender.answer()?.status, 405);
    assert_eq!(receiver.stored()?, 0);
    Ok(())
}

/// A POST to `path` with `body` of a declared length.
fn declared(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// A POST to `path` with `body` in one piece of no declared length.
fn chunked(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
        body.len()
    )
}

const NO_ADDRESS: &str = "/hooks/inbound/person/acme/erp";

/// More than one stored delivery takes.
fn oversized() -> String {
    "a".repeat(1024 * 1024)
}

#[test]
fn a_request_after_a_refused_one_of_declared_length_stands_alone() -> Result<(), Failure> {
    next_request_stands_alone(&declared(NO_ADDRESS, &"{}\r\n".repeat(20_000)), 404)
}

#[test]
fn a_request_after_a_refused_one_in_pieces_stands_alone() -> Result<(), Failure> {
    next_request_stands_alone(&chunked(NO_ADDRESS, &"{}\r\n".repeat(20_000)), 404)
}

#[test]
fn a_request_after_one_that_declares_too_much_stands_alone() -> Result<(), Failure> {
    next_request_stands_alone(&declared(SIGNED, &oversized()), 413)
}

#[test]
fn a_request_after_one_that_brings_too_much_stands_alone() -> Result<(), Failure> {
    next_request_stands_alone(&chunked(SIGNED, &oversized()), 413)
}

#[test]
fn a_connection_is_kept_after_a_delivery_read_to_its_end() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let mut sender = receiver.connect()?;
    for number in [1, 2] {
        sender.open_delivery(&invoice(number))?;
        sender.send(invoice(number))?;
        assert_eq!(sender.answer()?.status, 202);
    }
    Ok(())
}

#[test]
fn a_body_that_ends_early_is_answered() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let mut sender = receiver.connect()?;
    sender.open_delivery(&invoice(1))?;
    sender.send(&invoice(1)[..10])?;
    sender.0.get_ref().shutdown(std::net::Shutdown::Write)?;
    let answer = sender.answer()?;
    assert_eq!(
        (answer.status, answer.body.as_str()),
        (400, "invalid body\n")
    );
    Ok(())
}

#[test]
fn a_slow_sender_does_not_delay_another_request() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let mut slow = receiver.connect()?;
    slow.open_delivery(&invoice(1))?;
    let other = receiver.delivery(&reqwest::Client::new(), &invoice(2))?;
    assert_eq!(at_once([other])?, [202]);
    slow.send(invoice(1))?;
    assert_eq!(slow.answer()?.status, 202);
    Ok(())
}

#[test]
fn a_delivery_beyond_the_bound_waits_for_its_turn_and_the_probe_does_not() -> Result<(), Failure> {
    let receiver = Receiver::start()?;
    let mut held = (0..32)
        .map(|number| {
            let mut sender = receiver.connect()?;
            sender.open_delivery(&invoice(number))?;
            Ok(sender)
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    let mut waiting = receiver.connect()?;
    let body = invoice(32);
    waiting.send(format!(
        "POST {SIGNED} HTTP/1.1\r\nHost: localhost\r\nX-Hook-Signature: {}\r\nContent-Length: {}\r\n\r\n{body}",
        signature(&body)?,
        body.len()
    ))?;
    let mut probe = receiver.connect()?;
    probe.send("GET /_instrukt/receiver HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
    // What it proves depends on the process's environment; that it answers does not.
    assert!(matches!(probe.answer()?.status, 200 | 503));

    held[0].send(invoice(0))?;
    assert_eq!(held[0].answer()?.status, 202);
    assert_eq!(waiting.answer()?.status, 202);
    Ok(())
}

/// Every record of instrukt's and what its log admits of the libraries', as
/// the text of their fields.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<String>>);

impl Visit for &Logged {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if let Ok(mut text) = self.0.lock() {
            *text += &format!("{field}={value:?} ");
        }
    }
}

impl tracing::Subscriber for Logged {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("instrukt") || *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::Id {
        span.record(&mut &*self);
        tracing::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut &*self);
    }
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut &*self);
    }
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
}

#[test]
fn no_record_holds_what_a_request_carried() -> Result<(), Failure> {
    let logged = Logged::default();
    // The receiver works on several threads, so its records are taken from all.
    tracing::subscriber::set_global_default(logged.clone())?;
    let mut receiver = Receiver::start()?;
    let refused = "state=marker-state&code=marker-code&id_token=marker-token&id_token=again";
    for request in [
        format!(
            "GET {SIGN_IN}?state=marker-state&code=marker-code HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        format!("GET {SIGN_IN}?{refused} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        format!(
            "POST {SIGN_IN} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://ingress.example.test\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{refused}",
            refused.len()
        ),
        format!(
            "POST {HELPDESK_VERIFY_PREFIX}marker-link HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n"
        ),
        format!(
            "POST {SIGNED} HTTP/1.1\r\nHost: localhost\r\nX-Hook-Signature: marker-signature\r\nContent-Length: 11\r\n\r\nmarker-body"
        ),
        format!(
            "POST {SIGNED} HTTP/1.1\r\nHost: localhost\r\nAuthorization: marker-login\r\nTransfer-Encoding: chunked\r\n\r\nmarker-size\r\nmarker-body"
        ),
        "marker-line\r\nmarker-header\r\n\r\n".to_owned(),
    ] {
        let mut sender = receiver.connect()?;
        sender.send(request)?;
        sender.answer()?;
    }
    receiver.reacted()?;
    receiver.stop.send_replace(true);
    receiver.ended()??;
    let logged = logged.0.lock().map_err(|error| error.to_string())?;
    assert!(logged.contains("sign_in_return_post_refused"));
    assert!(logged.contains("webhooks_refused"));
    assert!(!logged.contains("marker-"), "{logged}");
    assert!(!logged.contains(&sha256_hex(b"marker-state")), "{logged}");
    Ok(())
}
