//! The local NATS server (`project/instrukt/spec/feature/runner/module-installation`,
//! Local NATS server): while a module needs messaging, its `nats` entry,
//! executable, settings, key, configuration and owned unit are converged and
//! its health checked, or an operator-supplied server is checked unchanged;
//! without that demand the owned unit is withdrawn.
use super::_demand::Demand;
use super::{_services, Disposition, InstallScope, Report, Request, ResourceKind};
use crate::install::Scheduler;
use crate::transport::NatsClient;
use instrukt_core::config::{self, Configuration, Layer, NATS_KEY, NatsDeclaration};
use serde_yaml_ng::{Mapping, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// How long installation waits for the server it started to answer.
const START_WAIT: Duration = Duration::from_secs(10);

/// The cap on the JetStream file store.
const MAX_FILE_STORE: &str = "1G";

/// The cap on the JetStream memory store.
const MAX_MEMORY_STORE: &str = "64M";

/// The `secrets.env` entry holding the key's seed.
const SEED_SECRET: &str = "INSTRUKT_NATS_SEED";

/// Converges the server while this run covers a demand for messaging
/// ([`Demand::messaging`]); with events, also this computer's event streams
/// and readers on both endpoints, before producers. Without that demand an
/// unfiltered run with the whole demand read withdraws it.
pub(super) fn converge(request: &Request<'_>, demand: &Demand, report: &mut Report) {
    let local_result = (|| -> anyhow::Result<()> {
        let global = Configuration::load_global(request.home)?;
        if !demand.messaging(request, &global)? {
            return match should_withdraw(request.scope, demand.complete) {
                true => withdraw(request, report),
                false => Ok(()),
            };
        }
        ensure(
            request,
            global.nats_declaration()?.unwrap_or_default(),
            report,
        )?;
        let events = !demand.events.is_empty()
            && matches!(request.scope, InstallScope::All | InstallScope::Events);
        let conversations = !demand.conversations.is_empty()
            && matches!(
                request.scope,
                InstallScope::All | InstallScope::Conversations
            );
        match (events || conversations, request.check) {
            (false, _) => Ok(()),
            (true, true) => readers(request, events, conversations, report),
            (true, false) => {
                crate::consumers::prepare_installation(request.home, events, conversations)
            }
        }
    })();
    if let Err(error) = local_result {
        report.finding(ResourceKind::Nats, error);
    }
    if matches!(request.scope, InstallScope::All | InstallScope::Events)
        && let Err(error) = converge_feedback(request, report)
    {
        report.finding(ResourceKind::Nats, error);
    }
}

/// Converges or inspects the dedicated cluster feedback stream and durable
/// consumer (`INSTRUKT_FEEDBACK` / `feedback-curator`) on the strict TLS-first
/// cluster endpoint whenever global `feedback.receiver` or `feedback.curation`
/// is enabled, without ever mutating on `--check` or resetting an existing
/// incompatible durable reader.
fn converge_feedback(request: &Request<'_>, report: &mut Report) -> anyhow::Result<()> {
    use config::{
        FeedbackAdmission, inspect_global_feedback_curation, inspect_global_feedback_receiver,
    };
    let receiver = inspect_global_feedback_receiver(request.home)?;
    let curation = inspect_global_feedback_curation(request.home)?;
    let mut cluster = None;
    for findings in [
        match &receiver {
            FeedbackAdmission::Withheld(f) => Some(f),
            _ => None,
        },
        match &curation {
            FeedbackAdmission::Withheld(f) => Some(f),
            _ => None,
        },
    ]
    .into_iter()
    .flatten()
    {
        for finding in findings {
            report.finding(
                ResourceKind::Nats,
                anyhow::anyhow!("{}: {}", finding.key, finding.message),
            );
        }
    }
    if let FeedbackAdmission::Admitted(cfg) = receiver {
        cluster = Some(cfg.cluster().clone());
    }
    if let FeedbackAdmission::Admitted(cfg) = curation {
        cluster = Some(cfg.cluster().clone());
    }
    let Some(cluster) = cluster else {
        return Ok(());
    };
    let client = crate::feedback::connect_feedback_cluster_sync(
        request.home,
        &cluster,
        crate::feedback::FEEDBACK_CLUSTER_TIMEOUT,
    )?;
    if request.check {
        match crate::feedback::inspect_feedback_stream(&client)? {
            crate::feedback::FeedbackStreamInspection::Ready => {}
            crate::feedback::FeedbackStreamInspection::MissingStream => {
                report.finding(
                    ResourceKind::Nats,
                    anyhow::anyhow!(
                        "feedback stream `{}` and reader `{}` are missing; run `instrukt install`",
                        crate::feedback::FEEDBACK_STREAM,
                        crate::feedback::FEEDBACK_CONSUMER
                    ),
                );
            }
            crate::feedback::FeedbackStreamInspection::MissingConsumer => {
                report.finding(
                    ResourceKind::Nats,
                    anyhow::anyhow!(
                        "feedback reader `{}` on `{}` is missing; run `instrukt install`",
                        crate::feedback::FEEDBACK_CONSUMER,
                        crate::feedback::FEEDBACK_STREAM
                    ),
                );
            }
            crate::feedback::FeedbackStreamInspection::Incompatible(reasons) => {
                report.finding(
                    ResourceKind::Nats,
                    anyhow::anyhow!(
                        "feedback stream/reader is incompatible ({})",
                        reasons.join("; ")
                    ),
                );
            }
        }
    } else {
        crate::feedback::converge_feedback_stream(&client)?;
    }
    Ok(())
}

/// Only unfiltered installs (`InstallScope::All`) withdraw local NATS:
/// `--module conversations` sets `InstallScope::Conversations` and must never
/// withdraw a local NATS server demanded by other capabilities (`events`,
/// `history`, or `todos`).
pub(super) fn should_withdraw(scope: InstallScope, complete: bool) -> bool {
    scope == InstallScope::All && complete
}

/// A home whose unit file is absent has no server to withdraw, and asks no
/// service manager.
fn withdraw(request: &Request<'_>, report: &mut Report) -> anyhow::Result<()> {
    let unit = _services::nats(request, Path::new(""), Path::new(""));
    if !unit.files.keys().any(|file| file.exists()) {
        return Ok(());
    }
    _services::withdraw_named(request, ResourceKind::Nats, true, report)
}

fn ensure(
    request: &Request<'_>,
    declared: NatsDeclaration,
    report: &mut Report,
) -> anyhow::Result<()> {
    if declared.local_url.is_some() && !declared.local_owned {
        if !request.check {
            write_settings(request, &declared)?;
        }
        let settings = Configuration::load_global(request.home)?.nats()?;
        NatsClient::connect_local(&settings)
            .and_then(|client| client.health())
            .map_err(|error| {
                anyhow::anyhow!(
                    "the operator-supplied local NATS server at {} does not answer this computer's key with JetStream on: {error}; start it, or remove `nats.local.url` to have installation place its own",
                    settings.local
                )
            })?;
        report.resource(
            ResourceKind::Nats,
            Disposition::ExternallySupplied,
            vec![],
            &[],
            "operator-owned local NATS server: configuration and service unchanged",
        );
        return Ok(());
    }
    anyhow::ensure!(
        request.scheduler != Scheduler::Crontab,
        "the local NATS server needs launchd or systemd user services; cron cannot keep a process running"
    );
    let server = super::_package::nats_server(request)?;
    let dir = request.home.state_dir().join("nats");
    if !request.check {
        write_settings(request, &declared)?;
        instrukt_core::fsx::create_dir_all(&dir)?;
        instrukt_core::fsx::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let settings = Configuration::load_global(request.home)?.nats()?;
    let port = config::nats_loopback_port(&settings.local)
        .ok_or_else(|| anyhow::anyhow!("`nats.local.url` must be nats://127.0.0.1:<port>"))?;
    let public = nkeys::KeyPair::from_seed(&settings.seed)?.public_key();
    let conf = dir.join("nats.conf");
    // One name per home, so another server answering at this address is
    // told apart from the one installation placed.
    let name = match crate::install::home_suffix(request.home) {
        Some(suffix) => format!("instrukt-{suffix}"),
        None => "instrukt".into(),
    };
    let mut definition = _services::nats(request, &server, &conf);
    definition
        .kept
        .insert(conf, render(port, &dir.join("js"), &public, &name));
    _services::reconcile(request, &definition, true, true, &[], report)?;
    // A server just started or restarted is given until START_WAIT to
    // answer; inspection asks once. One that answers under another name holds
    // the port, and waiting does not change that.
    let started = std::time::Instant::now();
    loop {
        let answered = NatsClient::connect_local(&settings)
            .and_then(|client| client.health().map(|()| client.server_name()));
        match answered {
            Ok(answering) if answering == name => return Ok(()),
            Err(_) if !request.check && started.elapsed() < START_WAIT => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(answering) => anyhow::bail!(
                "another NATS server answers at {}, named `{answering}` rather than this home's `{name}`; stop the server holding that port, or remove `nats.local.url` to have installation choose another, then run `instrukt install`",
                settings.local
            ),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Reports each of this computer's readers that is missing or cannot be
/// read on its endpoint.
fn readers(
    request: &Request<'_>,
    events: bool,
    conversations: bool,
    report: &mut Report,
) -> anyhow::Result<()> {
    let config = Configuration::load_global(request.home)?;
    let (_, findings) = crate::consumers::inspect(request.home, &config, events, conversations)?;
    for finding in findings {
        report.finding(ResourceKind::Nats, anyhow::anyhow!(finding));
    }
    Ok(())
}

/// Writes the settings installation has not written yet, once: the local
/// server's address on a free loopback port, marked as its own, and the
/// key's seed reference. A
/// missing seed behind the default reference is generated; an existing one
/// is reused.
fn write_settings(request: &Request<'_>, declared: &NatsDeclaration) -> anyhow::Result<()> {
    let default_seed = format!("${{{SEED_SECRET}}}");
    if declared
        .seed
        .as_ref()
        .is_none_or(|seed| *seed == default_seed)
        && config::resolve_secret(request.home, &default_seed).is_err()
    {
        config::set_secret(
            request.home,
            SEED_SECRET,
            &nkeys::KeyPair::new_user().seed()?,
        )?;
    }
    let mut missing = Mapping::new();
    if declared.local_url.is_none() {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let url = format!("{}{port}", config::NATS_LOOPBACK_PREFIX);
        let mut local = Mapping::new();
        local.insert("url".into(), url.into());
        local.insert("owned".into(), true.into());
        missing.insert("local".into(), Value::Mapping(local));
    }
    if declared.seed.is_none() {
        missing.insert("seed".into(), default_seed.into());
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut patch = Mapping::new();
    patch.insert(NATS_KEY.into(), Value::Mapping(missing));
    config::patch(
        request.home,
        &Layer::Global,
        &config::revision(request.home, &Layer::Global)?,
        &Value::Mapping(patch),
    )?;
    Ok(())
}

/// The server's configuration: its name, the client listener on the
/// loopback address only, JetStream on with a capped store, and access for
/// the one public key.
fn render(port: u16, store: &Path, public: &str, name: &str) -> String {
    let store = store
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "server_name: \"{name}\"\nlisten: \"127.0.0.1:{port}\"\njetstream {{\n  store_dir: \"{store}\"\n  max_file_store: {MAX_FILE_STORE}\n  max_memory_store: {MAX_MEMORY_STORE}\n}}\nauthorization {{\n  users: [\n    {{ nkey: \"{public}\" }}\n  ]\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::{InstallScope, should_withdraw};

    #[test]
    fn conversations_filter_with_no_connectors_never_withdraws_local_nats() {
        assert!(!should_withdraw(InstallScope::Conversations, true));
        assert!(!should_withdraw(InstallScope::Events, true));
        assert!(!should_withdraw(InstallScope::All, false));
        assert!(should_withdraw(InstallScope::All, true));
    }
}
