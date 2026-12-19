//! Where a sync reads from: the project the caller stands in, its primary
//! worktree, its canonical main and the committed files of that commit.
//!
//! A sync never reads the working tree's documentation: every file it
//! publishes comes from the commit canonical main points at, read through
//! git's object store. The repository's committed entrypoints are rendered
//! from one view of the repository — a commit, or the working tree — read
//! as the same [`Committed`] file map.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::{_company_base, PublicationError};
use crate::config::{self, COMPANY_DOCUMENT, CONFIG_FILE_NAME};
use crate::docs::SourceFile;
use crate::fsx::atomic_write;
use crate::git;
use crate::ids::{CommitSha, ProjectSlug};

/// The mode git records a symbolic link with.
const LINK_MODE: &str = "120000";

/// The file instrukt renders, and the file Codex reads in its place.
const ENTRYPOINT_FILE_NAMES: [&str; 2] = ["AGENTS.md", "AGENTS.override.md"];

/// What a view holds at the place of an entry index
/// (`project/instrukt/spec/feature/publication/agent-entrypoints`, "One
/// file, at the root").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryIndex<'a> {
    /// No file there, and no link at or above it.
    Absent,
    /// The index's bytes.
    Present(&'a [u8]),
    /// The index is, or lies behind, a symbolic link: nothing is read.
    Linked,
}

/// The root `instrukt.yaml` of the working tree at `root` as a view of it
/// holds it: its bytes when it is a regular file; `None` when it is absent or
/// a symbolic link, through which nothing is read.
pub(super) fn root_document_on_disk(root: &Path) -> Result<Option<Vec<u8>>, std::io::Error> {
    let path = root.join(CONFIG_FILE_NAME);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => std::fs::read(&path).map(Some),
        Ok(_) => Ok(None),
        Err(err) if gone(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The project a sync publishes.
#[derive(Debug, Clone)]
pub(super) struct Project {
    pub slug: ProjectSlug,
    /// The root of the worktree the caller stands in.
    pub worktree: PathBuf,
    /// The project's primary worktree, canonical.
    pub primary: PathBuf,
}

/// Finds the project the caller in `cwd` stands in. A directory outside a
/// repository, without a project layer or with a layer declaring no slug,
/// is refused.
pub(super) fn locate(cwd: &Path) -> Result<Project, PublicationError> {
    let worktree = git::worktree_root(cwd)?.ok_or_else(|| PublicationError::NotInRepository {
        dir: cwd.to_path_buf(),
    })?;
    let layer = worktree.join(CONFIG_FILE_NAME);
    let slug = match config::project_slug(&worktree)? {
        Some(slug) => slug,
        None if layer.is_file() => return Err(PublicationError::NoProjectSlug { path: layer }),
        None => return Err(PublicationError::NoProjectLayer { path: layer }),
    };
    let primary = primary_worktree(&worktree)?;
    Ok(Project {
        slug,
        worktree,
        primary,
    })
}

/// The first worktree git lists: the repository's primary worktree.
fn primary_worktree(worktree: &Path) -> Result<PathBuf, PublicationError> {
    let listing = git::run(worktree, ["worktree", "list", "--porcelain"])?;
    let path = listing
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .ok_or_else(|| PublicationError::NoPrimaryWorktree {
            dir: worktree.to_path_buf(),
        })?;
    PathBuf::from(path)
        .canonicalize()
        .map_err(|source| PublicationError::Io {
            path: PathBuf::from(path),
            source,
        })
}

/// The default branch and the commit it stands at in the primary worktree.
/// The branch is `git::default_branch` through `origin`, the one rule for
/// "main" every context shares.
pub(super) fn canonical_main(primary: &Path) -> Result<(String, CommitSha), PublicationError> {
    let branch = git::default_branch(primary, "origin")?;
    if branch.is_empty() {
        return Err(PublicationError::NoDefaultBranch {
            dir: primary.to_path_buf(),
        });
    }
    let reference = format!("refs/heads/{branch}");
    let sha = git::run(
        primary,
        ["for-each-ref", "--format=%(objectname)", reference.as_str()],
    )?;
    let sha = sha.trim();
    if sha.is_empty() {
        return Err(PublicationError::MainHasNoCommit {
            dir: primary.to_path_buf(),
            branch,
        });
    }
    let commit = CommitSha::parse(sha).map_err(|_| PublicationError::MainHasNoCommit {
        dir: primary.to_path_buf(),
        branch: branch.clone(),
    })?;
    Ok((branch, commit))
}

/// The ordinary files of one view of a repository that publication reads:
/// admitted files below `docs/`, the root `instrukt.yaml`, and admitted
/// `AGENTS.md` and `AGENTS.override.md` files. Regular files only; symbolic
/// links and submodules are never followed. An admitted link is recorded by its
/// path and nothing is read through it, itself or a folder above a file,
/// so what names a file through one can say so.
#[derive(Debug, Clone, Default)]
pub(super) struct Committed {
    files: BTreeMap<String, Vec<u8>>,
    links: BTreeSet<String>,
}

pub(super) struct ReadIssue {
    pub path: String,
    pub reason: String,
}

enum ReadIssues<'a> {
    Refuse,
    Collect(&'a mut Vec<ReadIssue>),
}

impl ReadIssues<'_> {
    fn note(&mut self, path: &str, error: PublicationError) -> Result<(), PublicationError> {
        match self {
            Self::Refuse => Err(error),
            Self::Collect(issues) => {
                issues.push(ReadIssue {
                    path: path.to_owned(),
                    reason: error.to_string(),
                });
                Ok(())
            }
        }
    }
}

impl Committed {
    /// Skill inputs plus output state — the skills folder, the catalog and
    /// each earlier rendering's manifest whose version an entry carries
    /// forward — with ignored source links still confined.
    pub(super) fn working_tree_skills(root: &Path) -> Result<Self, PublicationError> {
        let mut tree = Self::working_tree_places(
            root,
            Places {
                folder: super::_plugin::SKILLS,
                files: &[super::_plugin::CATALOG],
                earlier_manifests: true,
            },
        )?;
        for boundary in [CONFIG_FILE_NAME, COMPANY_DOCUMENT, "docs"] {
            let above = links_at_or_above(root, boundary)?;
            if above.is_empty() {
                tree.links.extend(links_inside(root, boundary)?);
            }
            tree.links.extend(above);
        }
        Ok(tree)
    }
    /// Reads the files of `commit` in the repository at `repo`.
    pub(super) fn read(repo: &Path, commit: &CommitSha) -> Result<Self, PublicationError> {
        let listing = git::run_bytes(
            repo,
            ["ls-tree", "-r", "-z", "--full-tree", commit.as_str()],
        )?;
        let mut wanted: Vec<(String, String)> = Vec::new();
        let mut links = BTreeSet::new();
        for record in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let record = String::from_utf8_lossy(record);
            let Some((meta, path)) = record.split_once('\t') else {
                continue;
            };
            let mut meta = meta.split(' ');
            let (Some(mode), Some(kind), Some(object)) = (meta.next(), meta.next(), meta.next())
            else {
                continue;
            };
            if kind == "blob" && mode == LINK_MODE && ordinary_source(path) {
                links.insert(path.to_owned());
            }
            if kind != "blob" || !matches!(mode, "100644" | "100755") || !is_read(path) {
                continue;
            }
            wanted.push((object.to_owned(), path.to_owned()));
        }
        Ok(Self {
            links,
            ..Self::of_objects(repo, wanted)?
        })
    }

    /// Reads the files of the index a commit is being made from in the
    /// repository at `repo`: `index` (git's `GIT_INDEX_FILE` for the run),
    /// or the repository's own index when `None`. Stage-0 regular files
    /// only, as [`Committed::read`] reads a commit.
    pub(super) fn read_index(repo: &Path, index: Option<&Path>) -> Result<Self, PublicationError> {
        let listing = git::run_on_index(repo, index, ["ls-files", "--stage", "-z"], b"")?;
        let mut wanted: Vec<(String, String)> = Vec::new();
        let mut links = BTreeSet::new();
        for record in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let record = String::from_utf8_lossy(record);
            // `<mode> <object> <stage>\t<path>`.
            let Some((meta, path)) = record.split_once('\t') else {
                continue;
            };
            let mut meta = meta.split(' ');
            let (Some(mode), Some(object), Some(stage)) = (meta.next(), meta.next(), meta.next())
            else {
                continue;
            };
            if stage == "0" && mode == LINK_MODE && ordinary_source(path) {
                links.insert(path.to_owned());
            }
            if stage != "0" || !matches!(mode, "100644" | "100755") || !is_read(path) {
                continue;
            }
            wanted.push((object.to_owned(), path.to_owned()));
        }
        Ok(Self {
            links,
            ..Self::of_objects(repo, wanted)?
        })
    }

    /// The blobs `wanted` names, `(object, path)`, read through one
    /// `cat-file --batch` in the repository at `repo`.
    fn of_objects(repo: &Path, wanted: Vec<(String, String)>) -> Result<Self, PublicationError> {
        let input: String = wanted
            .iter()
            .map(|(object, _)| format!("{object}\n"))
            .collect();
        let output = if wanted.is_empty() {
            Vec::new()
        } else {
            git::run_with_input(repo, ["cat-file", "--batch"], input.as_bytes())?
        };
        let mut files = BTreeMap::new();
        let mut rest = output.as_slice();
        for (object, path) in wanted {
            let (contents, after) =
                git::next_batch_blob(rest).ok_or_else(|| PublicationError::UnreadableObject {
                    object: object.clone(),
                    path: path.clone(),
                })?;
            files.insert(path, contents.to_vec());
            rest = after;
        }
        Ok(Self {
            files,
            links: BTreeSet::new(),
        })
    }

    /// The admitted files of the working tree whose root is `root`: in a git
    /// working tree, the tracked files and the untracked ones git does not
    /// ignore, with the root `instrukt.yaml` and every `AGENTS.md` and
    /// `AGENTS.override.md` read whether ignored or not; elsewhere every
    /// file below `root`.
    pub(super) fn working_tree(root: &Path) -> Result<Self, PublicationError> {
        Self::working_tree_with(root, None, &mut ReadIssues::Refuse, is_read)
    }

    /// The files of the working tree whose root is `root`, as
    /// [`Committed::working_tree`] reads them, and with `places` also the
    /// files of its folder and its file, by the same rule: tracked files
    /// and untracked ones git does not ignore, regular files only. For
    /// those two places every symbolic link the file system holds at or
    /// above them, and anywhere inside the folder, is recorded, whether git
    /// ignores it or not, so nothing is ever read or written through one.
    pub(super) fn working_tree_places(
        root: &Path,
        places: Places<'_>,
    ) -> Result<Self, PublicationError> {
        Self::working_tree_with(root, Some(places), &mut ReadIssues::Refuse, is_read)
    }

    /// A checkout view that also records ignored links on every budget input
    /// surface, without following any of them.
    pub(super) fn working_tree_confined_docs(
        root: &Path,
    ) -> Result<(Self, Vec<ReadIssue>), PublicationError> {
        let above = links_at_or_above(root, "docs/system")?;
        if above.is_empty() && !root.join("docs/system").is_dir() {
            return Ok((Self::default(), Vec::new()));
        }
        let mut failures = Vec::new();
        let mut issues = ReadIssues::Collect(&mut failures);
        let mut view = Self::working_tree_with(root, None, &mut issues, is_budget_read)?;
        for relative in [
            CONFIG_FILE_NAME,
            "docs",
            "docs/system",
            "docs/domain",
            super::_units::PLACE,
        ] {
            match links_at_or_above(root, relative) {
                Ok(above) => {
                    if above.is_empty() {
                        match links_inside(root, relative) {
                            Ok(links) => view.links.extend(links),
                            Err(error) => issues.note(relative, error)?,
                        }
                    }
                    view.links.extend(above);
                }
                Err(error) => issues.note(relative, error)?,
            }
        }
        Ok((view, failures))
    }

    fn working_tree_with(
        root: &Path,
        places: Option<Places<'_>>,
        issues: &mut ReadIssues<'_>,
        source: fn(&str) -> bool,
    ) -> Result<Self, PublicationError> {
        let read = |path: &str| source(path) || places.is_some_and(|places| places.holds(path));
        let mut paths: BTreeSet<String> = BTreeSet::new();
        if git::worktree_root(root)?.is_some() {
            let listed = |args: &[&str]| -> Result<Vec<String>, PublicationError> {
                let mut all = vec!["ls-files", "-z", "--cached", "--others"];
                all.extend_from_slice(args);
                let bytes = git::run_bytes(root, all)?;
                Ok(bytes
                    .split(|b| *b == 0)
                    .filter(|p| !p.is_empty())
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect())
            };
            paths.extend(listed(&["--exclude-standard"])?);
            let mut entrypoints = vec!["--"];
            let patterns: Vec<String> = ENTRYPOINT_FILE_NAMES
                .iter()
                .flat_map(|name| [(*name).to_owned(), format!("*/{name}")])
                .collect();
            entrypoints.extend(patterns.iter().map(String::as_str));
            paths.extend(listed(&entrypoints)?);
            paths.insert(CONFIG_FILE_NAME.to_owned());
            paths.insert(COMPANY_DOCUMENT.to_owned());
        } else {
            for entry in walkdir::WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_entry(|entry| {
                    entry.file_name() != ".git" && ordinary_entry(root, entry.path())
                })
            {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        let path = error.path().unwrap_or(root).to_path_buf();
                        let relative = path
                            .strip_prefix(root)
                            .unwrap_or(&path)
                            .display()
                            .to_string();
                        issues.note(
                            &relative,
                            PublicationError::Io {
                                path,
                                source: error.into(),
                            },
                        )?;
                        continue;
                    }
                };
                if let Ok(rel) = entry.path().strip_prefix(root)
                    && let Some(rel) = rel.to_str()
                {
                    paths.insert(rel.replace(std::path::MAIN_SEPARATOR, "/"));
                }
            }
        }
        let mut files = BTreeMap::new();
        let mut links = BTreeSet::new();
        for path in paths {
            if !ordinary_source(&path) {
                continue;
            }
            // A link is recorded wherever it stands, a linked `docs` folder
            // included, so a read through it can say so.
            if !read(&path) {
                // The walk outside git lists the root itself, as an empty path.
                let linked = safe_relative(&path).is_ok_and(|relative| {
                    !path.is_empty()
                        && std::fs::symlink_metadata(root.join(relative))
                            .is_ok_and(|meta| meta.file_type().is_symlink())
                });
                if linked {
                    links.insert(path);
                }
                continue;
            }
            match linked_folder(root, &path) {
                Ok(Some(link)) => {
                    links.insert(link);
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    issues.note(&path, error)?;
                    continue;
                }
            }
            let full = root.join(safe_relative(&path)?);
            match std::fs::symlink_metadata(&full) {
                Ok(meta) if meta.is_file() => {}
                Ok(meta) if meta.file_type().is_symlink() => {
                    links.insert(path);
                    continue;
                }
                Ok(_) => continue,
                Err(err) if gone(&err) => continue,
                Err(source) => {
                    issues.note(&path, PublicationError::Io { path: full, source })?;
                    continue;
                }
            }
            match std::fs::read(&full) {
                Ok(bytes) => {
                    files.insert(path, bytes);
                }
                Err(source) => issues.note(&path, PublicationError::Io { path: full, source })?,
            }
        }
        // The place for units is read only where no link stands at, above
        // or inside it, whether git ignores the link or not.
        match links_at_or_above(root, super::_units::PLACE) {
            Ok(above) => {
                if above.is_empty() {
                    match links_inside(root, super::_units::PLACE) {
                        Ok(found) => links.extend(found),
                        Err(error) => issues.note(super::_units::PLACE, error)?,
                    }
                }
                links.extend(above);
            }
            Err(error) => issues.note(super::_units::PLACE, error)?,
        }
        if let Some(places) = places {
            for file in places.files {
                links.extend(links_at_or_above(root, file)?);
            }
            let above = links_at_or_above(root, places.folder)?;
            // Behind a link nothing is looked at, so the folder is walked
            // only when no link stands at or above it.
            if above.is_empty() {
                links.extend(links_inside(root, places.folder)?);
            }
            links.extend(above);
        }
        Ok(Self { files, links })
    }

    /// An in-memory committed tree built from canonical repository-relative
    /// `(path, bytes)` pairs (used for release-carried platform docs).
    pub(super) fn from_files(files: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            files,
            links: BTreeSet::new(),
        }
    }

    /// A view holding exactly `files`, by repository-relative path.
    #[cfg(test)]
    pub(super) fn of(files: &[(&str, &str)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
                .collect(),
            links: BTreeSet::new(),
        }
    }

    /// This view with a symbolic link recorded at `path`.
    #[cfg(test)]
    pub(super) fn with_link(mut self, path: &str) -> Self {
        self.links.insert(path.to_owned());
        self
    }

    pub(super) fn file(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// What the view holds at `path`, the place of an entry index: no file
    /// and no link at or above it, its bytes, or a link at or above it,
    /// through which nothing is read.
    pub(super) fn entry_index(&self, path: &str) -> EntryIndex<'_> {
        if self.is_link(path) {
            EntryIndex::Linked
        } else {
            self.file(path)
                .map_or(EntryIndex::Absent, EntryIndex::Present)
        }
    }

    /// Every symbolic link the view records, by repository-relative path.
    pub(super) fn links(&self) -> impl Iterator<Item = &str> + '_ {
        self.links.iter().map(String::as_str)
    }

    /// Whether `path`, or a folder above it, is a symbolic link, through
    /// which the view reads nothing.
    pub(super) fn is_link(&self, path: &str) -> bool {
        let mut prefix = path;
        loop {
            if self.links.contains(prefix) {
                return true;
            }
            match prefix.rsplit_once('/') {
                Some((parent, _)) => prefix = parent,
                None => return false,
            }
        }
    }

    /// The files below `prefix` (which ends with `/`), with their paths
    /// relative to it.
    pub(super) fn below<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a [u8])> + 'a {
        self.files
            .range(prefix.to_owned()..)
            .take_while(move |(path, _)| path.starts_with(prefix))
            .filter_map(move |(path, bytes)| Some((path.strip_prefix(prefix)?, bytes.as_slice())))
    }

    /// The Markdown files below `docs/`, as the docs model reads them.
    pub(super) fn doc_sources(&self) -> Vec<SourceFile> {
        self.below("docs/")
            .filter(|(rel, _)| rel.ends_with(".md"))
            .map(|(rel, bytes)| SourceFile {
                path: format!("docs/{rel}"),
                text: String::from_utf8_lossy(bytes).into_owned(),
            })
            .collect()
    }

    /// Every `AGENTS.md` of the view, by repository-relative path, with
    /// its bytes.
    pub(super) fn entrypoints(&self) -> impl Iterator<Item = (&str, &[u8])> + '_ {
        self.files
            .iter()
            .filter(|(path, _)| path.rsplit('/').next() == Some(ENTRYPOINT_FILE_NAMES[0]))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// Writes every file below `dir`, which is empty and owned by the
    /// caller.
    pub(super) fn materialize(&self, dir: &Path) -> Result<(), PublicationError> {
        for (path, bytes) in &self.files {
            let target = dir.join(safe_relative(path)?);
            atomic_write(&target, bytes)?;
        }
        Ok(())
    }
}

/// One folder and some files of a working tree, by repository-relative
/// path, that a view holds beside what publication reads
/// ([`Committed::working_tree_places`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Places<'a> {
    /// The folder, without a trailing `/`.
    pub folder: &'a str,
    pub files: &'a [&'a str],
    /// Whether every earlier rendering's plugin manifest is read too.
    pub earlier_manifests: bool,
}

impl Places<'_> {
    /// Whether `path` is one of the files, an earlier rendering's manifest
    /// where those are read, or lies inside the folder.
    fn holds(&self, path: &str) -> bool {
        self.files.contains(&path)
            || (self.earlier_manifests && super::_plugin::is_earlier_manifest(path))
            || path
                .strip_prefix(self.folder)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Each symbolic link at `place` or at a folder above it below `root`, by
/// its repository-relative path.
fn links_at_or_above(root: &Path, place: &str) -> Result<Vec<String>, PublicationError> {
    let mut links = Vec::new();
    let mut prefix = String::new();
    for part in place.split('/') {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        let full = root.join(safe_relative(&prefix)?);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => {
                links.push(prefix.clone());
                // Nothing below a link is looked at through it.
                break;
            }
            Ok(_) => {}
            Err(err) if gone(&err) => break,
            Err(source) => return Err(PublicationError::Io { path: full, source }),
        }
    }
    Ok(links)
}

fn is_budget_read(path: &str) -> bool {
    ordinary_source(path)
        && (path == CONFIG_FILE_NAME
            || path.starts_with("docs/system/")
            || path.starts_with("docs/domain/")
            || path.starts_with("docs/_compressed/system/")
            || path.starts_with("docs/_compressed/domain/"))
}

/// Each admitted symbolic link inside `folder`, by repository-relative path;
/// none when the folder is absent or is itself no folder.
fn links_inside(root: &Path, folder: &str) -> Result<Vec<String>, PublicationError> {
    let dir = root.join(safe_relative(folder)?);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(Vec::new()),
        Err(err) if gone(&err) => return Ok(Vec::new()),
        Err(source) => return Err(PublicationError::Io { path: dir, source }),
    }
    let mut links = Vec::new();
    for entry in walkdir::WalkDir::new(&dir)
        .follow_links(false)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| ordinary_entry(root, entry.path()))
    {
        let entry = entry.map_err(|err| PublicationError::Io {
            path: err.path().unwrap_or(&dir).to_path_buf(),
            source: err.into(),
        })?;
        if entry.file_type().is_symlink()
            && let Ok(rel) = entry.path().strip_prefix(root)
            && let Some(rel) = rel.to_str()
        {
            links.push(rel.replace(std::path::MAIN_SEPARATOR, "/"));
        }
    }
    Ok(links)
}

/// `path` as a relative path of normal components; anything else is
/// refused rather than written outside its root.
/// The first folder above `path` below `root` that is a symbolic link, by
/// its repository-relative path.
fn linked_folder(root: &Path, path: &str) -> Result<Option<String>, PublicationError> {
    let mut folder = String::new();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        if !folder.is_empty() {
            folder.push('/');
        }
        folder.push_str(part);
        let full = root.join(safe_relative(&folder)?);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(Some(folder)),
            Ok(_) => {}
            Err(err) if gone(&err) => return Ok(None),
            Err(source) => return Err(PublicationError::Io { path: full, source }),
        }
    }
    Ok(None)
}

/// Whether `err`, from looking at a path in the working tree, says nothing
/// stands there: the path is missing, or a folder on the way to it is now a
/// file, as when a folder git still lists was replaced by a document.
fn gone(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

pub(super) fn safe_relative(path: &str) -> Result<PathBuf, PublicationError> {
    let rel = PathBuf::from(path);
    if path.is_empty()
        || !rel
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(PublicationError::UnsafePath {
            path: path.to_owned(),
        });
    }
    Ok(rel)
}

fn is_read(path: &str) -> bool {
    ordinary_source(path)
        && (path == CONFIG_FILE_NAME
            || path == COMPANY_DOCUMENT
            || path.starts_with("docs/")
            || path
                .rsplit('/')
                .next()
                .is_some_and(|name| ENTRYPOINT_FILE_NAMES.contains(&name)))
}

/// Release-only company knowledge is supplied by its explicit compiler source.
fn ordinary_source(path: &str) -> bool {
    ![_company_base::ROOT, _company_base::UNIT_ROOT]
        .iter()
        .any(|root| {
            path == *root
                || path
                    .strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

pub(super) fn ordinary_entry(root: &Path, path: &Path) -> bool {
    ordinary_source(
        &path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_above_the_folder_is_recorded_and_nothing_behind_it_is_walked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(outside.join("acme/inner")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), outside.join("acme/inner/x"))
            .unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("plugins")).unwrap();
        let tree = Committed::working_tree_places(
            &root,
            Places {
                folder: "plugins/acme",
                files: &[".claude-plugin/marketplace.json"],
                earlier_manifests: false,
            },
        )
        .unwrap();
        let links: Vec<&str> = tree.links().collect();
        assert_eq!(links, ["plugins"]);
    }

    #[test]
    fn a_git_ignored_link_inside_the_place_for_units_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("docs/_compressed")).unwrap();
        crate::git::run(&root, ["init", "-q"]).unwrap();
        std::fs::write(root.join(".gitignore"), "docs/_compressed/system\n").unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("docs/_compressed/system")).unwrap();
        let tree = Committed::working_tree(&root).unwrap();
        let links: Vec<&str> = tree.links().collect();
        assert_eq!(links, ["docs/_compressed/system"]);
    }

    #[test]
    fn a_git_ignored_company_yaml_symlink_is_confined_in_working_tree_and_skills() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let outside = dir.path().join("secret.yaml");
        std::fs::write(&outside, "schema_version: 8\ncompany: acme\n").unwrap();
        std::fs::create_dir_all(&root).unwrap();
        crate::git::run(&root, ["init", "-q"]).unwrap();
        std::fs::write(root.join(".gitignore"), "/company.yaml\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join(COMPANY_DOCUMENT)).unwrap();

        let tree = Committed::working_tree(&root).unwrap();
        assert!(tree.is_link(COMPANY_DOCUMENT));
        assert!(tree.file(COMPANY_DOCUMENT).is_none());

        let skills_tree = Committed::working_tree_skills(&root).unwrap();
        assert!(skills_tree.is_link(COMPANY_DOCUMENT));
        assert!(skills_tree.file(COMPANY_DOCUMENT).is_none());
    }

    #[test]
    fn paths_leaving_their_root_are_refused() {
        for path in ["../x", "/abs", "a/../b", "", "./a"] {
            assert!(safe_relative(path).is_err(), "{path}");
        }
        assert!(safe_relative("docs/system/a.md").is_ok());
    }
}
