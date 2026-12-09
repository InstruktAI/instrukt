//! Compiled runtime declarations, fail-closed selection, and caller context.
//! No executable configuration.
use std::collections::BTreeMap;
use std::sync::OnceLock;

use super::_error::ConfigError;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Env {
    vars: BTreeMap<String, String>,
    caller: Option<crate::interfaces::CallerIdentity>,
    caller_variables: Vec<String>,
}
impl Env {
    pub fn from_process() -> Self {
        Self {
            vars: std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
            ..Self::default()
        }
    }
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            ..Self::default()
        }
    }
    pub fn with_caller(mut self, lookup: &dyn crate::interfaces::CallerIdentityLookup) -> Self {
        self.caller = lookup.lookup_caller(&self);
        self.caller_variables = lookup
            .caller_variables()
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        self
    }
    pub(crate) fn caller_identity(
        &self,
        runtime: &str,
    ) -> Option<crate::interfaces::CallerIdentity> {
        self.caller
            .as_ref()
            .filter(|caller| caller.session.runtime.as_str() == runtime)
            .cloned()
    }
    pub(crate) fn without_caller(mut self) -> Self {
        for name in &self.caller_variables {
            self.vars.remove(name);
        }
        self.caller = None;
        self
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }
    /// What [`crate::fsx::FENCE_VARIABLE`] says: the locations it keeps this
    /// process from writing and where refusals are recorded; nothing when it
    /// is unset.
    pub fn write_fence(&self) -> crate::fsx::FenceSetting {
        self.get(crate::fsx::FENCE_VARIABLE)
            .map(crate::fsx::FenceSetting::parse)
            .unwrap_or_default()
    }
}

/// Pure static hook a runtime declaration supplies to normalize legacy
/// retained history message records during storage migration: returns `true`
/// to retain the normalized record, or `false` to drop it.
pub type LegacyHistoryNormalizer = fn(&mut serde_json::Value) -> bool;

/// Native agent operations are independent of unattended host-CLI support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeCapabilities {
    pub shared_delegation: bool,
    pub worktree_attach: bool,
    pub agent_selection: bool,
}

/// A vendor-neutral per-turn byte total covering one named set of media types
/// (matched ASCII case-insensitively). Runtimes supply their own data in their
/// declaration; `instrukt-core` holds no vendor media types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTypeByteLimit {
    pub media_types: &'static [&'static str],
    pub max_bytes: usize,
}

/// Declared limits for files handed over in memory with a runtime turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnFileLimits {
    pub min_bytes: usize,
    pub max_bytes: usize,
    pub max_files: usize,
    pub max_name_units: usize,
    pub max_media_type_units: usize,
    pub media_type_totals: &'static [MediaTypeByteLimit],
}

/// Closed reason a candidate file or batch exceeds a runtime's declared
/// [`TurnFileLimits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnFileLimitViolation {
    TooLarge,
    KindUnsupported,
    TurnLimitExceeded,
}

/// Stateful per-turn limit tracker shared by pre-fetch/post-fetch conversation
/// classification, runtime adapter pre-send validation, and contract fakes.
#[derive(Debug, Clone)]
pub struct TurnFileLimitTracker<'a> {
    limits: &'a TurnFileLimits,
    accepted_files: usize,
    group_bytes: Vec<usize>,
}

fn valid_trimmed_utf16(value: &str, max_units: usize) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && trimmed.encode_utf16().count() <= max_units
}

fn media_type_matches(group: &MediaTypeByteLimit, media_type: &str) -> bool {
    let trimmed = media_type.trim();
    group
        .media_types
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(trimmed))
}

impl TurnFileLimits {
    pub fn tracker(&self) -> TurnFileLimitTracker<'_> {
        TurnFileLimitTracker {
            limits: self,
            accepted_files: 0,
            group_bytes: vec![0; self.media_type_totals.len()],
        }
    }

    pub fn validate_batch<'a>(
        &self,
        files: impl IntoIterator<Item = (&'a str, &'a str, usize)>,
    ) -> Result<(), TurnFileLimitViolation> {
        let mut tracker = self.tracker();
        for (name, media_type, bytes) in files {
            tracker.check_and_accept(name, media_type, bytes)?;
        }
        Ok(())
    }
}

impl TurnFileLimitTracker<'_> {
    /// Checks whether a candidate file could still be delivered given the files
    /// already accepted in this turn, without advancing totals. Length checks
    /// count UTF-16 code units on trimmed values to match JS/Effect schema
    /// semantics for astral-plane characters.
    pub fn check_pre_fetch(
        &self,
        name: &str,
        media_type: &str,
        declared_size: Option<u64>,
    ) -> Result<(), TurnFileLimitViolation> {
        if self.accepted_files >= self.limits.max_files {
            return Err(TurnFileLimitViolation::TurnLimitExceeded);
        }
        if !valid_trimmed_utf16(name, self.limits.max_name_units)
            || !valid_trimmed_utf16(media_type, self.limits.max_media_type_units)
        {
            return Err(TurnFileLimitViolation::KindUnsupported);
        }
        if let Some(size) = declared_size {
            if size < self.limits.min_bytes as u64 {
                return Err(TurnFileLimitViolation::KindUnsupported);
            }
            if size > self.limits.max_bytes as u64 {
                return Err(TurnFileLimitViolation::TooLarge);
            }
            for (group, &used) in self.limits.media_type_totals.iter().zip(&self.group_bytes) {
                if media_type_matches(group, media_type)
                    && (used as u64).saturating_add(size) > group.max_bytes as u64
                {
                    return Err(TurnFileLimitViolation::TurnLimitExceeded);
                }
            }
        }
        Ok(())
    }

    /// Validates a fetched/in-memory file against declared limits and advances
    /// accepted file count and matching media-type group totals ONLY on `Ok(())`.
    pub fn check_and_accept(
        &mut self,
        name: &str,
        media_type: &str,
        bytes: usize,
    ) -> Result<(), TurnFileLimitViolation> {
        self.check_pre_fetch(name, media_type, Some(bytes as u64))?;
        self.accepted_files += 1;
        for (group, used) in self
            .limits
            .media_type_totals
            .iter()
            .zip(&mut self.group_bytes)
        {
            if media_type_matches(group, media_type) {
                *used = used.saturating_add(bytes);
            }
        }
        Ok(())
    }
}

/// Static capability and defaults metadata for one compiled runtime adapter,
/// installed once by the CLI composition root before configuration is read.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeDeclaration {
    pub name: &'static str,
    pub purges_threads: bool,
    pub worktree_create: bool,
    pub worktree_attach: bool,
    pub cold_text_source: bool,
    pub link: bool,
    pub notify: bool,
    pub unattended_agent_selection: bool,
    pub native_capabilities: NativeCapabilities,
    pub turn_files: Option<TurnFileLimits>,
    pub shipped_yaml: &'static str,
    pub legacy_history_normalizer: Option<LegacyHistoryNormalizer>,
}

impl RuntimeDeclaration {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn caller(&self, env: &Env) -> Option<crate::ids::SessionRef> {
        env.caller_identity(self.name).map(|caller| caller.session)
    }

    pub fn native_capabilities(&self) -> NativeCapabilities {
        self.native_capabilities
    }
}

impl PartialEq for RuntimeDeclaration {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for RuntimeDeclaration {}

static DECLARATIONS: OnceLock<&'static [&'static RuntimeDeclaration]> = OnceLock::new();

/// Install the compiled runtime declarations this binary supports. The first
/// installation holds for the life of the process; a later call changes nothing.
pub fn install_runtime_declarations(declarations: &'static [&'static RuntimeDeclaration]) {
    let _ = DECLARATIONS.set(declarations);
}

/// All installed compiled runtime declarations; empty before installation.
pub fn runtime_declarations() -> &'static [&'static RuntimeDeclaration] {
    DECLARATIONS.get().copied().unwrap_or(&[])
}

/// The installed declaration matching `name`, if registered.
pub fn runtime_declaration(name: &str) -> Option<&'static RuntimeDeclaration> {
    runtime_declarations()
        .iter()
        .copied()
        .find(|declaration| declaration.name == name)
}

/// Fail-closed runtime resolution: when `configured` names a runtime, it must
/// match a registered declaration; when unset, it selects the sole registered
/// declaration and fails closed if zero or multiple declarations are installed.
pub fn resolve_runtime(
    configured: Option<&str>,
) -> Result<&'static RuntimeDeclaration, ConfigError> {
    resolve_runtime_from(configured, runtime_declarations())
}

pub(crate) fn resolve_runtime_from(
    configured: Option<&str>,
    declarations: &[&'static RuntimeDeclaration],
) -> Result<&'static RuntimeDeclaration, ConfigError> {
    let available = || {
        declarations
            .iter()
            .map(|d| d.name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match configured {
        Some(name) => declarations
            .iter()
            .copied()
            .find(|declaration| declaration.name == name)
            .ok_or_else(|| {
                let message = if declarations.is_empty() {
                    format!(
                        "unknown compiled runtime adapter `{name}`; no compiled runtime adapters are registered"
                    )
                } else {
                    format!(
                        "unknown compiled runtime adapter `{name}`; available: {}",
                        available()
                    )
                };
                ConfigError::InvalidValue {
                    key: "runner.runtime".into(),
                    message,
                }
            }),
        None => match declarations {
            [only] => Ok(*only),
            [] => Err(ConfigError::InvalidValue {
                key: "runner.runtime".into(),
                message: "no compiled runtime adapters are registered".into(),
            }),
            _ => Err(ConfigError::InvalidValue {
                key: "runner.runtime".into(),
                message: format!(
                    "multiple compiled runtime adapters are registered ({}); set runner.runtime explicitly",
                    available()
                ),
            }),
        },
    }
}

/// Optional runtime capabilities declared by a workflow, never inferred from prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowCapability {
    WorktreeCreate,
    SharedDelegation,
    WorktreeAttach,
    Link,
    Notify,
    AgentSelection,
}
impl WorkflowCapability {
    pub fn supported_by(self, runtime: &RuntimeDeclaration) -> bool {
        match self {
            Self::SharedDelegation => runtime.native_capabilities.shared_delegation,
            Self::WorktreeCreate => runtime.worktree_create,
            Self::WorktreeAttach => runtime.worktree_attach,
            Self::Link => runtime.link,
            Self::Notify => runtime.notify,
            Self::AgentSelection => runtime.unattended_agent_selection,
        }
    }
}
impl std::fmt::Display for WorkflowCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WorktreeCreate => "worktree_create",
            Self::SharedDelegation => "shared_delegation",
            Self::WorktreeAttach => "worktree_attach",
            Self::Link => "link",
            Self::Notify => "notify",
            Self::AgentSelection => "agent_selection",
        })
    }
}

/// A declaration with the capabilities of the default runtime and short
/// stand-in shipped actions, installed by core's own unit tests.
#[cfg(test)]
pub(crate) fn install_fixture() {
    static FIXTURE: RuntimeDeclaration = RuntimeDeclaration {
        name: "t3",
        purges_threads: false,
        worktree_create: true,
        worktree_attach: true,
        cold_text_source: true,
        link: false,
        notify: false,
        unattended_agent_selection: false,
        native_capabilities: NativeCapabilities {
            shared_delegation: true,
            worktree_attach: true,
            agent_selection: true,
        },
        turn_files: None,
        shipped_yaml: "\
runtimes:
  t3:
    prepare_workspace: fixture prepare_workspace
    open_pull_request: fixture open_pull_request
    dispatch: fixture dispatch
    message_child: fixture message_child
    message_peer: fixture message_peer
    read_thread: fixture read_thread
    inspect_thread: fixture inspect_thread
    schedule_check: fixture schedule_check
    look_around: fixture look_around
    list_projects: fixture list_projects
    steer: fixture steer
    start_thread: fixture start_thread
    cancel_child: fixture cancel_child
    finish_thread: fixture finish_thread
    discover_environments: fixture discover_environments
    connect_environment: fixture connect_environment
    dispatch_remote: fixture dispatch_remote
",
        legacy_history_normalizer: None,
    };
    static INSTALLED: [&RuntimeDeclaration; 1] = [&FIXTURE];
    install_runtime_declarations(&INSTALLED);
}

/// Agent actions as `(name, contract)`: the contract is the one line the
/// configuration schema prints for the action; its execution wording lives
/// only in configuration data.
pub(crate) const ACTIONS: [(&str, &str); 17] = [
    (
        "prepare_workspace",
        "Prepare or reuse this conversation's isolated runtime-recognized checkout for the supplied project, branch, base and continuing task; confirm repository, branch and head.",
    ),
    (
        "open_pull_request",
        "Open or reuse a pull request from the prepared workspace and confirm its repository, source branch, exact head and target against the supplied candidate.",
    ),
    (
        "dispatch",
        "Delegate this agent's worker with shared isolation in the parent's recorded workspace.",
    ),
    (
        "message_child",
        "Send a bounded follow-up, findings or recovery within an outstanding attempt, or a newly bound attempt's brief, to this parent's identified child.",
    ),
    (
        "message_peer",
        "Send text to an addressed peer or coordinator conversation with source attribution.",
    ),
    (
        "read_thread",
        "Read an identified conversation's relevant messages and attribution.",
    ),
    (
        "inspect_thread",
        "Inspect an identified thread or own child's state or result; a scheduled reply check permits inspecting a running child.",
    ),
    (
        "schedule_check",
        "Set, update or clear this agent's one scheduled reply check through the runtime's scheduler, at the deadline or interval the agent supplies.",
    ),
    (
        "look_around",
        "Discover current conversations in the supplied project or scope.",
    ),
    (
        "list_projects",
        "List the projects the runtime knows on this computer whose repository instrukt has adopted, each with its root and project slug; write nothing and query no other computer.",
    ),
    (
        "steer",
        "Deliver current direction at the target's supported safe input boundary.",
    ),
    (
        "start_thread",
        "Start a separately addressed conversation with its supplied brief and placement.",
    ),
    (
        "cancel_child",
        "Stop this parent's identified child, retaining its work and evidence.",
    ),
    (
        "finish_thread",
        "Dormantly settle an addressed conversation, or this agent's own, so it stays wakeable in place with full context; external agents and runner automation never settle a standing agent, which may self-settle when parked dormant.",
    ),
    (
        "discover_environments",
        "Discover connected computers or environments, their projects and capabilities.",
    ),
    (
        "connect_environment",
        "Request the runtime's native connection flow for a named missing computer.",
    ),
    (
        "dispatch_remote",
        "Assign a brief to an explicitly addressed connected environment.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AgentPreference, Tier};
    use crate::ids::ProfileName;

    static ALPHA: RuntimeDeclaration = RuntimeDeclaration {
        name: "alpha",
        purges_threads: false,
        worktree_create: true,
        worktree_attach: true,
        cold_text_source: true,
        link: false,
        notify: false,
        unattended_agent_selection: false,
        native_capabilities: NativeCapabilities {
            shared_delegation: true,
            worktree_attach: true,
            agent_selection: true,
        },
        turn_files: None,
        shipped_yaml: "",
        legacy_history_normalizer: None,
    };

    static BETA: RuntimeDeclaration = RuntimeDeclaration {
        name: "beta",
        purges_threads: false,
        worktree_create: false,
        worktree_attach: false,
        cold_text_source: false,
        link: false,
        notify: false,
        unattended_agent_selection: false,
        native_capabilities: NativeCapabilities {
            shared_delegation: false,
            worktree_attach: false,
            agent_selection: false,
        },
        turn_files: None,
        shipped_yaml: "",
        legacy_history_normalizer: None,
    };

    #[test]
    fn resolve_runtime_fails_closed_when_zero_or_ambiguous_or_unregistered() {
        assert!(matches!(
            resolve_runtime_from(None, &[]),
            Err(ConfigError::InvalidValue { ref key, .. }) if key == "runner.runtime"
        ));
        assert!(matches!(
            resolve_runtime_from(Some("alpha"), &[]),
            Err(ConfigError::InvalidValue { ref key, .. }) if key == "runner.runtime"
        ));
        assert_eq!(
            resolve_runtime_from(None, &[&ALPHA]).unwrap().name(),
            "alpha"
        );
        assert_eq!(
            resolve_runtime_from(Some("alpha"), &[&ALPHA])
                .unwrap()
                .name(),
            "alpha"
        );
        assert!(matches!(
            resolve_runtime_from(Some("unknown"), &[&ALPHA]),
            Err(ConfigError::InvalidValue { ref key, .. }) if key == "runner.runtime"
        ));
        assert!(matches!(
            resolve_runtime_from(None, &[&ALPHA, &BETA]),
            Err(ConfigError::InvalidValue { ref key, .. }) if key == "runner.runtime"
        ));
        assert_eq!(
            resolve_runtime_from(Some("beta"), &[&ALPHA, &BETA])
                .unwrap()
                .name(),
            "beta"
        );
    }

    #[test]
    fn agent_preference_preserves_wire_shape_and_ignores_unknown_legacy_fields() {
        let with_tier: AgentPreference =
            serde_json::from_str(r#"{"agent":"codex","tier":"strong","legacy_extra":"ignored"}"#)
                .unwrap();
        assert_eq!(
            with_tier,
            AgentPreference {
                agent: ProfileName::parse("codex").unwrap(),
                tier: Some(Tier::Strong),
            }
        );
        assert_eq!(
            serde_json::to_string(&with_tier).unwrap(),
            r#"{"agent":"codex","tier":"strong"}"#
        );

        let without_tier: AgentPreference = serde_json::from_str(r#"{"agent":"claude"}"#).unwrap();
        assert_eq!(
            without_tier,
            AgentPreference {
                agent: ProfileName::parse("claude").unwrap(),
                tier: None,
            }
        );
        assert_eq!(
            serde_json::to_string(&without_tier).unwrap(),
            r#"{"agent":"claude"}"#
        );
    }

    const SAMPLE_TURN_FILE_LIMITS: TurnFileLimits = TurnFileLimits {
        min_bytes: 1,
        max_bytes: 50,
        max_files: 3,
        max_name_units: 10,
        max_media_type_units: 20,
        media_type_totals: &[MediaTypeByteLimit {
            media_types: &["application/x-alpha", "application/x-beta"],
            max_bytes: 60,
        }],
    };

    #[test]
    fn turn_file_limits_accept_valid_batch() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([
                ("a.txt", "text/plain", 10),
                ("b.bin", "APPLICATION/X-ALPHA", 40),
            ]),
            Ok(())
        );
    }

    #[test]
    fn turn_file_limits_reject_zero_byte_file() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("empty.txt", "text/plain", 0)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_reject_oversized_single_file() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("big.txt", "text/plain", 51)]),
            Err(TurnFileLimitViolation::TooLarge)
        );
    }

    #[test]
    fn turn_file_limits_reject_blank_name() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("   ", "text/plain", 5)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_reject_blank_media_type() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("a.txt", "   ", 5)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_reject_overlong_name() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("12345678901", "text/plain", 5)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_reject_overlong_media_type() {
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([("a.txt", "123456789012345678901", 5)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_count_astral_plane_chars_as_utf16_code_units() {
        // 6 emoji = 6 Rust chars (<= 10) but 12 UTF-16 code units (> 10).
        let six_emoji = "\u{1F600}".repeat(6);
        assert_eq!(six_emoji.chars().count(), 6);
        assert_eq!(six_emoji.encode_utf16().count(), 12);
        assert_eq!(
            SAMPLE_TURN_FILE_LIMITS.validate_batch([(six_emoji.as_str(), "text/plain", 5)]),
            Err(TurnFileLimitViolation::KindUnsupported)
        );
    }

    #[test]
    fn turn_file_limits_enforce_case_insensitive_media_type_total_without_advancing_totals() {
        let mut tracker = SAMPLE_TURN_FILE_LIMITS.tracker();
        assert_eq!(
            tracker.check_and_accept("f1", "application/x-alpha", 40),
            Ok(())
        );
        assert_eq!(
            tracker.check_and_accept("f2", "APPLICATION/X-BETA", 25),
            Err(TurnFileLimitViolation::TurnLimitExceeded)
        );
        // Rejected file did not advance group bytes, so 40 + 20 == 60 still fits.
        assert_eq!(
            tracker.check_and_accept("f3", "application/x-beta", 20),
            Ok(())
        );
    }

    #[test]
    fn turn_file_limits_leave_unrelated_media_type_unaffected_by_group_total() {
        let mut tracker = SAMPLE_TURN_FILE_LIMITS.tracker();
        assert_eq!(
            tracker.check_and_accept("f1", "application/x-alpha", 40),
            Ok(())
        );
        assert_eq!(
            tracker.check_and_accept("f2", "application/x-beta", 20),
            Ok(())
        );
        assert_eq!(tracker.check_and_accept("f3", "text/plain", 50), Ok(()));
    }

    #[test]
    fn turn_file_limits_rejected_file_does_not_advance_file_count() {
        let mut tracker = SAMPLE_TURN_FILE_LIMITS.tracker();
        assert_eq!(
            tracker.check_and_accept("big.txt", "text/plain", 51),
            Err(TurnFileLimitViolation::TooLarge)
        );
        // Rejected file must not consume any of the `max_files` (3) slots.
        assert_eq!(tracker.check_and_accept("f1", "text/plain", 10), Ok(()));
        assert_eq!(tracker.check_and_accept("f2", "text/plain", 10), Ok(()));
        assert_eq!(tracker.check_and_accept("f3", "text/plain", 10), Ok(()));
        assert_eq!(
            tracker.check_pre_fetch("f4", "text/plain", Some(1)),
            Err(TurnFileLimitViolation::TurnLimitExceeded)
        );
    }

    #[test]
    fn turn_file_limits_reject_batch_exceeding_max_file_count() {
        let mut tracker = SAMPLE_TURN_FILE_LIMITS.tracker();
        assert_eq!(tracker.check_and_accept("f1", "text/plain", 1), Ok(()));
        assert_eq!(tracker.check_and_accept("f2", "text/plain", 1), Ok(()));
        assert_eq!(tracker.check_and_accept("f3", "text/plain", 1), Ok(()));
        assert_eq!(
            tracker.check_pre_fetch("f4", "text/plain", Some(1)),
            Err(TurnFileLimitViolation::TurnLimitExceeded)
        );
    }
}
