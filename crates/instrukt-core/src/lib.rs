//! instrukt core: the always-on module — docs, configuration, publication,
//! repository and specs — plus the shared identifiers, home layout, effects
//! and the interfaces core declares for optional modules.
//!
//! Dependencies point one way: core depends on nothing of instrukt.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "unit tests build their scratch trees directly"
    )
)]

pub mod config;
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

pub mod subscription;

pub mod process;

pub mod capabilities;

#[cfg(all(instrukt_release_build, debug_assertions))]
compile_error!("INSTRUKT_RELEASE_BUILD=1 cannot be enabled when debug_assertions are active");

/// What this binary was compiled as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildIdentity {
    /// Built by the release workflow, with `INSTRUKT_RELEASE_BUILD=1`.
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

/// The installer command printed when stored state requires a newer release.
pub const INSTALLER_COMMAND: &str =
    "curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh";
