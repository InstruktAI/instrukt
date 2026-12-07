//! Render plan and finding types for committed entrypoint renderings.

use std::path::PathBuf;

use super::super::_units::{UnitFinding, UnitWork};
use super::AGENTS_FILE;
use crate::docs::{self, Notice};

/// What rendering a repository's entrypoints from one view of it does:
/// every rendering to write, every rendering to remove, and what the
/// rendering found and noticed. It writes nothing itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderPlan {
    /// The root `AGENTS.md` the entry index renders, whatever the file there
    /// holds.
    pub writes: Vec<PlannedFile>,
    /// Each `AGENTS.md` that is instrukt's rendering and is no longer
    /// rendered, relative to the repository root: any below the root, and
    /// the root's only as `render_tree` decides.
    pub removals: Vec<PathBuf>,
    /// What leaves a file as it is, each naming its file.
    pub findings: Vec<RenderFinding>,
    /// What the rendering reports without leaving anything as it is.
    pub notices: Vec<Notice>,
}

/// One rendering to write, and what the file holds in the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    /// Relative to the repository root.
    pub path: PathBuf,
    /// The rendering: an entrypoint's opens with [`super::GENERATED_LINE`]; a skill
    /// file or the plugin catalog is as its format requires.
    pub text: String,
    /// What the view holds at `path`; `None` when it holds no file there.
    pub current: Option<Vec<u8>>,
}

impl PlannedFile {
    /// Whether the view's file differs from the rendering, or is missing.
    pub fn differs(&self) -> bool {
        self.current.as_deref() != Some(self.text.as_bytes())
    }
}

/// Something a rendering found that leaves a file as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderFinding {
    /// The file it names, relative to the repository root.
    pub path: PathBuf,
    pub kind: RenderFindingKind,
}

/// What a rendering found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderFindingKind {
    /// A document the rendering would hold in full reads a configured
    /// value.
    ConfigInCommittedRendering { document: String },
    /// The rendering keeps a reference an agent program would try to load.
    ImportInCommittedRendering { reference: String },
    /// A document the rendering would hold in full carries a directive the
    /// format does not support (`@exec`, `@include`), as validation reports
    /// it.
    UnsupportedDirective { finding: docs::Finding },
    /// An `AGENTS.override.md` beside the root `AGENTS.md` instrukt renders.
    OverrideBesideRoot,
    /// The root `instrukt.yaml` cannot be read, so the rendering mode is
    /// unknown and nothing is rendered.
    UnreadableRoot { reason: String },
    /// The entry index is, or lies behind, a symbolic link, through which
    /// nothing is read.
    LinkedIndex { index: String },
    /// A company's project index selects an entry outside the company's own
    /// project knowledge.
    ForeignCompanyEntry { index: String, entry: String },
    /// A company's committed `company.yaml` is absent, malformed, invalid, or a
    /// symbolic link, leaving the root `AGENTS.md` unchanged.
    CompanyDocument { reason: String },
    /// The unit of a document the rendering holds in full has a finding.
    Unit { finding: UnitFinding },
    /// An in-scope document of the rendering is missing its compressed unit.
    UnitMissing { work: UnitWork },
    /// An in-scope document of the rendering has a stale compressed unit.
    UnitStale { work: UnitWork },
    /// A compressed unit under the rendered position has no in-scope source.
    UnitOrphaned { unit: String },
}

impl std::fmt::Display for RenderFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = self.path.display();
        match &self.kind {
            RenderFindingKind::ConfigInCommittedRendering { document } => write!(
                f,
                "{path}: {document} reads a configured value, which a committed rendering cannot hold; list that snippet in `listed` instead, so it is read where `instrukt docs get` resolves the value"
            ),
            RenderFindingKind::ImportInCommittedRendering { reference } => write!(
                f,
                "{path}: the rendering keeps `{reference}`, which an agent program would try to load; name the document by its id instead"
            ),
            RenderFindingKind::UnsupportedDirective { finding } => write!(f, "{path}: {finding}"),
            RenderFindingKind::OverrideBesideRoot => write!(
                f,
                "{path}: Codex reads it in place of {AGENTS_FILE}, so it hides every committed update; instrukt never deletes it, so remove it unless it is your own"
            ),
            RenderFindingKind::UnreadableRoot { reason } => write!(
                f,
                "{path}: cannot be read ({reason}); nothing is rendered until it can"
            ),
            RenderFindingKind::Unit { finding } => write!(
                f,
                "{path}: {finding}; the unit stands in for nothing until it is fixed or removed, and the file is left as it is until then"
            ),
            RenderFindingKind::UnitMissing { work } => write!(
                f,
                "{path}: missing compressed unit for {} ({}): write {} declaring source_sha256 {}; the file is left as it is until then",
                work.source, work.file, work.unit, work.source_sha256
            ),
            RenderFindingKind::UnitStale { work } => write!(
                f,
                "{path}: stale compressed unit for {} ({}): renew {} declaring source_sha256 {}; the file is left as it is until then",
                work.source, work.file, work.unit, work.source_sha256
            ),
            RenderFindingKind::UnitOrphaned { unit } => write!(
                f,
                "{path}: orphaned compressed unit {unit}: its source no longer exists or is outside compression scope; remove it; the file is left as it is until then"
            ),
            RenderFindingKind::LinkedIndex { index } => write!(
                f,
                "{path}: {index} is a symbolic link or lies in a linked folder, and nothing is read through a link; replace the link with what it points to; the file is left as it is until then"
            ),
            RenderFindingKind::ForeignCompanyEntry { index, entry } => write!(
                f,
                "{path}: {index} selects `{entry}`, which is no document of the company's own project knowledge; a company's entrypoint holds only its own documents, so remove the entry; the file is left as it is until then"
            ),
            RenderFindingKind::CompanyDocument { reason } => write!(
                f,
                "{path}: {reason}; fix or commit a valid `company.yaml`; the file is left as it is until then"
            ),
        }
    }
}
