//! `project/instrukt/spec/feature/runner/computer-fleet-compatibility`:
//! computers on skewed versions sharing one cluster NATS endpoint.
//!
//! Computer A is the binary under test: its `instrukt tick` keeps its entry
//! on the fleet membership record and answers its queue, and its `instrukt
//! eval report` asks the others. Every other peer is played at the network
//! line through the public NATS client: its entry put on the record, the
//! request A sends it read from the fleet stream, and its reply sent to the
//! request's reply place. The test provisions nothing itself; A's tick
//! provisions the stream and bucket with the production configuration.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use instrukt_runner::computer_fleet::{CAPABILITY_REFUSED, PROTOCOL_REFUSED};
use instrukt_runner::transport::NatsClient;
use serde_json::{Value, json};

use crate::common::{self, TestEnv, nats::NatsServer};
use crate::fixtures::history as fleet;
use crate::fixtures::work::{Project, redact};

const A: &str = "aaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccc";
const D: &str = "dddddddddddddddd";
const E: &str = "eeeeeeeeeeeeeeee";
const NOW: &str = "2030-01-15T09:00:00Z";
/// When the peers were last seen: a minute before [`NOW`], as running ones are.
const SEEN: &str = "2030-01-15T08:59:00Z";
const MEMBERS: &str = "instrukt_fleet_members";
const STREAM: &str = "INSTRUKT_FLEET";
const RETIRED: &str = "fleet.membership.metadata";

/// Computer `id` on `cluster`, with a project of its own. Its history is
/// off: these scenarios read fleet membership and queries, and a wake-up
/// would otherwise also arrange history maintenance writing the home.
fn computer(cluster: &NatsServer, id: &str) -> anyhow::Result<Project> {
    let project = Project::new();
    fleet::join_cluster(&project.env, cluster, id);
    let path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path)?)?;
    if let serde_yaml_ng::Value::Mapping(modules) = global
        .entry("modules".into())
        .or_insert_with(|| serde_yaml_ng::Value::Mapping(Default::default()))
    {
        modules.insert("history".into(), false.into());
    }
    std::fs::write(path, serde_yaml_ng::to_string(&global)?)?;
    Ok(project)
}

/// `instrukt <args>` on `env`: its exit status, then stdout and stderr with
/// this build's version named `[VERSION]`.
fn run(env: &TestEnv, args: &[&str]) -> anyhow::Result<(Option<i32>, String, String)> {
    let output = env.instrukt(env.home()).args(args).output()?;
    let text = |bytes: Vec<u8>| -> anyhow::Result<String> {
        Ok(String::from_utf8(bytes)?.replace(env!("CARGO_PKG_VERSION"), "[VERSION]"))
    };
    Ok((
        output.status.code(),
        text(output.stdout)?,
        text(output.stderr)?,
    ))
}

/// An entry advertising `version` on `protocol` with `capabilities`, beside
/// fields this build does not know.
fn advertised(version: &str, protocol: u32, capabilities: &[&str]) -> Value {
    json!({"last_seen": SEEN, "version": version, "channel": "edge",
        "protocol_version": protocol, "capabilities": capabilities, "region": {"rack": 4}})
}

/// Puts `value` as `key`'s entry on the record.
fn put(client: &NatsClient, key: &str, value: &Value) -> anyhow::Result<()> {
    Ok(client.put(MEMBERS, key, serde_json::to_vec(value)?)?)
}

/// The request A sent `computer`, once it waits on that computer's queue.
fn request_for(client: &NatsClient, computer: &str) -> anyhow::Result<Value> {
    let subject = format!("instrukt.fleet.eval.req.{computer}");
    common::wait_until(
        "a request on the peer's queue",
        Duration::from_secs(60),
        || {
            client
                .last_message(STREAM, &subject)
                .is_ok_and(|message| message.is_some())
        },
    );
    let message = client
        .last_message(STREAM, &subject)?
        .context("the request left the queue")?;
    Ok(serde_json::from_slice(&message.payload)?)
}

/// Sends `body` to `request`'s reply place.
fn reply(client: &NatsClient, request: &Value, body: &Value) -> anyhow::Result<()> {
    let place = request["reply"].as_str().context("no reply place")?;
    Ok(client.send(place, serde_json::to_vec(body)?)?)
}

/// `instrukt eval report` on `a` naming `computers`, started; the HTML goes
/// to `html`.
fn report(a: &Project, computers: &[&str], html: &Path) -> anyhow::Result<std::process::Child> {
    let mut command = a.env.instrukt_process(a.repo.path());
    command.args(["eval", "report", "--out"]).arg(html);
    for computer in computers {
        command.args(["--computer", computer]);
    }
    Ok(command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?)
}

/// What a finished report printed, its temporary paths named `[TMP]`.
fn printed(a: &Project, child: std::process::Child) -> anyhow::Result<String> {
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(anyhow!("{}", String::from_utf8_lossy(&output.stderr)));
    }
    Ok(without_tmp(a, &String::from_utf8(output.stdout)?))
}

fn without_tmp(a: &Project, text: &str) -> String {
    let base = a
        .env
        .home()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let resolved = base.canonicalize().unwrap_or_else(|_| base.clone());
    text.replace(&resolved.display().to_string(), "[TMP]")
        .replace(&base.display().to_string(), "[TMP]")
}

/// The seed `env`'s home keeps for its NATS key, made now when it has none,
/// and the key's public half.
fn public_key(env: &TestEnv, any_server: &NatsServer) -> anyhow::Result<String> {
    any_server.declaration(env, None);
    let home = instrukt_core::home::Home::at_user_home(env.home().into());
    let seed = instrukt_core::config::resolve_secret(&home, "${INSTRUKT_NATS_SEED}")?;
    Ok(nkeys::KeyPair::from_seed(&seed)?.public_key())
}

/// A JetStream server on a free port admitting `writer` with every
/// permission and `reader` only to read the membership record: its bucket's
/// information, an ephemeral consumer listing its keys, direct gets of its
/// values and that consumer's flow control, as async-nats sends them.
fn read_only_server(store: &Path, writer: &str, reader: &str) -> anyhow::Result<NatsServer> {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port();
    let config = store.join("server.conf");
    let kv = "KV_instrukt_fleet_members";
    std::fs::write(
        &config,
        format!(
            "listen: 127.0.0.1:{port}\njetstream: {{store_dir: '{}'}}\n\
             authorization: {{users: [\n  {{nkey: {writer}}},\n  {{nkey: {reader}, permissions: {{\n\
             publish: {{allow: ['$JS.API.STREAM.INFO.{kv}', '$JS.API.CONSUMER.CREATE.{kv}',\n\
             '$JS.API.DIRECT.GET.{kv}.>', '$JS.FC.{kv}.>']}},\n\
             subscribe: {{allow: ['_INBOX.>']}}}}}}\n]}}\n",
            store.join("js").display()
        ),
    )?;
    Ok(NatsServer::from_config(&config, port))
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC1
#[test]
fn membership_reads_every_skewed_member_without_losing_compatibility_metadata() {
    let cluster = NatsServer::new();
    let mut a = computer(&cluster, A).unwrap();
    a.env.set_env("INSTRUKT_NOW", NOW);
    let client = fleet::cluster_client(&a.env);

    // Before any member wrote, the record reads as empty and the read
    // creates nothing.
    let (status, empty, _) = run(&a.env, &["fleet", "members", "--json"]).unwrap();
    assert_eq!(status, Some(0));
    assert_eq!(
        serde_json::from_str::<Value>(&empty).unwrap(),
        json!({"members": [], "unidentified": 0})
    );
    assert!(
        client
            .stream_info(&format!("KV_{MEMBERS}"))
            .unwrap()
            .is_none()
    );

    a.tick();
    put(&client, B, &json!({"last_seen": SEEN})).unwrap();
    put(
        &client,
        C,
        &advertised("9.0.0-edge.1", 1, &[RETIRED, "fleet.later:x"]),
    )
    .unwrap();
    put(&client, "not-a-computer", &json!({"last_seen": SEEN})).unwrap();
    client.put(MEMBERS, D, b"{".to_vec()).unwrap();
    let before = common::Snapshot::over(Vec::new(), vec![a.env.instrukt_home()]);
    let (text_status, text, _) = run(&a.env, &["fleet", "members"]).unwrap();
    let (json_status, json, _) = run(&a.env, &["fleet", "members", "--json"]).unwrap();
    assert_eq!((text_status, json_status), (Some(0), Some(0)));
    let changed = before.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "{changed:?}");
    insta::assert_snapshot!("fleet-members-text", text);
    insta::assert_snapshot!("fleet-members-json", json);

    // A key that may read the record but not provision it still reads it.
    let store = tempfile::tempdir().unwrap();
    let (writer, reader) = (computer(&cluster, A).unwrap(), TestEnv::new());
    fleet::computer(&reader, B);
    let guarded = read_only_server(
        store.path(),
        &public_key(&writer.env, &cluster).unwrap(),
        &public_key(&reader, &cluster).unwrap(),
    )
    .unwrap();
    let global = writer.env.instrukt_home().join("instrukt.yaml");
    let layer = std::fs::read_to_string(&global).unwrap();
    let kept = layer.split("nats:").next().unwrap_or_default();
    std::fs::write(
        &global,
        format!("{kept}{}", guarded.declaration(&writer.env, None)),
    )
    .unwrap();
    fleet::configure_cluster(&reader, &guarded);
    writer.tick();
    let (status, listed, stderr) = run(&reader, &["fleet", "members", "--json"]).unwrap();
    assert_eq!(status, Some(0), "{stderr}");
    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed["members"][0]["computer"], A);
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC2
#[test]
fn fleet_queries_complete_across_skewed_versions_within_a_series() {
    let cluster = NatsServer::new();
    let a = computer(&cluster, A).unwrap();
    let client = fleet::cluster_client(&a.env);
    a.tick();

    // An older requester's flat request, without `since` and with a field
    // A does not know, is answered.
    let place = "instrukt.fleet.eval.reply.0123456789abcdef0123456789abcdef";
    let mut replies = client.subscribe(place).unwrap();
    let expires = jiff::Timestamp::now().as_second() + 120;
    let request = json!({"reply": place, "expires": expires, "format": 1, "later": "x"});
    client
        .publish(
            &format!("instrukt.fleet.eval.req.{A}"),
            async_nats::HeaderMap::new(),
            serde_json::to_vec(&request).unwrap(),
        )
        .unwrap();
    a.tick();
    let answer = client
        .receive(&mut replies, Duration::from_secs(30))
        .unwrap()
        .expect("A answered");
    let answer: Value = serde_json::from_slice(&answer.payload).unwrap();
    assert_eq!(answer["format"], 1);

    // A newer peer advertising an unfamiliar capability is asked in the
    // flat form, and its answer's unfamiliar field is passed over.
    put(
        &client,
        B,
        &advertised("9.0.0-edge.1", 1, &[RETIRED, "fleet.later:x"]),
    )
    .unwrap();
    let html = a.env.path("elsewhere/report.html");
    let asking = report(&a, &[B], &html).unwrap();
    let request = request_for(&client, B).unwrap();
    assert!(request.get("instrukt_fleet_envelope").is_none());
    assert!(request["reply"].is_string());
    let newer = json!({"format": 1, "limitations": [], "projects": [], "later": {"x": 1}});
    reply(&client, &request, &newer).unwrap();
    insta::assert_snapshot!("skewed-series-printed", printed(&a, asking).unwrap());
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC3
#[test]
fn removal_is_gated_on_every_live_members_advertised_capabilities() {
    let mut cluster = NatsServer::new();
    let a = computer(&cluster, A).unwrap();
    let client = fleet::cluster_client(&a.env);
    let mut assessments = String::new();
    let mut check = |state: &str| {
        let (status, json, stderr) =
            run(&a.env, &["fleet", "check-removal", RETIRED, "--json"]).unwrap();
        assert_eq!(stderr, "");
        assessments.push_str(&format!("{state}: exit {status:?}\n{json}\n"));
    };
    check("no member wrote yet");
    a.tick();
    put(&client, B, &advertised("0.0.9", 1, &[RETIRED])).unwrap();
    check("every member advertises it");
    put(&client, D, &json!({"last_seen": SEEN})).unwrap();
    check("a member advertises nothing");
    put(
        &client,
        D,
        &advertised("999.0.0", 1, &["fleet.query.negotiation"]),
    )
    .unwrap();
    check("a member on a higher version lacks it");
    put(&client, D, &advertised("0.0.9", 1, &[RETIRED])).unwrap();
    put(&client, "not-a-computer", &json!({"last_seen": SEEN})).unwrap();
    check("an entry names no computer");
    client.put(MEMBERS, E, b"{".to_vec()).unwrap();
    check("an entry is unreadable");
    cluster.stop();
    check("the store cannot be reached");
    insta::assert_snapshot!("check-removal-assessments", assessments);

    let (status, _, _) = run(&a.env, &["fleet", "check-removal", "not a capability"]).unwrap();
    assert_eq!(status, Some(2));
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC4
#[test]
fn incompatible_peers_are_refused_naming_the_outdated_side() {
    let cluster = NatsServer::new();
    let mut a = computer(&cluster, A).unwrap();
    a.env.set_env("INSTRUKT_NOW", NOW);
    let client = fleet::cluster_client(&a.env);
    a.tick();

    // As requester: B advertises a newer protocol and is never asked; C
    // refuses from a newer protocol; D's refusal cannot be read; E is
    // compatible and fails for a reason of its own.
    put(&client, B, &advertised("9.0.0", 2, &[RETIRED])).unwrap();
    for peer in [C, D, E] {
        put(&client, peer, &advertised("0.1.0-edge.2", 1, &[RETIRED])).unwrap();
    }
    let html = a.env.path("elsewhere/report.html");
    let started = Instant::now();
    let asking = report(&a, &[B, C, D, E], &html).unwrap();
    let newer = json!({"instrukt_fleet_refusal": {"version": 1, "kind": "protocol_incompatible",
        "responder_protocol_version": 2, "requested_protocol_version": 1,
        "missing_capabilities": [], "diagnostic": PROTOCOL_REFUSED}});
    reply(&client, &request_for(&client, C).unwrap(), &newer).unwrap();
    let malformed = json!({"instrukt_fleet_refusal": {"kind": "protocol_incompatible"}});
    reply(&client, &request_for(&client, D).unwrap(), &malformed).unwrap();
    let failing = json!({"format": 1, "projects": [],
        "limitations": ["its work record could not be read"]});
    reply(&client, &request_for(&client, E).unwrap(), &failing).unwrap();
    let printed = printed(&a, asking).unwrap();
    assert!(started.elapsed() < Duration::from_secs(60));
    assert!(
        client
            .last_message(STREAM, &format!("instrukt.fleet.eval.req.{B}"))
            .unwrap()
            .is_none()
    );
    let page = redact(&without_tmp(&a, &std::fs::read_to_string(&html).unwrap()));
    insta::assert_snapshot!("incompatible-printed", printed);
    insta::assert_snapshot!("incompatible-report", page);

    // As responder: a newer requester's requests on protocol 2, and
    // requiring a capability A lacks, are refused at once; one naming a
    // place not of the kind's form gets nothing.
    let mut replies = client.subscribe("instrukt.fleet.eval.reply.*").unwrap();
    let expires = jiff::Timestamp::now().as_second() + 120;
    let place = |n: u8| format!("instrukt.fleet.eval.reply.{}", format!("{n:x}").repeat(32));
    for (reply, protocol, required) in [
        ("instrukt.fleet.eval.reply.forged".to_owned(), 2, vec![]),
        (place(1), 2, vec![]),
        (place(2), 1, vec!["fleet.later.lock"]),
    ] {
        let request = json!({"instrukt_fleet_envelope": {"reply": reply, "expires": expires,
            "protocol_version": protocol, "required_capabilities": required,
            "payload": {"format": 1}}});
        client
            .publish(
                &format!("instrukt.fleet.eval.req.{A}"),
                async_nats::HeaderMap::new(),
                serde_json::to_vec(&request).unwrap(),
            )
            .unwrap();
    }
    a.tick();
    let mut refusal = || {
        let message = client
            .receive(&mut replies, Duration::from_secs(30))
            .unwrap()
            .expect("a refusal");
        let body: Value = serde_json::from_slice(&message.payload).unwrap();
        (
            message.subject.to_string(),
            body["instrukt_fleet_refusal"].clone(),
        )
    };
    // A's sends arrive in the order it handled the requests, so nothing
    // came to the forged place ahead of these.
    let (to, protocol) = refusal();
    assert_eq!(to, place(1));
    assert_eq!(protocol["kind"], "protocol_incompatible");
    assert_eq!(
        (
            &protocol["responder_protocol_version"],
            &protocol["requested_protocol_version"]
        ),
        (&json!(1), &json!(2))
    );
    assert_eq!(protocol["diagnostic"], PROTOCOL_REFUSED);
    let (to, missing) = refusal();
    assert_eq!(to, place(2));
    assert_eq!(missing["kind"], "missing_capability");
    assert_eq!(missing["missing_capabilities"], json!(["fleet.later.lock"]));
    assert_eq!(missing["diagnostic"], CAPABILITY_REFUSED);
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC5
#[test]
fn fleet_reads_on_a_home_an_earlier_release_left_behind_direct_to_instrukt_install() {
    use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
    let cluster = NatsServer::new();
    let a = computer(&cluster, A).unwrap();
    // The machine configuration, with its cluster endpoint, as an earlier
    // release left it.
    let global = a.env.instrukt_home().join("instrukt.yaml");
    let current = std::fs::read_to_string(&global).unwrap();
    let older = current.replacen(
        &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
        &format!("schema_version: {}\n", GLOBAL_SCHEMA_VERSION - 1),
        1,
    );
    assert_ne!(older, current);
    std::fs::write(&global, older).unwrap();
    let files = || {
        let mut files = std::collections::BTreeMap::new();
        let mut pending = vec![a.env.instrukt_home()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    files.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        files
    };
    let before = files();

    let mut refusals = String::new();
    for args in [
        &["fleet", "check-removal", RETIRED][..],
        &["fleet", "check-removal", RETIRED, "--json"],
        &["fleet", "members"],
    ] {
        let (status, stdout, stderr) = run(&a.env, args).unwrap();
        refusals.push_str(&format!(
            "{}: exit {status:?}\nstdout: {stdout:?}\n{}\n",
            args.join(" "),
            stderr
                .replace(global.to_str().unwrap(), "[GLOBAL]")
                .replace(
                    &format!("schema_version {}", GLOBAL_SCHEMA_VERSION - 1),
                    "schema_version [OLDER]"
                )
                .replace(
                    &format!("current {GLOBAL_SCHEMA_VERSION}"),
                    "current [CURRENT]"
                )
        ));
    }
    insta::assert_snapshot!(refusals, @r#"
    fleet check-removal fleet.membership.metadata: exit Some(1)
    stdout: ""
    instrukt: [GLOBAL] has schema_version [OLDER], older than the current [CURRENT]; migrate it with `instrukt install`

    fleet check-removal fleet.membership.metadata --json: exit Some(1)
    stdout: ""
    instrukt: [GLOBAL] has schema_version [OLDER], older than the current [CURRENT]; migrate it with `instrukt install`

    fleet members: exit Some(1)
    stdout: ""
    instrukt: [GLOBAL] has schema_version [OLDER], older than the current [CURRENT]; migrate it with `instrukt install`
    "#);
    assert_eq!(files(), before);
}

// spec: project/instrukt/spec/feature/runner/computer-fleet-compatibility UC-CFC6
#[test]
fn fleet_membership_advertises_configured_release_channel_and_build_version() -> anyhow::Result<()>
{
    use instrukt_core::config::ReleaseChannel;

    let cluster = NatsServer::new();
    let mut a = computer(&cluster, A)?;
    a.env.set_env("INSTRUKT_NOW", NOW);
    a.tick();

    let read_entry = || -> anyhow::Result<Value> {
        let (code, stdout, stderr) = run(&a.env, &["fleet", "members", "--json"])?;
        anyhow::ensure!(code == Some(0), "fleet members failed: {stderr}");
        let parsed: Value = serde_json::from_str(&stdout)?;
        parsed["members"]
            .as_array()
            .and_then(|arr| arr.iter().find(|m| m["computer"] == A))
            .cloned()
            .context("computer A entry missing from fleet members")
    };

    // Omitted channel defaults to stable alongside compiled BUILD_VERSION.
    let initial = read_entry()?;
    assert_eq!(
        initial["compatibility"]["channel"].as_str(),
        Some(ReleaseChannel::Stable.as_str())
    );
    assert_eq!(
        initial["compatibility"]["version"].as_str(),
        Some("[VERSION]")
    );
    assert!(
        initial["compatibility"]["protocol_version"]
            .as_u64()
            .is_some()
    );
    assert!(initial["compatibility"]["capabilities"].is_array());

    // Switching global channel to edge updates live membership advertisement.
    let global_path = a.env.instrukt_home().join("instrukt.yaml");
    let mut global: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&global_path)?)?;
    global.insert("channel".into(), ReleaseChannel::Edge.as_str().into());
    std::fs::write(&global_path, serde_yaml_ng::to_string(&global)?)?;
    a.tick();
    let edge = read_entry()?;
    assert_eq!(
        edge["compatibility"]["channel"].as_str(),
        Some(ReleaseChannel::Edge.as_str())
    );
    assert_eq!(edge["compatibility"]["version"].as_str(), Some("[VERSION]"));

    // Switching back to stable updates live membership advertisement to stable.
    global.insert("channel".into(), ReleaseChannel::Stable.as_str().into());
    std::fs::write(&global_path, serde_yaml_ng::to_string(&global)?)?;
    a.tick();
    let stable = read_entry()?;
    assert_eq!(
        stable["compatibility"]["channel"].as_str(),
        Some(ReleaseChannel::Stable.as_str())
    );
    assert_eq!(
        stable["compatibility"]["version"].as_str(),
        Some("[VERSION]")
    );
    Ok(())
}
