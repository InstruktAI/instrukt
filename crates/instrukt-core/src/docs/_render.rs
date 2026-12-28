//! Rendering: the read pipeline's text steps, shared by `docs get` and by
//! publication's compilation.
//!
//! One rendering takes a text through, in order: the frontmatter strip, the
//! planned lens, the `@config` configured values and the `Required reads`
//! strip; reference links are reduced to their ids
//! (`project/instrukt/spec/feature/docs/progressive-retrieval`, read
//! pipeline). The lens goes before `@config`, so hidden content is never
//! resolved. Nothing runs a command or includes a file: a leftover `@exec`
//! or `@include` stays inert text.
//!
//! The two callers differ in how a configured value resolves and what a
//! refusal means; both are the [`RenderContext`].

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use super::_corpus::{Lens, Version, required_reads_section};
use super::_markers::{self, Side};
use super::_refs::{self, Reference};
use super::_text::{self, Directive};
use super::DocsError;
use crate::config::{Configuration, Env, OfflineDefaults, SkillValues, render_yaml};
use crate::home::Home;
use crate::ids::ProjectSlug;

/// Reads `root/relative` when it exists and lies inside `root` once
/// symbolic links are resolved; `None` when it does not exist. A relative
/// path climbing out of `root`, or a link leading out of it, is refused
/// with the error `outside` makes of the path.
pub(super) fn read_confined(
    root: &Path,
    relative: &Path,
    outside: fn(PathBuf) -> DocsError,
) -> Result<Option<String>, DocsError> {
    let climbs = relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)));
    if climbs {
        return Err(outside(root.join(relative)));
    }
    let path = root.join(relative);
    let resolved = match path.canonicalize() {
        Ok(resolved) => resolved,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(DocsError::Read { path, source }),
    };
    let root = root.canonicalize().map_err(|source| DocsError::Read {
        path: root.to_path_buf(),
        source,
    })?;
    if !resolved.starts_with(&root) {
        return Err(outside(path));
    }
    std::fs::read_to_string(&resolved)
        .map(Some)
        .map_err(|source| DocsError::Read { path, source })
}

/// When a configured value resolves, and what a refusal means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// At read: the reader's session; a refusal becomes a notice.
    Read,
    /// Offline: defaults only; every refusal is collected.
    Offline,
    /// At publication: no runtime session; a refusal fails the rendering.
    Publish,
    /// In a committed rendering: no configured value at all, so the
    /// rendering is the same on every computer; any directive fails it.
    Commit,
    Skill,
}

#[derive(Debug, Clone, Copy)]
enum ConfigSource<'a> {
    Live(&'a Configuration),
    Offline(&'a OfflineDefaults),
    Skill(&'a SkillValues),
    None,
}

/// How `@config` directives resolve: in-process through configuration's
/// `get`, with its interpolation and its refusals. No shell, no
/// subprocess, no working directory, nothing cached.
#[derive(Debug, Clone)]
pub struct Values<'a> {
    configuration: ConfigSource<'a>,
    env: Env,
    moment: Moment,
}

impl<'a> Values<'a> {
    /// Release-authored static values, without any local configuration.
    pub fn skill(values: &'a SkillValues) -> Self {
        Self {
            configuration: ConfigSource::Skill(values),
            env: Env::default(),
            moment: Moment::Skill,
        }
    }
    /// At read: `configuration` in the reader's environment, so `runtime.*`
    /// paths resolve for the reader's own session. A refusal replaces the
    /// directive with a notice and is listed in
    /// [`Rendered::config_refusals`].
    pub fn read(configuration: &'a Configuration, env: &Env) -> Self {
        Self {
            configuration: ConfigSource::Live(configuration),
            env: env.clone(),
            moment: Moment::Read,
        }
    }

    /// At publication: the publishing machine's `configuration` with no
    /// runtime session. A `runtime.*` path is refused (validation reports
    /// it first), and so is any value interpolating a session; any refusal
    /// fails the rendering ([`DocsError::ConfigUnresolved`]).
    pub fn publish(
        configuration: &'a Configuration,
        lookup: Option<&dyn crate::interfaces::CallerIdentityLookup>,
    ) -> Self {
        let env = Env::from_process();
        let env = match lookup {
            Some(lookup) => env.with_caller(lookup),
            None => env,
        }
        .without_caller();
        Self {
            configuration: ConfigSource::Live(configuration),
            env,
            moment: Moment::Publish,
        }
    }

    /// Checkout defaults alone, with no environment or runtime session.
    pub fn offline(defaults: &'a OfflineDefaults) -> Self {
        Self {
            configuration: ConfigSource::Offline(defaults),
            env: Env::default(),
            moment: Moment::Offline,
        }
    }

    /// In a committed rendering: nothing from the computer, so no
    /// configured value resolves and any `@config` directive fails the
    /// rendering ([`DocsError::ConfigUnresolved`]).
    pub fn committed() -> Values<'static> {
        Values {
            configuration: ConfigSource::None,
            env: Env::default(),
            moment: Moment::Commit,
        }
    }

    /// The value at `path`, or why it cannot be resolved.
    fn resolve(&self, path: &str) -> Result<String, String> {
        if self.moment == Moment::Publish && is_runtime(path) {
            return Err("publication has no runtime session".to_owned());
        }
        if self.moment == Moment::Offline && is_runtime(path) {
            return Err("offline rendering has no runtime session".to_owned());
        }
        let value = match self.configuration {
            ConfigSource::Live(configuration) => configuration.get(Some(path), &self.env),
            ConfigSource::Offline(defaults) => defaults.get(Some(path), &self.env),
            ConfigSource::Skill(values) => values.get(path),
            ConfigSource::None => {
                return Err("a committed rendering holds no configured value".to_owned());
            }
        };
        // As `instrukt config get` prints it: a string as is, anything else,
        // structured values included, as YAML.
        match value {
            Ok(serde_yaml_ng::Value::String(text)) => Ok(text),
            Ok(other) => render_yaml(&other).map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// Whether `path` addresses the active runtime session.
pub(super) fn is_runtime(path: &str) -> bool {
    path == "runtime" || path.starts_with("runtime.")
}

/// Everything a rendering resolves outside the text itself.
#[derive(Debug, Clone)]
pub struct RenderContext<'a> {
    /// The home whose user directory a source's absolute path references
    /// into the published tree are read against; `None` for a rendering
    /// that reads nothing from the computer, where only the `~/` form
    /// names a published file.
    pub home: Option<&'a Home>,
    /// How `@config` directives resolve.
    pub values: &'a Values<'a>,
    /// The slug the text's repository declares, which a source's
    /// `docs/project/…` path references name.
    pub project: Option<&'a ProjectSlug>,
}

/// One configured value that could not be resolved at read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRefusal {
    pub path: String,
    /// Configuration's refusal, as it states it.
    pub reason: String,
}

/// A rendered text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// The text after every step.
    pub text: String,
    /// The references of its `## Required reads` section, read after the
    /// lens and before the section was stripped.
    pub required_reads: Vec<Reference>,
    /// The configured values that could not be resolved, in order; always
    /// empty under [`Values::publish`], where a refusal is an error.
    pub config_refusals: Vec<ConfigRefusal>,
}

impl Version {
    /// This version rendered through `lens`. The pending gate and the
    /// companion are the snippet's view ([`super::Snippet::view`]); this is
    /// every step after them.
    pub fn render(&self, lens: Lens<'_>, cx: &RenderContext<'_>) -> Result<Rendered, DocsError> {
        render_body(self.body(), lens, cx)
    }
}

/// Renders a whole source text through `lens`, stripping its frontmatter
/// before applying the body pipeline.
pub fn render(text: &str, lens: Lens<'_>, cx: &RenderContext<'_>) -> Result<Rendered, DocsError> {
    render_body(_text::split_frontmatter(text).body, lens, cx)
}

fn render_body(body: &str, lens: Lens<'_>, cx: &RenderContext<'_>) -> Result<Rendered, DocsError> {
    render_lensed(&lensed(body, lens), cx)
}

/// A compressed unit's body through the steps of a rendering that follow
/// the frontmatter strip and the lens: the `@config` values, the reference
/// links and the `Required reads` strip, over exactly the text it is given.
/// It splits no frontmatter and applies no lens, so it reads the body the
/// unit's checks read, and a pending marker in it is plain text.
pub(crate) fn render_unit_body(body: &str, cx: &RenderContext<'_>) -> Result<Rendered, DocsError> {
    render_lensed(body, cx)
}

/// Every step after the lens, over `lensed`.
fn render_lensed(lensed: &str, cx: &RenderContext<'_>) -> Result<Rendered, DocsError> {
    let required_reads = section_reads(lensed, cx);
    let (resolved, config_refusals) = resolve_values(lensed, cx.values)?;
    let references = _refs::links(&_text::lines(&resolved))
        .into_iter()
        .map(|link| (link.span, link.text))
        .collect();
    let text = strip_required_reads(&splice(&resolved, references));
    Ok(Rendered {
        text,
        required_reads,
        config_refusals,
    })
}

/// The required reads a rendering of `body` through `lens` reports, read
/// without resolving any configured value: the lens is applied first, so
/// hidden required reads do not count. A value is fenced and never adds a reference, so this is
/// exactly [`Rendered::required_reads`].
pub(super) fn dependency_reads(
    body: &str,
    lens: Lens<'_>,
    cx: &RenderContext<'_>,
) -> Result<Vec<Reference>, DocsError> {
    Ok(section_reads(&lensed(body, lens), cx))
}

/// `body` as `lens` reads it, before any configured value resolves.
pub(super) fn lensed(body: &str, lens: Lens<'_>) -> String {
    let scan = _markers::scan(body);
    _markers::resolve(body, &scan, |block| match lens {
        Lens::Target(slug) if block.slug == slug.as_str() => Side::Delivered,
        _ => Side::Current,
    })
}

/// `text` with each span replaced by its replacement; spans are ordered
/// and disjoint.
pub(super) fn splice(text: &str, replacements: Vec<(Range<usize>, String)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (span, replacement) in replacements {
        out.push_str(&text[at..span.start]);
        out.push_str(&replacement);
        at = span.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Every visible `@config` directive replaced by its value as a fenced
/// block, or at read by a notice naming the path and why it was refused.
/// An `@exec` directive is left exactly as written: it runs nothing.
pub(super) fn resolve_values(
    body: &str,
    values: &Values<'_>,
) -> Result<(String, Vec<ConfigRefusal>), DocsError> {
    let mut replacements = Vec::new();
    let mut refusals = Vec::new();
    for directive in _text::directives(&_text::lines(body)) {
        let Directive::Config { path, span } = directive else {
            continue;
        };
        match values.resolve(&path) {
            Ok(value) => replacements.push((span, fenced(&value))),
            Err(reason)
                if matches!(
                    values.moment,
                    Moment::Publish | Moment::Commit | Moment::Skill
                ) =>
            {
                return Err(DocsError::ConfigUnresolved { path, reason });
            }
            Err(reason) => {
                replacements.push((
                    span,
                    format!("> instrukt: configured value `{path}` cannot be resolved: {reason}"),
                ));
                refusals.push(ConfigRefusal { path, reason });
            }
        }
    }
    tracing::trace!(
        event = "docs_config_resolved",
        resolved = replacements.len() - refusals.len(),
        refused = refusals.len(),
    );
    Ok((splice(body, replacements), refusals))
}

/// A value as a fenced block whose fence is longer than any backtick run
/// inside it; nothing for an empty value.
pub fn fenced(value: &str) -> String {
    let output = value.trim_end_matches(['\n', '\r']);
    if output.trim().is_empty() {
        return String::new();
    }
    let longest = output.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{output}\n{fence}")
}

/// The entries of `body`'s `## Required reads` section.
fn section_reads(body: &str, cx: &RenderContext<'_>) -> Vec<Reference> {
    let lines = _text::lines(body);
    let user_home = cx.home.map_or(Path::new(""), Home::user_home);
    super::_corpus::section_reads(&lines, cx.project, user_home)
}

/// `body` without its `## Required reads` section, heading included.
pub(super) fn strip_required_reads(body: &str) -> String {
    let lines = _text::lines(body);
    let Some(section) = required_reads_section(&lines) else {
        return body.to_owned();
    };
    let from = lines
        .get(section.start.saturating_sub(1))
        .map_or(body.len(), |line| line.span.start);
    let to = lines
        .get(section.end)
        .map_or(body.len(), |line| line.span.start);
    splice(body, vec![(from..to, String::new())])
}

#[cfg(test)]
mod tests {
    use super::{RenderContext, Values, render_unit_body};
    use crate::config::OfflineDefaults;

    #[test]
    fn offline_bodies_collect_every_refusal_including_runtime_root() {
        let defaults = OfflineDefaults::from_project_bytes(None).unwrap();
        let values = Values::offline(&defaults);
        let cx = RenderContext {
            home: None,
            values: &values,
            project: None,
        };
        let rendered = render_unit_body("<!-- @config: runtime -->\n<!-- @config: runtime.session_id -->\n<!-- @config: missing.path -->\n", &cx).unwrap();
        let paths: Vec<_> = rendered
            .config_refusals
            .iter()
            .map(|r| r.path.as_str())
            .collect();
        assert_eq!(paths, ["runtime", "runtime.session_id", "missing.path"]);
    }
}
