//! The configuration context's errors and validation findings.

use std::fmt;
use std::path::PathBuf;

use crate::fsx::FsError;
use crate::git::GitError;
use crate::ids::IdError;

/// Remediation command door a finding's message already names, when distinct
/// from general configuration validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FindingDoor {
    #[default]
    ConfigValidate,
    SecretsSet,
}

/// One validation finding: a key of a document that breaks a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The document the finding concerns.
    pub document: PathBuf,
    /// The dotted key the finding concerns (for example, `runner.runtime`).
    pub key: String,
    /// Which rule the key breaks.
    pub kind: FindingKind,
    /// What is wrong with it, for a reader.
    pub message: String,
    /// Which remediation door applies to this finding.
    pub door: FindingDoor,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {}: {}",
            self.document.display(),
            self.key,
            self.message
        )
    }
}

/// The rule a finding reports broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingKind {
    /// A key of the other layer.
    NotPermittedInLayer,
    /// A key the schema does not know.
    UnknownKey,
    /// A required key or field is absent (`schema_version`, a runtime field).
    Missing,
    /// A value of the wrong type or outside its allowed values.
    InvalidValue,
    /// A `schema_version` other than the one this instrukt writes.
    SchemaVersionNotCurrent,
    /// `requires` names a module switched off in the effective configuration.
    ModuleSwitchedOff,
    /// `runner.runtime` names no runtime-mapping entry.
    UnknownRuntime,
    /// A module switch turns on features whose verbs the chosen runtime
    /// leaves empty.
    RuntimeCapabilityMissing,
    /// A reference to a key that does not exist.
    UnresolvedReference,
    /// A reference that leads back to itself.
    ReferenceCycle,
    /// `modules.todos` is on for a project whose code is not on GitHub.
    TodosNeedGitHub,
    /// `modules.todos` is on while global `llm.screening` is absent, invalid,
    /// or missing its API key secret.
    TodosNeedScreening,
    /// Event responses are active while the machine declares no `nats`, the
    /// event transport.
    EventsNeedTransport,
    /// A company home declares `connectors` while the machine declares no
    /// `nats`, the local conversation transport.
    ConnectorsNeedTransport,
    /// A company home's local-only material that its repository tracks or
    /// does not ignore.
    LeavesTheComputer,
    /// A company home's `company.yaml` that its repository does not track or
    /// still ignores.
    CompanyDocumentNotTracked,
    /// `review.automatic` is on and something automatic review needs is
    /// missing.
    AutomaticReviewNotReady,
    /// A company repository whose project layer declares no company
    /// identity (`project: company-<key>` and `company_name`).
    NoCompanyIdentity,
    /// A global `ingress.conversations.<route>` entry is withheld because its
    /// local committed company declaration or local pairing secret is missing
    /// or conflicts with the route.
    ConversationRouteWithheld,
}

impl FindingKind {
    /// The kind's plain name.
    pub fn name(self) -> &'static str {
        match self {
            Self::NotPermittedInLayer => "not_permitted_in_layer",
            Self::UnknownKey => "unknown_key",
            Self::Missing => "missing",
            Self::InvalidValue => "invalid_value",
            Self::SchemaVersionNotCurrent => "schema_version_not_current",
            Self::ModuleSwitchedOff => "module_switched_off",
            Self::UnknownRuntime => "unknown_runtime",
            Self::RuntimeCapabilityMissing => "runtime_capability_missing",
            Self::UnresolvedReference => "unresolved_reference",
            Self::ReferenceCycle => "reference_cycle",
            Self::TodosNeedGitHub => "todos_need_github",
            Self::TodosNeedScreening => "todos_need_screening",
            Self::EventsNeedTransport => "events_need_transport",
            Self::ConnectorsNeedTransport => "connectors_need_transport",
            Self::LeavesTheComputer => "leaves_the_computer",
            Self::CompanyDocumentNotTracked => "company_document_not_tracked",
            Self::AutomaticReviewNotReady => "automatic_review_not_ready",
            Self::NoCompanyIdentity => "no_company_identity",
            Self::ConversationRouteWithheld => "conversation_route_withheld",
        }
    }
}

/// The findings that refused a write, one per line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Findings(pub Vec<Finding>);

impl fmt::Display for Findings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, finding) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{finding}")?;
        }
        Ok(())
    }
}

/// A configuration operation failed or was refused.
#[derive(Debug)]
pub enum ConfigError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_yaml_ng::Error,
    },
    NotAMapping {
        path: PathBuf,
    },
    Slug {
        path: PathBuf,
        source: IdError,
    },
    NewerSchema {
        path: PathBuf,
        found: u64,
        current: u64,
    },
    OlderSchema {
        path: PathBuf,
        found: u64,
        current: u64,
        door: String,
    },
    UnsupportedSchema {
        path: PathBuf,
        found: u64,
        baseline: u64,
    },
    UnknownSchema {
        path: PathBuf,
    },
    NoLayer {
        path: PathBuf,
        door: String,
    },
    LinkedIgnoreFile {
        path: PathBuf,
    },
    LinkedCompanyDocument {
        path: PathBuf,
    },
    LinkedDocument {
        path: PathBuf,
    },
    CreateHome {
        path: PathBuf,
        source: std::io::Error,
    },
    NotACompany {
        dir: PathBuf,
        finding: String,
    },
    NotInProject {
        dir: PathBuf,
    },
    MissingKey {
        path: String,
        segment: String,
        parent: String,
    },
    NotScalar {
        path: String,
    },
    UnsetVariable {
        name: String,
    },
    Cycle {
        chain: Vec<String>,
    },
    NoActiveRuntime,
    MissingRuntimeField {
        runtime: String,
        field: String,
    },
    InvalidValue {
        key: String,
        message: String,
    },
    AgentsRoleConflict {
        retired: &'static str,
        current: &'static str,
    },
    RevisionMismatch {
        expected: String,
        current: String,
    },
    PatchNotAMapping,
    PatchParse(serde_yaml_ng::Error),
    Invalid(Findings),
    EmptySlug {
        folder: String,
    },
    Render {
        path: PathBuf,
        source: serde_yaml_ng::Error,
    },
    Fs(FsError),
    Git(GitError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => write!(f, "cannot read {}: {source}", path.display()),
            Self::Parse { path, source } => {
                write!(f, "{} is not valid YAML: {source}", path.display())
            }
            Self::NotAMapping { path } => write!(f, "{} is not a YAML mapping", path.display()),
            Self::Slug { path, source } => write!(f, "{}: `project` {source}", path.display()),
            Self::NewerSchema {
                path,
                found,
                current,
            } => write!(
                f,
                "{} has schema_version {found}, newer than this instrukt supports ({current}); upgrade with `{}`",
                path.display(),
                crate::INSTALLER_COMMAND
            ),
            Self::OlderSchema {
                path,
                found,
                current,
                door,
            } => write!(
                f,
                "{} has schema_version {found}, older than the current {current}; migrate it with `{door}`",
                path.display()
            ),
            Self::UnsupportedSchema {
                path,
                found,
                baseline,
            } => write!(
                f,
                "{} has schema_version {found}, older than the {baseline} this instrukt can bring forward; upgrade through the pre-rebase bridging release documented in UPGRADING.md or recreate it",
                path.display()
            ),
            Self::UnknownSchema { path } => write!(
                f,
                "{}: schema_version is missing or not a positive integer",
                path.display()
            ),
            Self::NoLayer { path, door } => {
                write!(
                    f,
                    "{} does not exist; create it with `{door}`",
                    path.display()
                )
            }
            Self::LinkedIgnoreFile { path } => write!(
                f,
                "{} is a symbolic link, and a company home's ignore lines are never read or written through one; replace it in the company's repository with the file itself, then run the command again",
                path.display()
            ),
            Self::LinkedCompanyDocument { path } => write!(
                f,
                "{} is a symbolic link, and a company home's settings document is never read through one; replace it with the regular file itself, then run the command again",
                path.display()
            ),
            Self::LinkedDocument { path } => write!(
                f,
                "{} is a symbolic link, and committed configuration documents are never read through one; replace it with the regular file itself",
                path.display()
            ),
            Self::CreateHome { path, source } => {
                write!(
                    f,
                    "cannot create the company home {}: {source}",
                    path.display()
                )
            }
            Self::NotACompany { dir, finding } => {
                write!(f, "{} is not a company: {finding}", dir.display())
            }
            Self::NotInProject { dir } => write!(
                f,
                "{} is not inside a git repository; there is no project layer (use --global)",
                dir.display()
            ),
            Self::MissingKey {
                path,
                segment,
                parent,
            } => write!(f, "`{path}` does not exist: no `{segment}` in {parent}"),
            Self::NotScalar { path } => {
                write!(
                    f,
                    "`{path}` is a mapping or list; a reference needs a scalar value"
                )
            }
            Self::UnsetVariable { name } => {
                write!(f, "environment variable `{name}` is not set")
            }
            Self::Cycle { chain } => write!(f, "reference cycle: {}", chain.join(" -> ")),
            Self::NoActiveRuntime => write!(
                f,
                "no selected runtime caller context is available; choose runner.runtime and run inside its caller session"
            ),
            Self::MissingRuntimeField { runtime, field } => write!(
                f,
                "`runtime.{field}`: the active runtime `{runtime}` has no `{field}`"
            ),
            Self::InvalidValue { key, message } => write!(f, "`{key}` {message}"),
            Self::AgentsRoleConflict { retired, current } => write!(
                f,
                "agents.yaml holds both `roles.{retired}` and `roles.{current}`; remove one, then run instrukt again"
            ),
            Self::RevisionMismatch { expected, current } => write!(
                f,
                "the configuration changed since revision {expected} (current revision {current}); the patch was not applied — read it again"
            ),
            Self::PatchNotAMapping => write!(f, "the patch is not a YAML mapping"),
            Self::PatchParse(err) => write!(f, "the patch is not valid YAML: {err}"),
            Self::Invalid(findings) => write!(f, "refused; nothing was written:\n{findings}"),
            Self::EmptySlug { folder } => write!(
                f,
                "the primary worktree's folder `{folder}` normalizes to an empty project slug; run `instrukt init --slug <slug>`"
            ),
            Self::Render { path, source } => {
                write!(f, "cannot render {} as YAML: {source}", path.display())
            }
            Self::Fs(err) => fmt::Display::fmt(err, f),
            Self::Git(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } | Self::CreateHome { source, .. } => Some(source),
            Self::Parse { source, .. } | Self::Render { source, .. } => Some(source),
            Self::Slug { source, .. } => Some(source),
            Self::NewerSchema { .. }
            | Self::OlderSchema { .. }
            | Self::UnsupportedSchema { .. } => Some(&crate::VERSION_REFUSAL),
            Self::Fs(err) => err.source(),
            Self::Git(err) => err.source(),
            _ => None,
        }
    }
}

impl From<FsError> for ConfigError {
    fn from(err: FsError) -> Self {
        Self::Fs(err)
    }
}

impl From<GitError> for ConfigError {
    fn from(err: GitError) -> Self {
        Self::Git(err)
    }
}

impl ConfigError {
    /// Why a document cannot be loaded, without its path: for an unreadable
    /// document, one that is not YAML or not a mapping, or one whose
    /// `schema_version` is missing or newer than this instrukt knows.
    pub fn unloadable_reason(&self) -> Option<(&std::path::Path, String)> {
        match self {
            Self::Read { path, source } => Some((path, source.to_string())),
            Self::Parse { path, source } => Some((path, format!("it is not valid YAML: {source}"))),
            Self::NotAMapping { path } => Some((path, "it is not a YAML mapping".to_owned())),
            Self::NewerSchema {
                path,
                found,
                current,
            } => Some((
                path,
                format!(
                    "its schema_version {found} is newer than this instrukt supports ({current})"
                ),
            )),
            Self::UnsupportedSchema {
                path,
                found,
                baseline,
            } => Some((
                path,
                format!(
                    "its schema_version {found} is older than this instrukt can bring forward ({baseline})"
                ),
            )),
            Self::UnknownSchema { path } => Some((
                path,
                "its schema_version is missing or not a positive integer".to_owned(),
            )),
            _ => None,
        }
    }
}
