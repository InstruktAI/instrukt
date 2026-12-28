//! Progressive retrieval: `docs index` lists what the home holds, `docs get`
//! reads it through the read pipeline, as one snippet's closure or as one
//! domain's position index rendered
//! (`project/instrukt/spec/feature/docs/progressive-retrieval`).
//!
//! All read the global index and publication records. The work record that
//! resolves an explicit target is inspected: an older database is brought
//! forward in memory only and never takes the writer lock. Configuration
//! reads can migrate their owned layers.
//! Every published snippet is read from the home, with its companions beside it.
//! Explicit target reads use the preparation worktree. Where a listing or a read
//! names a position or a snippet, it names its source: the file or folder in the
//! checkout it was published from.

mod _closure;
mod _revision;

pub use _revision::{closure_revision, company_revision};

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use super::_corpus::{Corpus, Lens, Snippet, SourceFile, View};
use super::_frontmatter::Visibility;
use super::_identity::{Scope, Taxonomy, companion_shape, published_source};
use super::_position::{INDEX_FILE, Position, PositionIndex};
use super::_refs::{RefTarget, Reference};
use super::_render::{self, RenderContext, Values, read_confined};
use super::_selection::{InFull, Listing, Selection};
use super::DocsError;
use crate::config::Configuration;
use crate::git;
use crate::home::Home;
use crate::ids::{DomainName, ProjectSlug, SnippetId, TodoSlug};
use crate::index::{DroppedEntry, GlobalIndex, IndexEntry, IndexScope};
use crate::publication::{PublishedRecord, ReleaseRecord, position_owners};

/// Caller relationship governing snippet visibility admission across
/// retrieval (`project/instrukt/spec/feature/docs/progressive-retrieval`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ReadAccess {
    /// Unrestricted operator, platform, or non-company session on the computer.
    #[default]
    Full,
    /// Company-bound session: full access to global/domain positions and its
    /// own `company-<key>` project, `public`-only across other projects/companies.
    Company(ProjectSlug),
    /// Jailed/stranger-facing caller: strictly `public` snippets across both
    /// the company's own repository and global domains, with all local
    /// checkout source paths suppressed.
    PublicOnly,
}

impl ReadAccess {
    /// Whether this caller may read `entry` at its indexed visibility level.
    pub fn admits(&self, entry: &IndexEntry) -> bool {
        self.admits_version(entry, entry.visibility_level())
    }

    /// Whether this caller may read `entry` at an explicit `visibility`
    /// (used for targeted companion views whose frontmatter may differ from
    /// the published index).
    pub fn admits_version(&self, entry: &IndexEntry, visibility: Visibility) -> bool {
        match self {
            Self::Full => true,
            Self::Company(own_company) => match entry.scope {
                IndexScope::Global => true,
                IndexScope::Local => {
                    crate::config::company_key_from_repository(&entry.source_project).as_ref()
                        == Some(own_company)
                        || visibility == Visibility::Public
                }
            },
            Self::PublicOnly => visibility == Visibility::Public,
        }
    }

    /// Whether this caller may see `project`'s local checkout source path.
    pub fn may_see_project_source(&self, project: &ProjectSlug) -> bool {
        match self {
            Self::Full => true,
            Self::Company(own_company) => {
                crate::config::company_key_from_repository(project).as_ref() == Some(own_company)
            }
            Self::PublicOnly => false,
        }
    }

    /// Whether this caller may see global-domain local checkout paths,
    /// pending worktree paths, or dropped-entry internal diagnostics.
    pub fn may_see_global_sources(&self) -> bool {
        !matches!(self, Self::PublicOnly)
    }
}

/// What `docs index` lists. Every filter only narrows; an empty list is no
/// filter.
#[derive(Clone)]
pub struct IndexRequest<'a> {
    pub home: &'a Home,
    /// The caller's working directory: the project it stands in.
    pub cwd: &'a Path,
    /// Domain names as given (`system` included); an unknown or reserved
    /// one fails the listing.
    pub domains: &'a [String],
    pub areas: &'a [Taxonomy],
    pub target: Option<&'a TodoSlug>,
    pub target_workspace: Option<&'a dyn crate::interfaces::TodoTargetWorkspace>,
    pub project: Option<&'a ProjectSlug>,
    pub access: ReadAccess,
}

/// What `docs get` reads.
#[derive(Clone)]
pub struct GetRequest<'a> {
    pub env: &'a crate::config::Env,
    pub home: &'a Home,
    /// The caller's working directory: where read-time commands run, and
    /// the project it stands in.
    pub cwd: &'a Path,
    pub ids: &'a [String],
    pub closure: bool,
    pub target: Option<&'a TodoSlug>,
    pub target_workspace: Option<&'a dyn crate::interfaces::TodoTargetWorkspace>,
    pub access: ReadAccess,
}

/// What `docs get --domain` reads.
#[derive(Debug, Clone)]
pub struct DomainRequest<'a> {
    pub env: &'a crate::config::Env,
    pub home: &'a Home,
    /// The caller's working directory: the project it stands in.
    pub cwd: &'a Path,
    /// The domain name as given (`system` included).
    pub domain: &'a str,
    pub access: ReadAccess,
}

/// The text of what `docs get` reads, whether a configured value in it could not be
/// resolved (the read then reports failure), and the canonical ids of the
/// snippets whose bodies were delivered by this read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub text: String,
    pub unresolved: bool,
    pub delivered_ids: Vec<String>,
}

impl Reading {
    /// The reading as `docs get` prints it to an agent: a line stating its
    /// size, then the text. The agent's tool may show less than was printed,
    /// and only the size tells the agent so.
    pub fn printed(&self) -> String {
        format!(
            "# This text is {} characters, which may be more than your tool shows at once. \
             Continue once you have read all of it: the rules you have not seen apply to \
             your work too.\n{}",
            grouped(self.text.chars().count()),
            self.text
        )
    }
}

/// `count` with a comma between each group of three digits.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A retained phase belongs to the immutable todo, even when its slug changed.
struct TargetWorkspace {
    project: ProjectSlug,
    root: PathBuf,
    prior_slugs: Vec<TodoSlug>,
    slug: TodoSlug,
}
impl TargetWorkspace {
    fn sources(&self, mut sources: Vec<SourceFile>) -> Result<Vec<SourceFile>, DocsError> {
        // Project ownership names through the immutable todo's rename history for
        // this read only. Authored files and the native phase branch stay untouched.
        for from in self.prior_slugs.iter().filter(|from| *from != &self.slug) {
            let changes = super::_transfer::plan(sources.clone(), from, &self.slug)?;
            sources = sources
                .into_iter()
                .map(|file| match changes.get(&file.path) {
                    Some(change) => SourceFile {
                        path: change.moved_to.clone().unwrap_or(file.path),
                        text: change.text.clone(),
                    },
                    None => file,
                })
                .collect();
        }
        Ok(sources)
    }
}

fn target_workspace(
    caller: &Caller,
    target: Option<&TodoSlug>,
    lookup: Option<&dyn crate::interfaces::TodoTargetWorkspace>,
) -> Result<Option<TargetWorkspace>, DocsError> {
    let Some(target) = target else {
        return Ok(None);
    };
    let project = caller
        .project
        .as_ref()
        .ok_or_else(|| DocsError::ConfigUnresolved {
            path: "--target".into(),
            reason: "target documentation needs its project".into(),
        })?;
    let lookup = lookup.ok_or_else(|| DocsError::ConfigUnresolved {
        path: target.to_string(),
        reason: "target todo has no work record".into(),
    })?;
    let Some(record) = lookup.target_workspace(project, target)? else {
        return Err(DocsError::ConfigUnresolved {
            path: target.to_string(),
            reason: "target todo has no work record".into(),
        });
    };
    let branch = record.branch.unwrap_or_else(|| format!("{target}/work"));
    let root = caller
        .repo_root
        .as_ref()
        .ok_or_else(|| DocsError::ConfigUnresolved {
            path: target.to_string(),
            reason: "target needs a registered checkout".into(),
        })?;
    let listing = git::run(root, ["worktree", "list", "--porcelain"])?;
    let found = listing
        .split("\n\n")
        .find(|entry| {
            entry
                .lines()
                .any(|l| l == format!("branch refs/heads/{branch}"))
        })
        .and_then(|entry| entry.lines().find_map(|l| l.strip_prefix("worktree ")))
        .map(PathBuf::from);
    let Some(path) = found else {
        if let Some(head) = record.delivered_commit {
            let main = crate::github::default_branch(root)?;
            let remote = format!("refs/remotes/origin/{main}");
            let reference = if git::succeeds(root, ["show-ref", "--verify", "--quiet", &remote])? {
                remote
            } else {
                main
            };
            if git::succeeds(root, ["merge-base", "--is-ancestor", &head, &reference])? {
                return Ok(None);
            }
        }
        return Err(DocsError::ConfigUnresolved {
            path: target.to_string(),
            reason: "todo worktree is missing and its integration is unconfirmed; no main-checkout fallback".into(),
        });
    };
    let mut prior_slugs = record.prior_slugs;
    if let Some(original) = branch
        .strip_suffix("/work")
        .and_then(|slug| TodoSlug::parse(slug).ok())
        && !prior_slugs.contains(&original)
    {
        prior_slugs.push(original);
    }
    Ok(Some(TargetWorkspace {
        project: project.clone(),
        root: path,
        prior_slugs,
        slug: target.clone(),
    }))
}
fn target_index(
    index: &mut GlobalIndex,
    target: Option<&TargetWorkspace>,
    home: &Home,
) -> Result<(), DocsError> {
    if let Some(target) = target {
        let (project, root) = (&target.project, &target.root);
        let corpus = Corpus::from_sources(
            Some(project.clone()),
            Some(home),
            target.sources(super::_corpus::read_tree(root)?)?,
        );
        index.snippets.retain(|e| &e.source_project != project);
        index
            .snippets
            .extend(crate::publication::target_entries(project, &corpus));
    }
    Ok(())
}

fn readable_index(home: &Home) -> Result<(Option<GlobalIndex>, Vec<DroppedEntry>), DocsError> {
    let Some(mut entries) = GlobalIndex::load_entries(home)? else {
        return Ok((None, Vec::new()));
    };
    let dropped = std::mem::take(&mut entries.dropped);
    Ok((Some(entries.into_index()), dropped))
}

fn entry_warnings(entries: &[DroppedEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            format!(
                "# WARNING: dropped published entry {}: {}",
                entry.label(),
                entry.reason
            )
        })
        .collect()
}

const AREAS: &str = "principle|concept|policy|procedure|design|spec|adr";

/// The `docs index` listing.
pub fn index(req: &IndexRequest<'_>) -> Result<String, DocsError> {
    let started = Instant::now();
    let caller = Caller::of(req.cwd)?;
    let target = target_workspace(&caller, req.target, req.target_workspace)?;
    let (index, dropped) = readable_index(req.home)?;
    let Some(mut index) = index.or_else(|| target.as_ref().map(|_| GlobalIndex::default())) else {
        return Ok(nothing_published());
    };

    target_index(&mut index, target.as_ref(), req.home)?;
    let owners = position_owners(req.home)?;
    let valid = valid_domains(&index, &owners, &req.access);
    let domains = named_domains(req.domains, &valid)?;
    let mut out = vec![
        "# instrukt docs index: snippet ids with their descriptions".to_owned(),
        format!(
            "# Filter with --domain <{}> (repeatable), --areas <{AREAS}>, \
             --target <slug>, --project <slug>",
            valid
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("|")
        ),
    ];
    if req.access.may_see_global_sources() {
        out.extend(entry_warnings(&dropped));
        if let Some(target) = &target {
            let root = &target.root;
            out.push(format!(
                "# Pending source: preparation worktree {}",
                root.display()
            ));
        }
        for domain in &domains {
            let owner = owners.get(domain).cloned().or_else(|| {
                index
                    .snippets
                    .iter()
                    .find(|e| e.scope == IndexScope::Global && e.domain == domain.as_str())
                    .map(|e| e.source_project.clone())
            });
            if let Some(owner) = owner {
                out.extend(source_line(
                    req.home,
                    domain.as_str(),
                    &owner,
                    &Position::of_domain(domain).dir(),
                )?);
            }
        }
    }
    if caller
        .project
        .as_ref()
        .is_none_or(|p| req.access.may_see_project_source(p))
    {
        out.extend(behind_warning(req.home, &caller)?);
    }

    let local_project = req.project.or(caller.project.as_ref());
    if let Some(project) = req.project {
        let missing = if req.access.may_see_project_source(project) {
            !index.snippets.iter().any(|e| &e.source_project == project)
                && PublishedRecord::load(req.home, project)?.is_none()
        } else {
            !index.snippets.iter().any(|e| {
                &e.source_project == project && e.scope == IndexScope::Local && req.access.admits(e)
            })
        };
        if missing {
            out.push(String::new());
            out.push(format!("# No project `{project}` has published."));
            return Ok(finish(out));
        }
    }
    if domains.is_empty()
        && let Some(project) = local_project
        && req.access.may_see_project_source(project)
    {
        out.extend(source_line(
            req.home,
            &format!("project {project}"),
            project,
            &Position::Project.dir(),
        )?);
    }
    out.push(String::new());
    let mut entries: Vec<&IndexEntry> = index
        .snippets
        .iter()
        .filter(|e| req.access.admits(e))
        .filter(|e| match e.scope {
            IndexScope::Global => {
                req.project.is_none()
                    && (domains.is_empty() || domains.iter().any(|d| d.as_str() == e.domain))
            }
            IndexScope::Local => domains.is_empty() && local_project == Some(&e.source_project),
        })
        .filter(|e| {
            req.areas.is_empty()
                || Taxonomy::from_dir(&e.taxonomy).is_some_and(|t| req.areas.contains(&t))
        })
        .filter(|e| {
            req.target
                .is_none_or(|slug| e.delivered_by.contains(slug) || e.superseded_by.contains(slug))
        })
        .collect();
    entries.sort_by(|a, b| entry_order(a).cmp(&entry_order(b)));
    if entries.is_empty() {
        out.push("# No snippets match.".to_owned());
    }
    out.extend(entries.iter().map(|e| entry_line(e)));

    out.push(String::new());
    out.push("# Read the snippets you need: instrukt docs get <id> [<id>…]".to_owned());
    out.push(
        "# Pending documentation is flagged, never hidden: `(delivered by: <slugs>)` marks a \
         snippet not yet delivered, `(superseded by: <slugs>)` a live snippet with pending \
         changes. `instrukt docs get` reads the current contract; `--target <slug>` on `index` \
         and `get` shows the documentation as that todo will deliver it."
            .to_owned(),
    );
    tracing::debug!(
        event = "docs_index_completed",
        listed = entries.len(),
        duration_ms = elapsed_ms(started),
    );
    Ok(finish(out))
}

/// The domain names a listing or a domain read accepts: every claimed
/// published position and every domain the global index holds (or, for
/// [`ReadAccess::PublicOnly`], only domains holding at least one admitted
/// `public` snippet).
fn valid_domains(
    index: &GlobalIndex,
    owners: &std::collections::BTreeMap<DomainName, ProjectSlug>,
    access: &ReadAccess,
) -> BTreeSet<String> {
    if matches!(access, ReadAccess::PublicOnly) {
        return index
            .snippets
            .iter()
            .filter(|e| e.scope == IndexScope::Global && access.admits(e))
            .map(|e| e.domain.clone())
            .collect();
    }
    owners
        .keys()
        .map(|d| d.as_str().to_owned())
        .chain(
            index
                .snippets
                .iter()
                .filter(|e| e.scope == IndexScope::Global)
                .map(|e| e.domain.clone()),
        )
        .collect()
}

/// `given` as domain names, each one of `valid`; an unknown or reserved
/// name fails, naming the valid domains.
fn named_domains(given: &[String], valid: &BTreeSet<String>) -> Result<Vec<DomainName>, DocsError> {
    let mut named = Vec::new();
    let mut unknown = Vec::new();
    for raw in given {
        match DomainName::parse(raw) {
            Ok(domain) if valid.contains(raw) => {
                if !named.contains(&domain) {
                    named.push(domain);
                }
            }
            _ => unknown.push(raw.clone()),
        }
    }
    if unknown.is_empty() {
        Ok(named)
    } else {
        Err(DocsError::UnknownDomains {
            unknown,
            valid: valid.iter().cloned().collect(),
        })
    }
}

/// The line naming where the position `folder` of `owner` is authored: its
/// folder in the checkout it was published from, the published commit and
/// the repository's remote. `None` when `owner` has no publication record.
fn source_line(
    home: &Home,
    name: &str,
    owner: &ProjectSlug,
    folder: &str,
) -> Result<Option<String>, DocsError> {
    if owner.is_release_owner() {
        let Some(record) = ReleaseRecord::load(home)? else {
            return Ok(None);
        };
        return Ok(Some(match record.commit {
            Some(commit) => format!(
                "# Source of {name}: instrukt release {} — commit {}",
                record.version,
                commit.as_str()
            ),
            None => format!("# Source of {name}: instrukt release {}", record.version),
        }));
    }
    let Some(record) = PublishedRecord::load(home, owner)? else {
        return Ok(None);
    };
    Ok(Some(format!(
        "# Source of {name}: {}/ — published commit {} — remote {}",
        record.checkout.join(folder).display(),
        record.commit.as_str(),
        record.remote.as_deref().unwrap_or("none")
    )))
}

fn nothing_published() -> String {
    "# Nothing is published yet: run `instrukt sync` in a project to publish its documentation.\n"
        .to_owned()
}

fn finish(lines: Vec<String>) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn entry_order(e: &IndexEntry) -> (bool, Option<Taxonomy>, u8, &SnippetId) {
    let taxonomy = Taxonomy::from_dir(&e.taxonomy);
    let scope = match e.scope {
        IndexScope::Global => 0,
        IndexScope::Local => 1,
    };
    (taxonomy.is_none(), taxonomy, scope, &e.id)
}

fn entry_line(e: &IndexEntry) -> String {
    let mut line = format!("{}: {}", e.id.as_str(), e.description);
    if e.delivered_by.is_empty() {
        if let Some(schedule) = &e.default_schedule {
            let catch_up = e.default_catch_up.unwrap_or_default();
            line.push_str(&format!(
                " (default schedule: {schedule}, catch_up: {catch_up})"
            ));
        }
        if !e.default_subscriptions.is_empty() {
            line.push_str(&format!(
                " (default subscriptions: {})",
                e.default_subscriptions.join(", ")
            ));
        }
    }
    if !e.delivered_by.is_empty() {
        line.push_str(&format!(" (delivered by: {})", slugs(&e.delivered_by)));
    }
    if !e.superseded_by.is_empty() {
        line.push_str(&format!(" (superseded by: {})", slugs(&e.superseded_by)));
    }
    line
}

fn slugs<'a>(slugs: impl IntoIterator<Item = &'a TodoSlug>) -> String {
    slugs
        .into_iter()
        .map(TodoSlug::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The `docs get` reading.
pub fn get(req: &GetRequest<'_>) -> Result<Reading, DocsError> {
    let started = Instant::now();
    let caller = Caller::of(req.cwd)?;
    let target = target_workspace(&caller, req.target, req.target_workspace)?;
    let (index, dropped) = readable_index(req.home)?;
    let Some(mut index) = index.or_else(|| target.as_ref().map(|_| GlobalIndex::default())) else {
        return Err(DocsError::UnknownIds {
            ids: req.ids.to_vec(),
            nothing_published: true,
        });
    };

    target_index(&mut index, target.as_ref(), req.home)?;
    let mut requested: Vec<&IndexEntry> = Vec::new();
    let mut unknown = Vec::new();
    for id in dedup(req.ids) {
        if let Some(entry) = index
            .snippets
            .iter()
            .find(|e| e.id.as_str() == id && req.access.admits(e))
        {
            requested.push(entry);
        } else {
            unknown.push(id.to_owned());
        }
    }
    let mut broken = Vec::new();
    if req.access.may_see_global_sources() {
        unknown.retain(|id| {
            let Some(entry) = dropped.iter().find(|entry| entry.id.as_ref() == Some(id)) else {
                return true;
            };
            broken.push(format!("{id}: {}", entry.reason));
            false
        });
    }
    if !broken.is_empty() {
        return Err(DocsError::PublishedEntriesUnreadable {
            reasons: broken.join("; "),
            unknown,
        });
    }
    if !unknown.is_empty() {
        return Err(DocsError::UnknownIds {
            ids: unknown,
            nothing_published: false,
        });
    }
    // Configured values resolve as `instrukt config get` would for the
    // caller: the effective configuration of the project it stands in, the
    // global layer alone outside one, for every snippet alike.
    let configuration = Configuration::load(req.home, caller.repo_root.as_deref())?;
    let reader = Reader {
        home: req.home,
        index: &index,
        values: Values::read(&configuration, req.env),
        lens: req.target.map_or(Lens::Current, Lens::Target),
        target: target.as_ref(),
        access: &req.access,
    };
    let warning = if caller
        .project
        .as_ref()
        .is_none_or(|p| req.access.may_see_project_source(p))
    {
        behind_warning(req.home, &caller)?
    } else {
        None
    };
    let mut reading = if req.closure {
        _closure::closure(&reader, req, &requested, warning)?
    } else {
        plain(&reader, req, &requested, warning)?
    };
    if req.access.may_see_global_sources() && !dropped.is_empty() {
        reading.text = format!("{}\n{}", entry_warnings(&dropped).join("\n"), reading.text);
    }
    tracing::debug!(
        event = "docs_get_completed",
        requested = req.ids.len(),
        closure = req.closure,
        unresolved = reading.unresolved,
        duration_ms = elapsed_ms(started),
    );
    Ok(reading)
}

fn dedup(ids: &[String]) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    ids.iter()
        .map(String::as_str)
        .filter(|id| seen.insert(*id))
        .collect()
}

fn plain<'i>(
    reader: &Reader<'i>,
    req: &GetRequest<'_>,
    requested: &[&'i IndexEntry],
    warning: Option<String>,
) -> Result<Reading, DocsError> {
    let roots: Vec<Loaded<'_>> = requested
        .iter()
        .map(|e| reader.load(e))
        .collect::<Result<_, _>>()?;
    let denied: Vec<String> = roots
        .iter()
        .filter_map(|loaded| {
            let View::Visible { version, .. } = loaded.snippet.view(reader.lens) else {
                return None;
            };
            (!reader
                .access
                .admits_version(loaded.entry, version.frontmatter().visibility))
            .then(|| loaded.entry.id.as_str().to_owned())
        })
        .collect();
    if !denied.is_empty() {
        return Err(DocsError::UnknownIds {
            ids: denied,
            nothing_published: false,
        });
    }
    let graph = reader.follow(&roots, Strictness::List)?;
    let lens = req
        .target
        .map_or_else(String::new, |slug| format!(" --target {slug}"));
    let mut out = vec![format!("# instrukt docs get{lens}: {}", req.ids.join(" "))];
    let not_loaded = graph.names(Strictness::List);
    if !not_loaded.is_empty() {
        out.push(format!(
            "# Required reads (not loaded) that must have been read at least once: {}",
            not_loaded.join(", ")
        ));
    }
    out.extend(warning);
    let mut unresolved = false;
    for loaded in &roots {
        out.push(String::new());
        let (block, failed) = reader.render(loaded)?;
        out.push(block);
        unresolved |= failed;
    }
    let delivered_ids = roots
        .iter()
        .map(|loaded| loaded.entry.id.as_str().to_owned())
        .collect();
    Ok(Reading {
        text: finish(out),
        unresolved,
        delivered_ids,
    })
}

/// The `docs get --domain` reading: the domain's position index rendered
/// as publication renders that domain's group, every body through the
/// read pipeline.
pub fn get_domain(req: &DomainRequest<'_>) -> Result<Reading, DocsError> {
    let started = Instant::now();
    let caller = Caller::of(req.cwd)?;
    let (index, dropped) = readable_index(req.home)?;
    let index = index.unwrap_or_default();
    let owners = position_owners(req.home)?;
    let valid = valid_domains(&index, &owners, &req.access);
    // One name given, so a successful resolution holds exactly one domain.
    let Some(domain) = named_domains(&[req.domain.to_owned()], &valid)?
        .into_iter()
        .next()
    else {
        return Err(DocsError::UnknownDomains {
            unknown: vec![req.domain.to_owned()],
            valid: valid.iter().cloned().collect(),
        });
    };
    let configuration = Configuration::load(req.home, caller.repo_root.as_deref())?;
    let reader = Reader {
        home: req.home,
        index: &index,
        values: Values::read(&configuration, req.env),
        lens: Lens::Current,
        target: None,
        access: &req.access,
    };
    let mut out = vec![format!("# instrukt docs get --domain {domain}")];
    if req.access.may_see_global_sources() {
        out.extend(entry_warnings(&dropped));
    }
    let warning = if caller
        .project
        .as_ref()
        .is_none_or(|p| req.access.may_see_project_source(p))
    {
        behind_warning(req.home, &caller)?
    } else {
        None
    };
    let units = crate::publication::HomeUnitResolver::new(req.home, &index);
    let Some(selection) = units.index(&domain).map_err(unit_error)? else {
        out.push(format!(
            "# The domain `{domain}` has no {INDEX_FILE}: list its snippets with \
             `instrukt docs index --domain {domain}`."
        ));
        out.extend(warning);
        return Ok(Reading {
            text: finish(out),
            unresolved: false,
            delivered_ids: Vec::new(),
        });
    };
    let mut expansion = Expansion::default();
    reader.expand(selection.expanded(), &mut expansion)?;
    let mut unresolved = false;
    let mut in_full = Vec::new();
    let mut held_units = false;
    let mut unit_findings = BTreeSet::new();
    for loaded in &expansion.order {
        let View::Visible { version, .. } = loaded.snippet.view(Lens::Current) else {
            continue;
        };
        let rendered = match units.read(&domain, &loaded.entry.id).map_err(unit_error)? {
            crate::publication::DomainUnit::Held(body) => {
                held_units = true;
                super::render_unit_body(&body, &reader.context(loaded))?
            }
            crate::publication::DomainUnit::Prose => {
                version.render(Lens::Current, &reader.context(loaded))?
            }
            crate::publication::DomainUnit::Fallback(findings) => {
                unit_findings.extend(findings);
                version.render(Lens::Current, &reader.context(loaded))?
            }
        };
        unresolved |= !rendered.config_refusals.is_empty();
        in_full.push(InFull {
            id: loaded.entry.id.clone(),
            position: position_name(&loaded.entry.id),
            body: rendered.text,
            trigger: trigger_of(loaded.entry).map(str::to_owned),
        });
    }
    let mut listed = Vec::new();
    for id in selection.listed() {
        match index.snippets.iter().find(|e| &e.id == id) {
            Some(entry) if !req.access.admits(entry) => {}
            Some(entry) if entry.delivered_by.is_empty() => listed.push(listing(entry)),
            Some(_) => expansion.left_out.push(format!("{id} (pending)")),
            None => expansion
                .left_out
                .push(format!("{id} (names no published snippet)")),
        }
    }
    let mut triggered: Vec<Listing> = index
        .snippets
        .iter()
        .filter(|e| {
            e.scope == IndexScope::Global
                && e.domain == domain.as_str()
                && e.delivered_by.is_empty()
                && req.access.admits(e)
                && trigger_of(e).is_some()
        })
        .map(listing)
        .collect();
    triggered.sort_by(|a, b| a.id.cmp(&b.id));
    if !expansion.left_out.is_empty() {
        out.push(format!(
            "# Required reads left out: {}",
            expansion.left_out.join(", ")
        ));
    }
    out.extend(warning);
    out.extend(
        unit_findings
            .into_iter()
            .map(|finding| format!("# WARNING: {finding}")),
    );
    out.push(String::new());
    if held_units {
        out.push(
            crate::publication::unit_legend()
                .map_err(|error| DocsError::UnitResolution(Box::new(error)))?,
        );
        out.push(String::new());
    }
    let delivered_ids: Vec<String> = in_full
        .iter()
        .map(|entry| entry.id.as_str().to_owned())
        .collect();
    let section = Selection {
        position: domain.as_str().to_owned(),
        in_full: in_full
            .into_iter()
            .map(super::_selection::Entry::InFull)
            .collect(),
        references: Vec::new(),
        listed,
        triggered,
    }
    .render();
    out.push(section.trim_end().to_owned());
    if let Some(configured) =
        super::_selection::responsibilities(index.snippets.iter().filter(|entry| {
            entry.scope == IndexScope::Global
                && entry.domain == domain.as_str()
                && req.access.admits(entry)
        }))
    {
        out.push(String::new());
        out.push(configured);
    }
    tracing::debug!(
        event = "docs_get_domain_completed",
        domain = %domain,
        in_full = expansion.order.len(),
        left_out = expansion.left_out.len(),
        unresolved,
        duration_ms = elapsed_ms(started),
    );
    Ok(Reading {
        text: finish(out),
        unresolved,
        delivered_ids,
    })
}

/// The name of the position a snippet belongs to: its domain, or
/// `project`.
fn position_name(id: &SnippetId) -> String {
    id.domain()
        .map_or_else(|| "project".to_owned(), |d| d.as_str().to_owned())
}

/// A delivered procedure's non-empty `activation_trigger`.
fn trigger_of(entry: &IndexEntry) -> Option<&str> {
    (Taxonomy::from_dir(&entry.taxonomy) == Some(Taxonomy::Procedure))
        .then_some(entry.activation_trigger.as_deref())
        .flatten()
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn listing(entry: &IndexEntry) -> Listing {
    Listing {
        id: entry.id.clone(),
        description: entry.description.clone(),
        trigger: trigger_of(entry).map(str::to_owned),
    }
}

/// What following required reads does with one that is pending or cannot
/// be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strictness {
    /// A plain read: everything reached is listed as not loaded.
    List,
    /// A closure of any snippet but a root procedure: such a read is left
    /// out and named.
    Skip,
    /// A closure of a procedure with root frontmatter: such a read refuses
    /// the closure.
    Refuse,
}

/// Everything required reads reached beyond the roots, each once, depth
/// first in declaration order at its first occurrence, and what a closure
/// left out.
struct Graph<'i> {
    items: Vec<Reached<'i>>,
    left_out: Vec<String>,
}

/// One required read reached.
enum Reached<'i> {
    Snippet(Box<Loaded<'i>>),
    /// A bare-domain read: in a closure, its `expanded` set follows it.
    Domain(DomainName),
    /// A reference that names nothing readable, as written.
    Unreadable(String),
}

impl Graph<'_> {
    /// Each read's name, in order: a snippet's id, a domain by its name
    /// (in a plain read, with the command that reads it), an unreadable
    /// reference as written.
    fn names(&self, strictness: Strictness) -> Vec<String> {
        self.items
            .iter()
            .map(|item| match item {
                Reached::Snippet(loaded) => loaded.entry.id.as_str().to_owned(),
                Reached::Domain(domain) if strictness == Strictness::List => {
                    format!("{domain} (`instrukt docs get --domain {domain}`)")
                }
                Reached::Domain(domain) => domain.as_str().to_owned(),
                Reached::Unreadable(raw) => raw.clone(),
            })
            .collect()
    }
}

/// What a walk of required reads has seen so far.
#[derive(Default)]
struct Walk {
    snippets: BTreeSet<SnippetId>,
    domains: BTreeSet<DomainName>,
    unreadable: BTreeSet<String>,
    left_out: Vec<String>,
}

/// A domain read's snippets in full, in traversal order, and what was left
/// out.
#[derive(Default)]
struct Expansion<'i> {
    order: Vec<Loaded<'i>>,
    seen: BTreeSet<SnippetId>,
    domains: BTreeSet<DomainName>,
    left_out: Vec<String>,
}

/// A snippet read from its file, with the repository it belongs to when
/// it is local.
struct Loaded<'i> {
    entry: &'i IndexEntry,
    snippet: Snippet,
}

impl Loaded<'_> {
    fn project(&self) -> Option<&ProjectSlug> {
        (self.entry.scope == IndexScope::Local).then_some(&self.entry.source_project)
    }
}

struct Reader<'i> {
    home: &'i Home,
    index: &'i GlobalIndex,
    values: Values<'i>,
    lens: Lens<'i>,
    target: Option<&'i TargetWorkspace>,
    access: &'i ReadAccess,
}

impl<'i> Reader<'i> {
    /// Reads the snippet `entry` indexes, with its companions.
    fn load(&self, entry: &'i IndexEntry) -> Result<Loaded<'i>, DocsError> {
        let repo_rel = entry_rel(entry)?;
        let project = (entry.scope == IndexScope::Local).then(|| entry.source_project.clone());
        let targeted = self
            .target
            .filter(|target| target.project == entry.source_project);
        let (root, on_disk, outside): (PathBuf, String, fn(PathBuf) -> DocsError) = match targeted {
            Some(target) => (target.root.clone(), repo_rel.clone(), outside_repository),
            None => (
                self.home.docs_dir(),
                entry.path.to_string_lossy().into_owned(),
                outside_home,
            ),
        };
        let as_source = repo_rel;
        let missing = || {
            if targeted.is_some() {
                DocsError::MissingLocalFile {
                    project: entry.source_project.clone(),
                    path: root.join(&on_disk),
                }
            } else {
                DocsError::MissingPublishedFile {
                    project: entry.source_project.clone(),
                    path: root.join(&on_disk),
                }
            }
        };
        let text = read_confined(&root, Path::new(&on_disk), outside)?.ok_or_else(missing)?;
        let mut sources = vec![SourceFile {
            path: as_source.clone(),
            text,
        }];
        let file = root.join(&on_disk);
        let dir = file.parent().unwrap_or(&root);
        let listing = std::fs::read_dir(dir).map_err(|source| DocsError::Read {
            path: dir.to_path_buf(),
            source,
        })?;
        let source_dir = as_source.rsplit_once('/').map_or("", |(dir, _)| dir);
        let disk_dir = on_disk.rsplit_once('/').map_or("", |(dir, _)| dir);
        for item in listing {
            let item = item.map_err(|source| DocsError::Read {
                path: dir.to_path_buf(),
                source,
            })?;
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let candidate = format!("{source_dir}/{name}");
            if !matches!(companion_shape(&candidate), Some((parent, _)) if parent == as_source) {
                continue;
            }
            let rel = format!("{disk_dir}/{name}");
            if let Some(text) = read_confined(&root, Path::new(&rel), outside)? {
                sources.push(SourceFile {
                    path: candidate,
                    text,
                });
            }
        }
        let sources = match targeted {
            Some(target) => target.sources(sources)?,
            None => sources,
        };
        let corpus = Corpus::from_sources(project, Some(self.home), sources);
        let snippet =
            corpus
                .snippet(&entry.id)
                .cloned()
                .ok_or_else(|| DocsError::IndexMismatch {
                    id: entry.id.clone(),
                    path: entry.path.clone(),
                })?;
        Ok(Loaded { entry, snippet })
    }

    /// The required reads of the version the lens reads.
    /// Exactly what rendering it reports ([`super::Rendered::required_reads`]),
    /// without resolving its configured values.
    fn reads_of(&self, loaded: &Loaded<'_>) -> Result<Vec<Reference>, DocsError> {
        let View::Visible { version, .. } = loaded.snippet.view(self.lens) else {
            return Ok(Vec::new());
        };
        _render::dependency_reads(version.body(), self.lens, &self.context(loaded))
    }

    /// The published index of the position `domain` addresses; `None` when
    /// it has none.
    fn domain_index(&self, domain: &DomainName) -> Result<Option<PositionIndex>, DocsError> {
        crate::publication::home_position_index(self.home, domain).map_err(unit_error)
    }

    /// Follows required reads from `roots`, transitively, by what each
    /// names: depth first in declaration order, each read once, at its
    /// first occurrence. A local snippet's reads reach its own project's
    /// local snippets and published snippets only.
    fn follow(&self, roots: &[Loaded<'i>], strictness: Strictness) -> Result<Graph<'i>, DocsError> {
        let mut walk = Walk {
            snippets: roots.iter().map(|l| l.entry.id.clone()).collect(),
            ..Walk::default()
        };
        let mut items = Vec::new();
        let root = roots
            .first()
            .map_or_else(String::new, |l| l.entry.id.as_str().to_owned());
        for loaded in roots {
            let reads = self.reads_of(loaded)?;
            self.visit(reads, strictness, &root, &mut walk, &mut items)?;
        }
        Ok(Graph {
            items,
            left_out: walk.left_out,
        })
    }

    fn visit(
        &self,
        reads: Vec<Reference>,
        strictness: Strictness,
        root: &str,
        walk: &mut Walk,
        items: &mut Vec<Reached<'i>>,
    ) -> Result<(), DocsError> {
        for read in reads {
            let refused = |reason: &str| DocsError::ClosureRefused {
                id: root.to_owned(),
                reason: format!("its required read `{}` {reason}", read.raw),
            };
            // What a read that cannot be followed becomes: refused, left out
            // and named, or named as not loaded.
            let mut cannot = |reason: &str, items: &mut Vec<Reached<'i>>| match strictness {
                Strictness::Refuse => Err(refused(reason)),
                Strictness::Skip => {
                    walk.left_out.push(format!("{} ({reason})", read.raw));
                    Ok(())
                }
                Strictness::List => {
                    if walk.unreadable.insert(read.raw.clone()) {
                        items.push(Reached::Unreadable(read.raw.clone()));
                    }
                    Ok(())
                }
            };
            match &read.target {
                Some(RefTarget::Snippet(id)) => {
                    if walk.snippets.contains(id) {
                        continue;
                    }
                    let Some(entry) = self.index.snippets.iter().find(|e| &e.id == id) else {
                        cannot("names no published snippet", items)?;
                        continue;
                    };
                    if !self.access.admits(entry) {
                        walk.snippets.insert(id.clone());
                        continue;
                    }
                    walk.snippets.insert(id.clone());
                    let loaded = match self.load(entry) {
                        Ok(loaded) => loaded,
                        // Only a missing file is unreadable; any other
                        // failure is the read's own error.
                        Err(
                            err @ (DocsError::MissingLocalFile { .. }
                            | DocsError::MissingPublishedFile { .. }),
                        ) => {
                            cannot(&format!("cannot be read: {err}"), items)?;
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    if let View::Visible { version, .. } = loaded.snippet.view(self.lens)
                        && !self
                            .access
                            .admits_version(entry, version.frontmatter().visibility)
                    {
                        continue;
                    }
                    if loaded.snippet.is_pending() && strictness != Strictness::List {
                        cannot("is still pending", items)?;
                        continue;
                    }
                    // A withheld snippet names no reads (`reads_of`).
                    let nested = self.reads_of(&loaded)?;
                    items.push(Reached::Snippet(Box::new(loaded)));
                    self.visit(nested, strictness, root, walk, items)?;
                }
                Some(RefTarget::Domain(domain)) => {
                    if walk.domains.contains(domain) {
                        continue;
                    }
                    if strictness == Strictness::List {
                        // Read on its own with `docs get --domain`.
                        walk.domains.insert(domain.clone());
                        items.push(Reached::Domain(domain.clone()));
                        continue;
                    }
                    let Some(selection) = self.domain_index(domain)? else {
                        cannot(&format!("names a domain without {INDEX_FILE}"), items)?;
                        continue;
                    };
                    walk.domains.insert(domain.clone());
                    items.push(Reached::Domain(domain.clone()));
                    let expanded = selection
                        .expanded()
                        .iter()
                        .map(|id| Reference {
                            raw: id.as_str().to_owned(),
                            target: Some(RefTarget::Snippet(id.clone())),
                        })
                        .collect();
                    self.visit(expanded, strictness, root, walk, items)?;
                }
                // A path reference or a malformed entry is validation's
                // finding; it names nothing a read can follow.
                None => {
                    cannot("names no snippet or domain", items)?;
                }
            }
        }
        Ok(())
    }

    /// Expands `ids` into `into` in rendering order: each snippet after its
    /// transitive required reads, each once, a bare-domain read standing
    /// for that domain's `expanded` set. A read that is pending or cannot
    /// be read is left out and named.
    fn expand(&self, ids: &[SnippetId], into: &mut Expansion<'i>) -> Result<(), DocsError> {
        for id in ids {
            if !into.seen.insert(id.clone()) {
                continue;
            }
            let Some(entry) = self.index.snippets.iter().find(|e| &e.id == id) else {
                into.left_out
                    .push(format!("{id} (names no published snippet)"));
                continue;
            };
            if !self.access.admits(entry) {
                continue;
            }
            let loaded = match self.load(entry) {
                Ok(loaded) => loaded,
                Err(
                    err @ (DocsError::MissingLocalFile { .. }
                    | DocsError::MissingPublishedFile { .. }),
                ) => {
                    into.left_out.push(format!("{id} (cannot be read: {err})"));
                    continue;
                }
                Err(err) => return Err(err),
            };
            if let View::Visible { version, .. } = loaded.snippet.view(self.lens)
                && !self
                    .access
                    .admits_version(entry, version.frontmatter().visibility)
            {
                continue;
            }
            if loaded.snippet.is_pending() {
                into.left_out.push(format!("{id} (pending)"));
                continue;
            }
            for read in self.reads_of(&loaded)? {
                match &read.target {
                    Some(RefTarget::Snippet(nested)) => {
                        self.expand(std::slice::from_ref(nested), into)?;
                    }
                    Some(RefTarget::Domain(domain)) => {
                        if !into.domains.insert(domain.clone()) {
                            continue;
                        }
                        match self.domain_index(domain)? {
                            Some(selection) => self.expand(selection.expanded(), into)?,
                            None => into.left_out.push(format!("{domain} (no {INDEX_FILE})")),
                        }
                    }
                    None => {
                        into.left_out
                            .push(format!("{} (names no snippet or domain)", read.raw));
                    }
                }
            }
            into.order.push(loaded);
        }
        Ok(())
    }

    fn context<'c>(&'c self, loaded: &'c Loaded<'_>) -> RenderContext<'c> {
        RenderContext {
            home: Some(self.home),
            values: &self.values,
            project: loaded.project(),
        }
    }

    /// Where `entry`'s snippet is authored: its file in the checkout its
    /// owner published from, or in its project.
    fn source(&self, entry: &IndexEntry) -> Result<String, DocsError> {
        if !self.access.may_see_global_sources()
            || (entry.scope == IndexScope::Local
                && !self.access.may_see_project_source(&entry.source_project))
        {
            return Ok(NOT_RECORDED.to_owned());
        }
        if let Some(target) = self.target
            && target.project == entry.source_project
        {
            let root = &target.root;
            return Ok(root.join(entry_rel(entry)?).display().to_string());
        }
        if entry.source_project.is_release_owner() {
            return Ok(match ReleaseRecord::load(self.home)? {
                Some(record) => match record.commit {
                    Some(commit) => {
                        format!("instrukt release {} ({})", record.version, commit.as_str())
                    }
                    None => format!("instrukt release {}", record.version),
                },
                None => NOT_RECORDED.to_owned(),
            });
        }
        let record = PublishedRecord::load(self.home, &entry.source_project)?;
        Ok(match (record, published_source(&entry.id)) {
            (Some(record), Some(rel)) => record.checkout.join(rel).display().to_string(),
            _ => NOT_RECORDED.to_owned(),
        })
    }

    /// One snippet's block: its header, then its body through the read
    /// pipeline, or the notice that replaces it; whether a configured value
    /// could not be resolved.
    fn render(&self, loaded: &Loaded<'_>) -> Result<(String, bool), DocsError> {
        self.render_with_unit(loaded, None)
    }

    /// Renders `loaded` with its standard metadata block and pending-change
    /// notice, substituting `unit_body` (with `@config` resolution) when given
    /// instead of the snippet's full prose.
    fn render_with_unit(
        &self,
        loaded: &Loaded<'_>,
        unit_body: Option<&str>,
    ) -> Result<(String, bool), DocsError> {
        let snippet = &loaded.snippet;
        let id = snippet.id().as_str();
        let mut block = vec![
            "---".to_owned(),
            format!("id: {id}"),
            format!("type: {}", snippet.taxonomy()),
            format!("domain: {}", snippet.domain()),
            format!(
                "scope: {}",
                match snippet.scope() {
                    Scope::Global => "global",
                    Scope::Project => "project",
                }
            ),
            format!("description: {}", loaded.entry.description),
            format!("source: {}", self.source(loaded.entry)?),
            "---".to_owned(),
        ];
        let mut failed = false;
        match snippet.view(self.lens) {
            View::Withheld { delivered_by } => {
                block.push(format!(
                    "# NOTE: This snippet is pending; its body is withheld until it is delivered \
                     by: {}.",
                    slugs(delivered_by)
                ));
                block.push(format!(
                    "# Read it as that todo will deliver it: instrukt docs get {id} --target <slug>"
                ));
            }
            View::Retired => {}
            View::Visible { version, .. } => {
                let rendered = match unit_body {
                    Some(framed) => super::render_unit_body(framed, &self.context(loaded))?,
                    None => version.render(self.lens, &self.context(loaded))?,
                };
                failed = !rendered.config_refusals.is_empty();
                block.push(rendered.text.trim_matches('\n').to_owned());
                let pending = snippet.superseded_by();
                if self.lens == Lens::Current && !pending.is_empty() {
                    block.push(String::new());
                    block.push(format!(
                        "# NOTE: This snippet has pending changes owned by: {}. The text above is \
                         the current contract.",
                        slugs(&pending)
                    ));
                    block.push(format!(
                        "# Read a todo's view of it: instrukt docs get {id} --target <slug>"
                    ));
                }
            }
        }
        Ok((block.join("\n"), failed))
    }
}

/// The source a header names when publication recorded no checkout for
/// the snippet's owner.
const NOT_RECORDED: &str = "(not recorded)";

fn unit_error(error: crate::publication::PublicationError) -> DocsError {
    match error {
        crate::publication::PublicationError::Io { path, source } => {
            DocsError::Read { path, source }
        }
        crate::publication::PublicationError::Parse { path, source } => {
            DocsError::PositionIndexInvalid { path, source }
        }
        crate::publication::PublicationError::Unconfined { path } => {
            DocsError::OutsideHome { path }
        }
        other => DocsError::UnitResolution(Box::new(other)),
    }
}

fn outside_home(path: PathBuf) -> DocsError {
    DocsError::OutsideHome { path }
}

fn outside_repository(path: PathBuf) -> DocsError {
    DocsError::OutsideRepository { path }
}

/// Checks that the entry names its own store path and project, then returns
/// its repository-relative source path for parsing and explicit target reads.
fn entry_rel(entry: &IndexEntry) -> Result<String, DocsError> {
    let parts: Option<Vec<&str>> = entry
        .path
        .components()
        .map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    let at_identity = parts.is_some_and(|p| p.join("/") == format!("{}.md", entry.id.as_str()));
    let owned = match entry.scope {
        IndexScope::Global => entry.id.domain().is_some(),
        IndexScope::Local => entry
            .id
            .as_str()
            .starts_with(&format!("project/{}/", entry.source_project)),
    };
    match published_source(&entry.id) {
        Some(rel) if at_identity && owned => Ok(rel),
        _ => Err(DocsError::IndexMismatch {
            id: entry.id.clone(),
            path: entry.path.clone(),
        }),
    }
}

/// Where the caller stands: the repository containing its working
/// directory and the project that repository declares.
struct Caller {
    repo_root: Option<PathBuf>,
    project: Option<ProjectSlug>,
}

impl Caller {
    fn of(cwd: &Path) -> Result<Self, DocsError> {
        let Some(root) = git::worktree_root(cwd)? else {
            return Ok(Self {
                repo_root: None,
                project: None,
            });
        };
        let project = crate::config::project_slug(&root)?;
        Ok(Self {
            repo_root: Some(root),
            project,
        })
    }
}

/// The warning that the caller's project has commits on main publication
/// has not published.
fn behind_warning(home: &Home, caller: &Caller) -> Result<Option<String>, DocsError> {
    let (Some(root), Some(project)) = (&caller.repo_root, &caller.project) else {
        return Ok(None);
    };
    let Some(record) = PublishedRecord::load(home, project)? else {
        return Ok(None);
    };
    let (source, main) = if home.is_development() {
        ("development HEAD", git::run(root, ["rev-parse", "HEAD"])?)
    } else {
        let branch = git::default_branch(root, "origin")?;
        let reference = format!("refs/heads/{branch}");
        (
            "main",
            git::run(
                root,
                ["for-each-ref", "--format=%(objectname)", reference.as_str()],
            )?,
        )
    };
    if main.is_empty() || main == record.commit.as_str() {
        return Ok(None);
    }
    let repair = if home.is_development() {
        "scripts/dev-instrukt sync"
    } else {
        "instrukt sync"
    };
    Ok(Some(format!(
        "# WARNING: publication is behind {source}: {source} is at {main}, the published commit is {}. \
         Run `{repair}` in this project to publish it.",
        record.commit.as_str()
    )))
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printed_reading_opens_with_its_size_in_characters() {
        let reading = Reading {
            text: "\u{e9}".repeat(42_946),
            unresolved: false,
            delivered_ids: Vec::new(),
        };
        let printed = reading.printed();
        let (opening, text) = printed.split_once('\n').unwrap();
        insta::assert_snapshot!(opening, @"# This text is 42,946 characters, which may be more than your tool shows at once. Continue once you have read all of it: the rules you have not seen apply to your work too.");
        assert_eq!(text, reading.text);
    }

    fn entry(id: &str, scope: IndexScope, path: &str) -> IndexEntry {
        IndexEntry {
            id: SnippetId::parse(id).unwrap(),
            description: String::new(),
            taxonomy: "spec".into(),
            scope,
            domain: String::new(),
            path: PathBuf::from(path),
            source_project: ProjectSlug::parse("demo").unwrap(),
            visibility: None,
            delivered_by: Vec::new(),
            superseded_by: Vec::new(),
            activation_trigger: None,
            role: None,
            subscriptions: Vec::new(),
            subscription_home: None,
            subscription_identity: Default::default(),
            subscription_attendance: Default::default(),
            required_reads: Vec::new(),
            parameters: Vec::new(),
            interruptible: false,
            default_schedule: None,
            default_catch_up: None,
            default_subscriptions: Vec::new(),
            jail: None,
            content_sha256: None,
            compressed_source_sha256: None,
            compressed_content_sha256: None,
        }
    }

    #[test]
    fn a_global_entry_is_read_only_at_its_identity_below_the_home() {
        let id = "acme/spec/a";
        let placed = entry(id, IndexScope::Global, &format!("{id}.md"));
        assert_eq!(
            entry_rel(&placed).unwrap(),
            format!("docs/domain/{}", placed.path.display())
        );
        for path in ["../../etc/passwd", "/etc/passwd", "acme/spec/b.md"] {
            assert!(
                matches!(
                    entry_rel(&entry(id, IndexScope::Global, path)),
                    Err(DocsError::IndexMismatch { .. })
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn a_project_entry_is_read_only_at_its_identity_and_owned_project() {
        let id = "project/demo/spec/feature/a";
        let placed = entry(id, IndexScope::Local, &format!("{id}.md"));
        assert_eq!(
            entry_rel(&placed).unwrap(),
            "docs/project/spec/feature/a.md"
        );
        for path in [
            "docs/project/spec/feature/a.md",
            "/work/demo/docs/project/spec/feature/a.md",
            "project/demo/spec/feature/b.md",
        ] {
            assert!(matches!(
                entry_rel(&entry(id, IndexScope::Local, path)),
                Err(DocsError::IndexMismatch { .. })
            ));
        }
        let other = entry(
            "project/other/spec/a",
            IndexScope::Local,
            "project/other/spec/a.md",
        );
        assert!(matches!(
            entry_rel(&other),
            Err(DocsError::IndexMismatch { .. })
        ));
    }

    #[test]
    fn public_only_access_admits_strictly_public_and_suppresses_all_sources() {
        let mut own_local = entry(
            "project/company-acme/policy/p",
            IndexScope::Local,
            "project/company-acme/policy/p.md",
        );
        own_local.source_project = ProjectSlug::parse("company-acme").unwrap();
        let mut global = entry("help/policy/g", IndexScope::Global, "help/policy/g.md");
        global.source_project = ProjectSlug::parse("instrukt").unwrap();

        let access = ReadAccess::PublicOnly;
        assert!(!access.admits_version(&own_local, Visibility::Local));
        assert!(!access.admits_version(&own_local, Visibility::Internal));
        assert!(access.admits_version(&own_local, Visibility::Public));
        assert!(!access.admits_version(&global, Visibility::Local));
        assert!(!access.admits_version(&global, Visibility::Internal));
        assert!(access.admits_version(&global, Visibility::Public));
        assert!(!access.may_see_project_source(&own_local.source_project));
        assert!(!access.may_see_global_sources());
    }
}
