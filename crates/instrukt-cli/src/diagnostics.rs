//! Diagnostic resource initialization and panic reporting.

use std::io::Write as _;
use std::sync::OnceLock;

const ROOT_TARGET: &str = "instrukt";

/// The log source of this run, once tracing writes to it: the panic hook
/// names its file.
enum LogDestination {
    File(&'static str),
    Stderr,
}

static LOG_DESTINATION: OnceLock<LogDestination> = OnceLock::new();

/// Install redacted panic reporting for the active diagnostic destination.
pub(crate) fn install_panic_hook() {
    install_hook(false);
}

/// Use stderr-only panic reporting before any file logger exists.
pub(crate) fn file_free() {
    install_hook(true);
}

fn install_hook(file_free: bool) {
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map_or_else(String::new, |location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        });
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("a panic without a message");
        if file_free || matches!(LOG_DESTINATION.get(), Some(LogDestination::Stderr)) {
            let _ = writeln!(std::io::stderr(), "instrukt stopped unexpectedly");
            return;
        }
        tracing::error!(target: ROOT_TARGET, event = "panic", %location, message);
        let log = LOG_DESTINATION
            .get()
            .and_then(|destination| match destination {
                LogDestination::File(source) => {
                    instrukt_ai_logging::resolve_log_file("instrukt", Some(source)).ok()
                }
                LogDestination::Stderr => None,
            })
            .or_else(|| instrukt_ai_logging::resolve_log_dir("instrukt").ok())
            .map_or_else(
                || "instrukt's log".to_owned(),
                |path| path.display().to_string(),
            );
        // A hook that panics aborts the process: a write that fails is left.
        let _ = writeln!(
            std::io::stderr(),
            "instrukt stopped unexpectedly; the details are in {log}"
        );
    }));
}

/// Initialize diagnostics for the command source selected by the composition root.
pub(crate) fn init(source: &'static str, suppress_third_party: bool) -> anyhow::Result<()> {
    // The logger creates its directory and file itself: under a fence, both
    // are admitted where the library names them, before it does.
    if instrukt_core::fsx::fence_active() {
        instrukt_core::fsx::admit(&instrukt_ai_logging::resolve_log_dir("instrukt")?)?;
        instrukt_core::fsx::admit(&instrukt_ai_logging::resolve_log_file(
            "instrukt",
            Some(source),
        )?)?;
    }
    const APP_TARGETS: &[&str] = &[
        "instrukt",
        "instrukt_cli",
        "instrukt_core",
        "instrukt_blueprint",
        "instrukt_runner",
        "instrukt_runtime",
        "instrukt_runtime_t3",
        "instrukt_todos",
        "instrukt_company",
        "instrukt_connector",
        "instrukt_connector_slack",
        "instrukt_outside",
        "instrukt_screening",
    ];
    let builder = || {
        APP_TARGETS.iter().fold(
            instrukt_ai_logging::Builder::new("instrukt").source(source),
            |builder, prefix| builder.app_prefix(*prefix),
        )
    };
    let mut file = builder();
    if suppress_third_party {
        // Third-party HTTP, MCP, and S3 SDK loggers can emit raw payloads or
        // unexpected pre-initialization messages at WARN/ERROR before instrukt
        // scrubs credentials: suppress all third-party targets for `mcp` and
        // `backup`.
        file = file.env_lookup(|name| match name {
            "INSTRUKT_THIRD_PARTY_LOG_LEVEL" => Some("CRITICAL".into()),
            "INSTRUKT_THIRD_PARTY_LOGGERS" => None,
            other => std::env::var_os(other),
        });
    }
    let destination = match file.init() {
        Ok(_) => LogDestination::File(source),
        Err(error) => {
            let mut fallback = builder();
            if suppress_third_party {
                fallback = fallback.env_lookup(|name| match name {
                    "INSTRUKT_THIRD_PARTY_LOG_LEVEL" => Some("CRITICAL".into()),
                    "INSTRUKT_THIRD_PARTY_LOGGERS" => None,
                    _ => None,
                });
            } else {
                fallback = fallback.env_lookup(|_| None);
            }
            if fallback.init_writer(std::io::stderr()).is_ok() {
                tracing::warn!(target: ROOT_TARGET, event = "file_logging_unavailable", %error, "logging to stderr");
            } else {
                let _ = writeln!(
                    std::io::stderr(),
                    "instrukt: cannot initialise diagnostic logging"
                );
            }
            LogDestination::Stderr
        }
    };
    let _ = LOG_DESTINATION.set(destination);
    install_panic_hook();
    Ok(())
}
