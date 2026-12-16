//! T3 Code runtime adapter implementation wired solely by `instrukt-cli`.
mod _factory;
mod _projection;
mod _t3;
mod _t3_activity;
mod _t3_attachments;
mod _t3_behavioral;
mod _t3_capacity;
mod _t3_conversations;
mod _t3_diagnostics;
mod _t3_fingerprint;
mod _t3_home;
mod _t3_options;
mod _t3_purge;
mod _t3_readiness;

use instrukt_core::config::{
    MediaTypeByteLimit, NativeCapabilities, RuntimeDeclaration, TurnFileLimits,
};

pub use _factory::T3Factory;
pub use _t3::T3;
pub use _t3_conversations::{
    normalize_legacy_history_message, reports_background_command, without_captured_context,
};

/// Static declaration for the compiled T3 runtime adapter, installed at CLI startup.
pub static T3_DECLARATION: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: true,
    worktree_create: true,
    worktree_attach: true,
    cold_text_source: true,
    link: false,
    notify: false,
    unattended_agent_selection: true,
    native_capabilities: NativeCapabilities {
        shared_delegation: true,
        worktree_attach: true,
        agent_selection: true,
    },
    turn_files: Some(TurnFileLimits {
        min_bytes: 1,
        max_bytes: 50 * 1024 * 1024,
        max_files: 100,
        max_name_units: 255,
        max_media_type_units: 100,
        media_type_totals: &[MediaTypeByteLimit {
            media_types: &["image/gif", "image/jpeg", "image/png", "image/webp"],
            max_bytes: 80 * 1024 * 1024,
        }],
    }),
    shipped_yaml: include_str!("../shipped/t3.yaml"),
    legacy_history_normalizer: Some(normalize_legacy_history_message),
};
