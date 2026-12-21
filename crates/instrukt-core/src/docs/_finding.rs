//! Validation findings and their stable codes.

use std::fmt;
use std::path::PathBuf;

use serde::{Serialize, Serializer};

macro_rules! codes {
    ($($(#[$meta:meta])* $variant:ident => $code:literal,)*) => {
        /// A stable finding code. The text form is the contract: it never
        /// changes for an existing finding.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum FindingCode {
            $($(#[$meta])* $variant,)*
        }

        impl FindingCode {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(FindingCode::$variant => $code,)*
                }
            }
        }
    };
}

codes! {
    // Identity
    /// The taxonomy directory is not one of the seven.
    UnknownTaxonomy => "identity-unknown-taxonomy",
    /// A file directly under `docs/domain/`, or a domain folder whose name
    /// is not a domain name.
    MissingDomain => "identity-missing-domain",
    /// A domain folder named `system` or `project`.
    ReservedDomain => "identity-reserved-domain",
    /// A local snippet in a repository that declares no `project`.
    UndeclaredProject => "identity-undeclared-project",
    /// A Markdown file below `docs/` outside every place a document lives.
    Unplaced => "identity-unplaced",
    /// `id`, `type`, `scope` or `domain` authored in frontmatter.
    ClassificationAuthored => "identity-classification-authored",

    // Frontmatter
    /// The frontmatter block is not a YAML mapping.
    FrontmatterInvalid => "frontmatter-invalid",
    DescriptionMissing => "frontmatter-description-missing",
    VisibilityInvalid => "frontmatter-visibility-invalid",
    BindingReservationsInvalid => "frontmatter-binding-reservations-invalid",
    EvalInvalid => "frontmatter-eval-invalid",
    /// A procedure-only field on another type.
    ProcedureFieldMisplaced => "frontmatter-procedure-field-misplaced",
    /// `subscriptions` and `activation_trigger` both declared.
    ActivationConflict => "frontmatter-activation-conflict",
    ActivationTriggerInvalid => "frontmatter-activation-trigger-invalid",
    SubscriptionsInvalid => "frontmatter-subscriptions-invalid",
    /// A procedure declaring `subscriptions` without a `role`.
    SubscriptionHomeMissing => "frontmatter-subscription-home-missing",
    SubscriptionReachInvalid => "frontmatter-subscription-reach-invalid",
    SubscriptionsWithoutRole => "frontmatter-subscriptions-without-role",
    /// `interruptible` without `subscriptions`.
    DeliverySettingMisplaced => "frontmatter-delivery-setting-misplaced",
    DeliverySettingInvalid => "frontmatter-delivery-setting-invalid",
    RoleInvalid => "frontmatter-role-invalid",
    ParametersWithoutRole => "frontmatter-parameters-without-role",
    ParametersInvalid => "frontmatter-parameters-invalid",
    /// Advisory `default_schedule` that is not a valid five-field cron expression.
    DefaultScheduleInvalid => "frontmatter-default-schedule-invalid",
    /// Advisory `default_schedule` or `default_catch_up` in `docs/system/`, or
    /// `default_catch_up` without `default_schedule`.
    DefaultScheduleMisplaced => "frontmatter-default-schedule-misplaced",
    /// Advisory `default_catch_up` that is not `once` or `skip`.
    DefaultCatchUpInvalid => "frontmatter-default-catch-up-invalid",
    /// Advisory `default_subscriptions` that is empty or contains an invalid event type pattern.
    DefaultSubscriptionsInvalid => "frontmatter-default-subscriptions-invalid",
    /// Advisory `default_subscriptions` declared in `docs/system/`.
    DefaultSubscriptionsMisplaced => "frontmatter-default-subscriptions-misplaced",
    /// Malformed or empty `jail` declaration on a procedure.
    JailInvalid => "frontmatter-jail-invalid",
    /// `jail` declared in `docs/system/`.
    JailMisplaced => "frontmatter-jail-misplaced",
    /// An `adr` without a well-formed `date`.
    AdrDateInvalid => "frontmatter-adr-date-invalid",
    /// An `adr` without a `number` matching its file name prefix.
    AdrNumberInvalid => "frontmatter-adr-number-invalid",

    // Procedures
    /// With todos on, a role the selected flavor does not declare.
    RoleUndeclared => "procedure-role-undeclared",
    /// Two procedures declare the same role.
    RoleShared => "procedure-role-shared",
    /// An entry procedure requires a sub-procedure of its own group.
    SubprocedureRequired => "procedure-subprocedure-required",

    // Structure
    H1Missing => "structure-h1-missing",
    H1NotFirst => "structure-h1-not-first",
    H1TypeMismatch => "structure-h1-type-mismatch",
    SectionMissing => "structure-section-missing",
    SectionUnknown => "structure-section-unknown",
    SeeAlsoNotLast => "structure-see-also-not-last",
    RequiredReadsNotFirst => "structure-required-reads-not-first",

    // Schema
    /// A `schema.yaml` that cannot be parsed, or whose value carries a key
    /// other than `required` and `optional`.
    SchemaInvalid => "schema-invalid",
    /// A `schema.yaml` anywhere but at a position root.
    SchemaMisplaced => "schema-misplaced",
    /// A path key not starting with a taxonomy directory, or not in whole
    /// segments.
    SchemaKeyInvalid => "schema-key-invalid",
    /// One key listing a section both as required and as optional.
    SchemaSectionConflict => "schema-section-required-and-optional",
    /// A key making optional a section the root rules or a shorter path
    /// require.
    SchemaSectionDropped => "schema-section-dropped",

    // Required-reads hygiene
    /// A required read the closure of another required read of the same
    /// snippet already brings.
    RequiredReadImplied => "hygiene-required-read-implied",

    // References
    /// A snippet named by its file path (`@…`, or a path to a snippet
    /// file) outside code: references are ids.
    ReferenceByPath => "reference-by-path",
    RequiredReadsLevel => "reference-required-reads-not-h2",
    /// A Required reads entry that is not one snippet id or one bare
    /// domain name.
    ReferenceForm => "reference-form-invalid",
    ReferenceUnresolved => "reference-unresolved",
    /// A reference link does not name its id's file in this working tree.
    ReferenceLinkTarget => "reference-link-target-invalid",
    /// A bare-domain required read naming a domain without `index.yaml`.
    ReferenceDomainWithoutIndex => "reference-domain-without-index",
    /// A reference into a published domain that no adopted docs
    /// repository publishes on this computer.
    ReferenceDomainUnpublished => "reference-domain-unpublished",
    /// A published snippet referencing local material.
    ReferenceLocalFromPublished => "reference-local-from-published",
    /// Any other Required reads or See Also entry naming a position its
    /// snippet may not reference: references run upward only, from a
    /// specific body toward the generic one.
    ReferenceDirection => "reference-direction-invalid",
    /// A Required reads target (direct snippet id or bare-domain expanded
    /// closure) whose `visibility` is narrower than the referring snippet's.
    ReferenceVisibility => "reference-visibility-invalid",
    SkillSource => "skill-source-invalid",
    SkillReference => "skill-reference-invalid",
    SkillConfig => "skill-config-unresolved",

    // Position index
    /// An `index.yaml` that is not a YAML mapping.
    IndexInvalid => "index-invalid",
    /// A key the position does not allow (`agents` outside
    /// `docs/system/index.yaml` among them).
    IndexKeyNotAllowed => "index-key-not-allowed",
    /// A value of the wrong shape: not a list of ids, or a `description`
    /// that is not one non-empty line.
    IndexShapeInvalid => "index-shape-invalid",
    /// A domain's `index.yaml` without `description`.
    IndexDescriptionMissing => "index-description-missing",
    /// An id that names no snippet.
    IndexIdUnresolved => "index-id-unresolved",
    /// An id that names a pending snippet.
    IndexIdPending => "index-id-pending",
    /// An index naming an id of another position.
    IndexIdForeign => "index-id-foreign",
    /// An `agents` key with invalid provider-name syntax.
    IndexAgentInvalid => "index-agent-invalid",
    /// A `listed` id already in the closure of `expanded`.
    IndexListedInExpanded => "index-listed-in-expanded",
    /// A `listed` id whose target procedure declares `activation_trigger`.
    IndexListedTriggered => "index-listed-triggered",
    /// A `listed` id whose target procedure declares `subscriptions`.
    IndexListedSubscribed => "index-listed-subscribed",
    /// An `index.yaml` anywhere but a position's root.
    IndexNested => "index-nested",

    // Pending
    DeliveredByInvalid => "pending-delivered-by-invalid",
    PendingSlugInvalid => "pending-slug-invalid",
    /// With todos on, a slug that names no existing todo.
    PendingSlugUnknown => "pending-slug-unknown",
    MarkerInline => "pending-marker-inline",
    MarkerNested => "pending-marker-nested",
    MarkerUnbalanced => "pending-marker-unbalanced",
    MarkerOverlapping => "pending-marker-overlapping",
    /// `delivered_by`, a companion or a planned block on an `adr`.
    AdrPendingCarrier => "pending-carrier-on-adr",

    // Workflow flavor
    /// A workflow schema finding, located in its file.
    WorkflowSchemaInvalid => "workflow-schema-invalid",
    /// A flavor's `orchestrator` role that no procedure declares.
    OrchestratorWithoutProcedure => "workflow-orchestrator-without-procedure",

    // Directives
    /// An `@exec` directive: the format has no directive that runs a
    /// command.
    DirectiveExec => "directive-exec",
    /// An `@include` directive: the format has no directive that includes
    /// another file; a shared text is a snippet named as a required read.
    DirectiveInclude => "directive-include",
    /// A `@config` directive with a `runtime.*` path in a file publication
    /// compiles, which has no runtime session to resolve it against.
    ConfigRuntimeCompiled => "directive-config-runtime-compiled",
    /// A `@config` directive in a snippet the committed root `AGENTS.md`
    /// holds in full: a committed rendering resolves no
    /// configured value; the snippet is listed instead, so it is read where
    /// `instrukt docs get` resolves the value.
    ConfigCommitted => "directive-config-committed",

    // Configuration
    /// `requires` names a module the effective switches turn off.
    RequiresModuleOff => "configuration-requires-module-off",
}

impl fmt::Display for FindingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for FindingCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// One way a file breaks the snippet contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// The file, relative to the repository root.
    pub path: PathBuf,
    pub code: FindingCode,
    /// The offending value, where there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Other files a cross-snippet finding involves; a scoped run keeps
    /// the finding when any of them is in scope.
    #[serde(skip)]
    pub(super) involves: Vec<PathBuf>,
}

impl Finding {
    pub(crate) fn new(path: impl Into<PathBuf>, code: FindingCode, value: Option<String>) -> Self {
        Self {
            path: path.into(),
            code,
            value,
            involves: Vec::new(),
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.code)?;
        if let Some(value) = &self.value {
            write!(f, ": {value}")?;
        }
        Ok(())
    }
}

/// A stable notice code. The text form is the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NoticeCode {
    /// A domain without `index.yaml`: absent from the global agent files,
    /// found only through `instrukt docs index --domain <x>`.
    DomainWithoutIndex,
    /// A project without `docs/project/index.yaml`: it has no rendering,
    /// and a root `AGENTS.md` instrukt rendered there is removed.
    ProjectWithoutIndex,
    /// A delivered snippet no `index.yaml` names and no snippet requires:
    /// reachable only through `instrukt docs index`.
    UnreferencedSnippet,
}

impl NoticeCode {
    pub fn as_str(self) -> &'static str {
        match self {
            NoticeCode::DomainWithoutIndex => "domain-without-index",
            NoticeCode::ProjectWithoutIndex => "project-without-index",
            NoticeCode::UnreferencedSnippet => "unreferenced-snippet",
        }
    }
}

impl fmt::Display for NoticeCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for NoticeCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A report that does not break the contract: it never fails a run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Notice {
    /// The file or folder, relative to the repository root.
    pub path: PathBuf,
    pub code: NoticeCode,
    /// What the notice says about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.code)?;
        if let Some(value) = &self.value {
            write!(f, ": {value}")?;
        }
        Ok(())
    }
}
