//! The local NATS server (`project/instrukt/spec/feature/runner/module-installation`,
//! Local NATS server): while the global layer declares `nats`, its
//! executable, settings, key, configuration and owned unit are converged and
//! its health checked; without the declaration its unit is withdrawn.
use super::{_services, Report, Request, ResourceKind};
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

pub(super) fn converge(request: &Request<'_>, report: &mut Report) {
    let result = Configuration::load_global(request.home)
        .and_then(|global| global.nats_declaration())
        .map_err(anyhow::Error::from)
        .and_then(|declared| match declared {
            Some(declared) => ensure(request, declared, report),
            None => withdraw(request, report),
        });
    if let Err(error) = result {
        report.finding(ResourceKind::Nats, error);
    }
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
    anyhow::ensure!(
        request.scheduler != Scheduler::Crontab,
        "the local NATS server needs launchd or systemd user services; cron cannot keep a process running"
    );
    let server = super::_package::nats_server(request)?;
    if !request.check {
        write_settings(request, &declared)?;
    }
    let settings = Configuration::load_global(request.home)?.nats()?;
    let port = config::nats_loopback_port(&settings.url)
        .ok_or_else(|| anyhow::anyhow!("`nats.url` must be nats://127.0.0.1:<port>"))?;
    let public = nkeys::KeyPair::from_seed(&settings.seed)?.public_key();
    let dir = request.home.state_dir().join("nats");
    let conf = dir.join("nats.conf");
    if !request.check {
        instrukt_core::fsx::create_dir_all(&dir)?;
        instrukt_core::fsx::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let mut definition = _services::nats(request, &server, &conf);
    definition.kept.insert(
        conf,
        render(port, &settings.domain, &dir.join("js"), &public),
    );
    _services::reconcile(request, &definition, true, true, &[], report)?;
    // A server just started or restarted is given until START_WAIT to
    // answer; inspection asks once.
    let started = std::time::Instant::now();
    loop {
        let answered = instrukt_outside::runtime::block_on(async {
            NatsClient::connect(&settings).await?.health().await
        })?;
        match answered {
            Ok(()) => return Ok(()),
            Err(_) if !request.check && started.elapsed() < START_WAIT => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Writes the settings installation has not written yet, once: a free
/// loopback port, the key's seed reference and this computer's domain. A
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
    if declared.url.is_none() {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let url = format!("{}{port}", config::NATS_LOOPBACK_PREFIX);
        missing.insert("url".into(), url.into());
    }
    if declared.seed.is_none() {
        missing.insert("seed".into(), default_seed.into());
    }
    if declared.domain.is_none() {
        let machine = instrukt_core::machine::machine_id(request.home)?;
        missing.insert("domain".into(), machine.as_str().into());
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

/// The server's configuration: the client listener on the loopback address
/// only, JetStream on in one local domain with a capped store, and access
/// for the one public key.
fn render(port: u16, domain: &str, store: &Path, public: &str) -> String {
    let store = store
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "listen: \"127.0.0.1:{port}\"\njetstream {{\n  store_dir: \"{store}\"\n  domain: \"{domain}\"\n  max_file_store: {MAX_FILE_STORE}\n  max_memory_store: {MAX_MEMORY_STORE}\n}}\nauthorization {{\n  users: [\n    {{ nkey: \"{public}\" }}\n  ]\n}}\n"
    )
}
