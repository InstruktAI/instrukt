//! instrukt core: the always-on module — docs, configuration, publication,
//! repository, specs and living workspaces — plus the shared identifiers,
//! home layout, effects and the interfaces core declares for optional modules.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "unit tests build their scratch trees directly"
    )
)]

pub mod config;
pub mod cron;
pub mod digest;
pub mod docs;
pub mod event_type;
pub mod fsx;
pub mod git;
pub mod github;
pub mod home;
pub mod ids;
pub mod index;
pub mod interfaces;
pub mod machine;
pub mod modeline;
pub mod publication;
pub mod repository;
pub mod specs;
pub mod state_db;
pub mod todo_lists;
pub mod workspace;

pub mod subscription;

pub mod process;

pub mod capabilities;

/// What this binary was compiled as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildIdentity {
    /// Built with release identity by CI release automation
    /// (`INSTRUKT_RELEASE_BUILD=1`) or the installed runner's verified local
    /// build path (`INSTRUKT_RELEASE_BUILD=local`).
    Release,
    /// Every other build: local `cargo build`, `cargo test`, `cargo run` and
    /// local `cargo build --release` alike.
    Development,
}

/// This binary's build identity, fixed when it was compiled.
pub const BUILD: BuildIdentity = if cfg!(instrukt_release_build) {
    BuildIdentity::Release
} else {
    BuildIdentity::Development
};

/// This binary's compiled release version identity: workspace SemVer on stable
/// builds, `<version>+edge.<sha12>` when compiled with `INSTRUKT_EDGE_SHA`, or
/// `<version>+local.<sha40>` when compiled with `INSTRUKT_LOCAL_SHA`.
pub const BUILD_VERSION: &str = env!("INSTRUKT_BUILD_VERSION");

/// The 40-character lowercase hexadecimal source commit this binary was
/// compiled from, when provided at build time (`INSTRUKT_LOCAL_SHA`,
/// `INSTRUKT_EDGE_SHA`, or `INSTRUKT_SOURCE_SHA`).
pub const BUILD_SOURCE_COMMIT: Option<&str> = match option_env!("INSTRUKT_SOURCE_COMMIT") {
    Some(sha) if !sha.is_empty() => Some(sha),
    _ => None,
};

/// The installer command printed when stored state requires a newer release.
pub const INSTALLER_COMMAND: &str =
    "curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh";

/// Zero-sized error-chain marker returned by `std::error::Error::source()` on
/// schema/store version-refusal variants (`ConfigError::{NewerSchema,
/// OlderSchema, UnsupportedSchema}`, `StoreError::{Newer, Older, Behind}`,
/// `StateDbError::{Newer, Older, Behind}`).
///
/// Its `Display` output is empty so one-line CLI error formatting skips it
/// unchanged while `anyhow::Error::chain()` detects it through arbitrary
/// transparent and context wrappers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRefusal;

pub(crate) static VERSION_REFUSAL: VersionRefusal = VersionRefusal;

impl std::fmt::Display for VersionRefusal {
    fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl std::error::Error for VersionRefusal {}
