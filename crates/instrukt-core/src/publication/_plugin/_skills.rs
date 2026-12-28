//! The unified skill publication routine
//! (`project/instrukt/spec/feature/publication/domain-plugin`,
//! `project/instrukt/spec/feature/publication/company-plugin`): every
//! skill-enabled documentation body of one repository view rendered into
//! `skills/<name>/` and listed in the root plugin catalog, as one
//! repository-wide plan.
//!
//! Bodies come from the explicit CI skill inputs
//! ([`super::super::_skill_inputs`]): every present domain whose index keeps
//! skill publication on, and in a company's repository the company's skill,
//! the release company-base followed by the company's own project position.
//! Docs admits each declared body before anything is transformed
//! ([`crate::docs::admit_standalone`]); publication supplies destinations
//! from one final location map, the authored reading guidance
//! ([`super::super::_reading`]) and serialization. A present domain whose
//! index turns publication off is cleanup only: its folder and catalog
//! entry. Any finding leaves every file as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::Value as Json;

use super::super::_reading::{self, Reading};
use super::super::_render::{PlannedFile, finish};
use super::super::_skill_inputs;
use super::super::_source::Committed;
use super::super::_units::{
    Decision, Fallback, RepositoryUnits, Source, Unit, UnitFinding, decide, frame, unit_path,
};
use super::super::{CompanyUsage, PublicationError, company_base_source};
use super::_catalog::{entry_named, held_version, json_document, read_catalog};
use super::{
    CATALOG, PluginVersion, REFERENCES, SKILL_FILE, SKILLS, on_the_way, relative, same, within,
};
use crate::config::{
    COMPANY_DOCUMENT, CONFIG_FILE_NAME, CatalogOwner, CatalogOwnerFinding, CompanyCapabilities,
    CompanyCapabilitiesFinding, CompanyIdentity, IdentityFinding, SkillValues, catalog_owner,
    committed_company_capabilities, company_identity,
};
use crate::docs::{
    self, Corpus, Finding, Lens, Position, RefTarget, StandaloneBody, StandaloneDocument,
    StandaloneRequest, StandaloneSelection,
};
use crate::ids::{DomainName, SnippetId};

/// The longest skill name the Agent Skills format admits.
const NAME_LIMIT: usize = 64;

/// The longest skill description the Agent Skills format admits.
const DESCRIPTION_LIMIT: usize = 1024;

/// Something the skill plan found that leaves every file as it is. Each
/// names the file or skill it is about first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillFinding {
    /// A source, admission or configured-value finding of docs.
    Source(Finding),
    /// The company's repository declares no company identity.
    Identity(IdentityFinding),
    /// The company's committed `company.yaml` is absent, malformed, or invalid.
    CompanyDocument(CompanyCapabilitiesFinding),
    /// A compressed unit of the company skill cannot stand in for its source.
    Unit(UnitFinding),
    /// A release asset or committed value the rendering needs is unusable.
    Release { reason: String },
    /// No catalog exists and committed metadata cannot name a new one.
    Metadata(CatalogOwnerFinding),
    /// A skill's name or description breaks the Agent Skills format.
    Format { skill: String, reason: String },
    /// Two documentation bodies would own one skill folder.
    Collision { skill: String },
    /// A symbolic link at, above or inside a skill folder or the catalog.
    Link { path: String },
    /// A catalog entry's version is not three numbers.
    EntryVersion {
        skill: String,
        version: Option<String>,
    },
    /// The catalog is no JSON object holding a list of plugins.
    CatalogUnreadable { reason: String },
}

impl std::fmt::Display for SkillFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(finding) => write!(f, "{finding}"),
            Self::Identity(finding) => write!(f, "{CONFIG_FILE_NAME}: {finding}"),
            Self::CompanyDocument(finding) => write!(f, "{COMPANY_DOCUMENT}: {finding}"),
            Self::Unit(finding) => write!(f, "{finding}"),
            Self::Release { reason } => write!(f, "{reason}"),
            Self::Metadata(reason) => write!(
                f,
                "{CONFIG_FILE_NAME}: {reason}, which names the plugin catalog a repository without one receives; commit it, and the skills are rendered once it is"
            ),
            Self::Format { skill, reason } => write!(f, "{SKILLS}/{skill}: {reason}"),
            Self::Collision { skill } => write!(
                f,
                "{SKILLS}/{skill}: more than one documentation body renders a skill of this name; rename one of them"
            ),
            Self::Link { path } => write!(
                f,
                "{path}: a symbolic link, and nothing of a skill or its catalog is read, written or removed through one; replace it with what it points to"
            ),
            Self::EntryVersion {
                skill,
                version: Some(version),
            } => write!(
                f,
                "{CATALOG}: the `{skill}` entry has the `version` `{version}`, which is not three numbers; set it to three numbers joined by dots, such as `1.0.0`"
            ),
            Self::EntryVersion {
                skill,
                version: None,
            } => write!(
                f,
                "{CATALOG}: the `{skill}` entry holds no `version` text; set one of three numbers joined by dots, such as `1.0.0`"
            ),
            Self::CatalogUnreadable { reason } => write!(
                f,
                "{CATALOG}: cannot be read as a plugin catalog ({reason}); correct it to a JSON object holding a `plugins` list"
            ),
        }
    }
}

/// What rendering every skill of one repository view finds and would
/// change. It writes nothing itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPlan {
    /// What leaves every file as it is.
    pub findings: Vec<SkillFinding>,
    /// Each rendered skill's version and changes, by skill name.
    pub skills: Vec<SkillDrift>,
    /// Each present opted-out domain's folder cleanup.
    pub cleanups: Vec<SkillCleanup>,
    /// The catalog with every managed entry set or removed, when that
    /// differs from what the view holds.
    pub catalog: Option<PlannedFile>,
}

/// One rendered skill's changes against what the view holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDrift {
    /// The skill's name, its folder below `skills/`.
    pub name: String,
    /// The version its catalog entry carries once applied.
    pub version: PluginVersion,
    /// Each file whose content differs from what the view holds.
    pub writes: Vec<PlannedFile>,
    /// Each file under the skill's folder the rendering does not hold.
    pub removals: Vec<PathBuf>,
}

impl SkillDrift {
    /// The skill's folder, from the repository's root.
    pub fn folder(&self) -> String {
        skill_folder(&self.name)
    }
}

/// The folder of a present domain whose index turns skill publication off:
/// every file the view holds under it, removed with the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCleanup {
    /// The domain's name, its former skill folder below `skills/`.
    pub name: String,
    /// Each file the view holds under that folder.
    pub removals: Vec<PathBuf>,
}

/// The folder of the skill `name`, from the repository's root.
pub(in crate::publication) fn skill_folder(name: &str) -> String {
    format!("{SKILLS}/{name}")
}

/// Who a documentation body renders for, and how its skill is named.
#[derive(Debug, Clone)]
enum Owner {
    /// A domain, with its index's description.
    Domain {
        domain: DomainName,
        description: String,
    },
    /// The company, with the release's authored usage wording, its identity
    /// slot not yet substituted.
    Company {
        identity: CompanyIdentity,
        capabilities: CompanyCapabilities,
        plugin_description: String,
        skill_description: String,
    },
}

/// One rendered skill, before comparison.
struct Rendered {
    name: String,
    /// The catalog entry's description.
    entry_description: String,
    /// The catalog entry's author; `None` takes the catalog's owner.
    author: Option<String>,
    files: BTreeMap<String, String>,
}

/// Plans every skill of the repository view `tree`
/// ([`Committed::working_tree_skills`]): every finding, and what the plan
/// changes wherever that can be known.
pub(in crate::publication) fn plan(tree: &Committed) -> Result<SkillPlan, PublicationError> {
    let inputs = _skill_inputs::from_tree(tree)?;
    let mut findings: Vec<SkillFinding> = inputs
        .findings
        .into_iter()
        .map(SkillFinding::Source)
        .collect();
    let reading =
        _reading::reading().map_err(|reason| findings.push(SkillFinding::Release { reason }));
    let values = SkillValues::shipped()?;
    let mut rendered = Vec::new();
    for body in &inputs.bodies {
        let owner = match owner(tree, body) {
            Ok(owner) => owner,
            Err(finding) => {
                findings.push(finding);
                continue;
            }
        };
        let selection = match docs::admit_standalone(&StandaloneRequest {
            body,
            values: &values,
        }) {
            Ok(selection) => selection,
            Err(found) => {
                findings.extend(found.into_iter().map(SkillFinding::Source));
                continue;
            }
        };
        let Ok(reading) = &reading else {
            continue;
        };
        match render(tree, &owner, body, &selection, &values, reading) {
            Ok(skill) => rendered.push(skill),
            Err(found) => findings.extend(found),
        }
    }
    let disabled: Vec<String> = inputs.disabled.iter().map(ToString::to_string).collect();
    let mut names = BTreeSet::new();
    for skill in &rendered {
        if !names.insert(skill.name.clone()) {
            findings.push(SkillFinding::Collision {
                skill: skill.name.clone(),
            });
        }
    }
    let managed: Vec<&str> = rendered
        .iter()
        .map(|skill| skill.name.as_str())
        .chain(disabled.iter().map(String::as_str))
        .collect();
    let mut linked = BTreeSet::new();
    for link in tree.links() {
        let mut found = on_the_way(link, CATALOG);
        for name in &managed {
            let folder = skill_folder(name);
            if on_the_way(link, &folder) || within(link, &folder) {
                linked.insert((*name).to_owned());
                found = true;
            }
        }
        if found {
            findings.push(SkillFinding::Link {
                path: link.to_owned(),
            });
        }
    }
    let catalog = if tree.is_link(CATALOG) {
        None
    } else {
        match read_catalog(tree) {
            Ok(read) => Some(read),
            Err(reason) => {
                findings.push(SkillFinding::CatalogUnreadable { reason });
                None
            }
        }
    };
    let mut skills = Vec::new();
    let mut entries = Vec::new();
    for skill in rendered
        .iter()
        .filter(|skill| !linked.contains(&skill.name))
    {
        let held = match &catalog {
            Some(Some((document, _))) => match held_version(tree, document, &skill.name) {
                Ok(held) => held,
                Err(version) => {
                    findings.push(SkillFinding::EntryVersion {
                        skill: skill.name.clone(),
                        version,
                    });
                    continue;
                }
            },
            Some(None) => None,
            None => continue,
        };
        let delivered = match &catalog {
            Some(Some((document, _))) => delivers_folder(document, &skill.name),
            _ => false,
        };
        let drift = drift(tree, &skill.name, &skill.files, held, delivered);
        entries.push((skill, drift.version.clone()));
        skills.push(drift);
    }
    let cleanups = disabled
        .iter()
        .filter(|name| !linked.contains(*name))
        .map(|name| {
            let prefix = format!("{}/", skill_folder(name));
            SkillCleanup {
                name: name.clone(),
                removals: tree
                    .below(&prefix)
                    .map(|(rel, _)| PathBuf::from(format!("{prefix}{rel}")))
                    .collect(),
            }
        })
        .collect();
    let catalog = match catalog {
        Some(read) if findings.is_empty() => {
            catalog_file(tree, read, &entries, &disabled, &mut findings)?
        }
        _ => None,
    };
    Ok(SkillPlan {
        findings,
        skills,
        cleanups,
        catalog,
    })
}

/// Who `body` renders for: its domain, or the company the committed project
/// layer of `tree` declares, with the release's authored usage wording.
fn owner(tree: &Committed, body: &StandaloneBody) -> Result<Owner, SkillFinding> {
    match body {
        StandaloneBody::Domain(body) => Ok(Owner::Domain {
            domain: body.domain().clone(),
            description: body.index().description.clone().unwrap_or_default(),
        }),
        StandaloneBody::Company(_) => {
            let identity =
                company_identity(tree.file(CONFIG_FILE_NAME)).map_err(SkillFinding::Identity)?;
            if tree.is_link(COMPANY_DOCUMENT) {
                return Err(SkillFinding::Link {
                    path: COMPANY_DOCUMENT.to_owned(),
                });
            }
            let capabilities =
                committed_company_capabilities(tree.file(COMPANY_DOCUMENT), Some(&identity.key))
                    .map_err(SkillFinding::CompanyDocument)?;
            let base = company_base_source().map_err(|error| SkillFinding::Release {
                reason: format!("{}: {error}", super::super::_company_base::ROOT),
            })?;
            let usage = base.usage();
            Ok(Owner::Company {
                identity,
                capabilities,
                plugin_description: usage.plugin_description.clone(),
                skill_description: usage.skill_description.clone(),
            })
        }
    }
}

/// Where the skill carries each document of `selection`, by identity: the
/// main file for a document held there in prose, otherwise its own reference
/// file, qualified by its source position in a company skill.
struct Locations {
    places: BTreeMap<SnippetId, String>,
}

impl Locations {
    fn of(
        body: &StandaloneBody,
        selection: &StandaloneSelection,
        units: &BTreeMap<SnippetId, Unit>,
    ) -> Self {
        let inline: BTreeSet<&SnippetId> = selection
            .expanded
            .iter()
            .filter(|id| !units.contains_key(*id))
            .collect();
        let places = selection
            .documents
            .values()
            .map(|document| {
                let place = if inline.contains(&document.id) {
                    SKILL_FILE.to_owned()
                } else {
                    reference_place(body, document)
                };
                (document.id.clone(), place)
            })
            .collect();
        Self { places }
    }

    /// Where a structured reference written in the file at `from` resolves,
    /// relative to that file: a carried document's place, or the main file
    /// for a bare admitted baseline read.
    fn resolve(&self, from: &str, target: &RefTarget) -> String {
        let place = match target {
            RefTarget::Snippet(id) => self.places.get(id).map_or(SKILL_FILE, String::as_str),
            _ => SKILL_FILE,
        };
        relative(from, place)
    }

    fn file(&self, id: &SnippetId) -> Option<&str> {
        self.places
            .get(id)
            .map(String::as_str)
            .filter(|place| *place != SKILL_FILE)
    }
}

/// The reference file of `document` inside the skill: its path within its
/// domain for a domain skill; qualified by the base's domain or the project
/// slug inside a company skill, so equal relative paths stay distinct.
fn reference_place(body: &StandaloneBody, document: &StandaloneDocument) -> String {
    let dir = format!("{}/", document.position.dir());
    let path = document.path.to_string_lossy();
    let within = path.strip_prefix(&dir).unwrap_or(&path);
    match body {
        StandaloneBody::Domain(_) => format!("{REFERENCES}/{within}"),
        StandaloneBody::Company(company) if document.position == Position::Project => {
            format!("{REFERENCES}/project/{}/{within}", company.slug())
        }
        StandaloneBody::Company(company) => {
            format!("{REFERENCES}/{}/{within}", company.base().domain())
        }
    }
}

/// The skill of `owner` rendered from its admitted `selection`.
fn render(
    tree: &Committed,
    owner: &Owner,
    body: &StandaloneBody,
    selection: &StandaloneSelection,
    values: &SkillValues,
    reading: &Reading,
) -> Result<Rendered, Vec<SkillFinding>> {
    let (name, title, description, entry_description, author) = match owner {
        Owner::Domain {
            domain,
            description,
        } => (
            domain.to_string(),
            domain.to_string(),
            description.clone(),
            description.clone(),
            None,
        ),
        Owner::Company {
            identity,
            capabilities: _,
            plugin_description,
            skill_description,
        } => {
            let name = identity.name.as_str();
            let substitute = |text: &str| text.replace(CompanyUsage::COMPANY_NAME_SLOT, name);
            (
                identity.key.to_string(),
                name.to_owned(),
                substitute(skill_description),
                substitute(plugin_description),
                Some(name.to_owned()),
            )
        }
    };
    let mut findings = format_findings(&name, &description);
    let units = match units(tree, body, selection) {
        Ok(units) => units,
        Err(found) => {
            findings.extend(found);
            BTreeMap::new()
        }
    };
    if !findings.is_empty() {
        return Err(findings);
    }
    let locations = Locations::of(body, selection, &units);
    let folder = skill_folder(&name);
    let source = |error: docs::DocsError, document: &StandaloneDocument| {
        SkillFinding::Source(Finding::new(
            &document.path,
            docs::FindingCode::SkillConfig,
            Some(error.to_string()),
        ))
    };
    let mut files = BTreeMap::new();
    for document in selection.documents.values() {
        let Some(place) = locations.file(&document.id) else {
            continue;
        };
        match document.render(values, false, |target| locations.resolve(place, target)) {
            Ok(text) => {
                files.insert(format!("{folder}/{place}"), finish(&text));
            }
            Err(error) => findings.push(source(error, document)),
        }
    }
    let mut blocks = vec![
        frontmatter(&name, &description).map_err(|reason| {
            vec![SkillFinding::Format {
                skill: name.clone(),
                reason,
            }]
        })?,
        format!("# {title}"),
        reading.navigation.clone(),
        rows(selection, &locations),
    ];
    let mut notation = false;
    for id in &selection.expanded {
        let Some(document) = selection.documents.get(id) else {
            continue;
        };
        if let (Some(unit), Some(place)) = (units.get(id), locations.file(id)) {
            if !notation {
                blocks.push(reading.notation.clone());
                notation = true;
            }
            match docs::resolve_skill_values(&unit.body, values) {
                Ok(text) => blocks.push(
                    frame(
                        id.as_str(),
                        &format!(
                            "Full prose: `{}`\n\n{}",
                            relative(SKILL_FILE, place),
                            text.trim()
                        ),
                    )
                    .trim()
                    .to_owned(),
                ),
                Err(error) => findings.push(source(error, document)),
            }
            continue;
        }
        match document.render(values, true, |target| locations.resolve(SKILL_FILE, target)) {
            Ok(text) => blocks.push(text.trim().to_owned()),
            Err(error) => findings.push(source(error, document)),
        }
    }
    let lines: Vec<String> = selection
        .listed
        .iter()
        .filter_map(|listing| {
            let place = locations.file(&listing.id)?;
            let description = listing
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            Some(match &listing.trigger {
                Some(trigger) => format!("- {place}: {description} — when: {}", trigger.trim()),
                None => format!("- {place}: {description}"),
            })
        })
        .collect();
    if !lines.is_empty() {
        blocks.push(lines.join("\n"));
    }
    if let Owner::Company { capabilities, .. } = owner
        && let Some(section) = super::super::_capabilities::render(capabilities)
    {
        blocks.push(section);
    }
    if !findings.is_empty() {
        return Err(findings);
    }
    files.insert(
        format!("{folder}/{SKILL_FILE}"),
        finish(&blocks.join("\n\n")),
    );
    Ok(Rendered {
        name,
        entry_description,
        author,
        files,
    })
}

/// The skill main file's frontmatter, through the YAML serializer.
fn frontmatter(name: &str, description: &str) -> Result<String, String> {
    let mut frontmatter = serde_yaml_ng::Mapping::new();
    frontmatter.insert("name".into(), name.into());
    frontmatter.insert("description".into(), description.into());
    let text = serde_yaml_ng::to_string(&frontmatter).map_err(|error| error.to_string())?;
    Ok(format!("---\n{text}---"))
}

/// The identity and location of every carried document, from the final map:
/// the data rows the navigation guidance refers to.
fn rows(selection: &StandaloneSelection, locations: &Locations) -> String {
    let mut ids: Vec<&SnippetId> = selection.expanded.iter().collect();
    ids.extend(
        selection
            .documents
            .keys()
            .filter(|id| !selection.expanded.contains(*id)),
    );
    ids.into_iter()
        .filter_map(|id| Some(format!("- `{id}`: `{}`", locations.places.get(id)?)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Agent Skills format's findings on a skill's name and description:
/// names are 1 to [`NAME_LIMIT`] lowercase letters, digits and single inner
/// hyphens; descriptions are 1 to [`DESCRIPTION_LIMIT`] characters.
fn format_findings(name: &str, description: &str) -> Vec<SkillFinding> {
    let mut findings = Vec::new();
    let mut reason = |reason: &str| {
        findings.push(SkillFinding::Format {
            skill: name.to_owned(),
            reason: reason.to_owned(),
        });
    };
    let valid_name = !name.is_empty()
        && name.chars().count() <= NAME_LIMIT
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--");
    if !valid_name {
        reason(&format!(
            "the skill's name is not 1–{NAME_LIMIT} lowercase letters, digits and single inner hyphens, as the Agent Skills format requires"
        ));
    }
    let length = description.trim().chars().count();
    if length == 0 || length > DESCRIPTION_LIMIT {
        reason(&format!(
            "the skill's description is not 1–{DESCRIPTION_LIMIT} characters, as the Agent Skills format requires; set the description its source declares"
        ));
    }
    findings
}

/// The current compressed units a skill's main file holds in place of their
/// expanded sources; none when the controlling index turns compression off.
/// Each source position's own scope and unit state decide.
fn units(
    tree: &Committed,
    body: &StandaloneBody,
    selection: &StandaloneSelection,
) -> Result<BTreeMap<SnippetId, Unit>, Vec<SkillFinding>> {
    let (slug, base_units) = match body {
        StandaloneBody::Company(company) => {
            if company.project().index.compression() == crate::publication::CompressionScope::Off {
                return Ok(BTreeMap::new());
            }
            let base = company_base_source()
                .map(|base| {
                    base.unit_assets()
                        .into_iter()
                        .map(|(path, bytes)| (path.to_owned(), bytes))
                        .collect::<BTreeMap<String, &[u8]>>()
                })
                .map_err(|error| {
                    vec![SkillFinding::Release {
                        reason: format!("{}: {error}", super::super::_company_base::ROOT),
                    }]
                })?;
            (Some(company.slug()), Some(base))
        }
        StandaloneBody::Domain(domain) => {
            if domain.index().compression == crate::publication::CompressionScope::Off {
                return Ok(BTreeMap::new());
            }
            (None, None)
        }
    };
    let repository = RepositoryUnits::of(tree);
    let mut units = BTreeMap::new();
    let mut findings = Vec::new();
    for position in body.positions() {
        let corpus = Corpus::from_sources(slug.cloned(), None, position.sources.iter().cloned());
        let scope = position.index.compression().in_scope_ids(
            &position.position,
            &position.index,
            &corpus,
            Lens::Current,
        );
        for id in selection.expanded.iter().filter(|id| scope.contains(id)) {
            let Some(document) = selection.documents.get(id) else {
                continue;
            };
            let path = document.path.to_string_lossy().into_owned();
            let source = Source::snippet(
                id,
                &path,
                &document.source,
                &document.body,
                Lens::Current,
                slug,
            );
            let decision = match (&base_units, &position.position) {
                (Some(base), pos) if *pos != Position::Project => {
                    let read = unit_path(&path)
                        .and_then(|unit| base.get(&unit).map(|bytes| Unit::parse(&unit, bytes)));
                    decide(read, &source)
                }
                _ => repository.decide(&source),
            };
            match decision {
                Decision::Unit(unit) => {
                    units.insert(id.clone(), unit);
                }
                Decision::Prose(Fallback::Findings(found)) => {
                    findings.extend(found.into_iter().map(SkillFinding::Unit));
                }
                Decision::Prose(Fallback::Missing | Fallback::Stale(_)) => {}
            }
        }
    }
    if findings.is_empty() {
        Ok(units)
    } else {
        Err(findings)
    }
}

/// What the rendering `files` of the skill `name` changes against what
/// `tree` holds: the version kept from `held` when the rendering equals the
/// skill's folder file for file and the catalog entry already delivers that
/// folder (`delivered`), and raised otherwise, the files to write and the
/// files to remove.
fn drift(
    tree: &Committed,
    name: &str,
    files: &BTreeMap<String, String>,
    held: Option<PluginVersion>,
    delivered: bool,
) -> SkillDrift {
    let prefix = format!("{}/", skill_folder(name));
    let holds: BTreeMap<String, &[u8]> = tree
        .below(&prefix)
        .map(|(rel, bytes)| (format!("{prefix}{rel}"), bytes))
        .collect();
    let version = match held {
        Some(held) if !delivered || !same(files, &holds) => held.raised(),
        Some(held) => held,
        None => PluginVersion::first(),
    };
    let removals = holds
        .keys()
        .filter(|path| !files.contains_key(*path))
        .map(PathBuf::from)
        .collect();
    let writes = files
        .iter()
        .map(|(path, text)| PlannedFile {
            current: tree.file(path).map(<[u8]>::to_vec),
            path: PathBuf::from(path),
            text: text.clone(),
        })
        .filter(PlannedFile::differs)
        .collect();
    SkillDrift {
        name: name.to_owned(),
        version,
        writes,
        removals,
    }
}

/// The catalog with every rendered skill's entry set and every opted-out
/// domain's entry removed, as the file to write; `None` when it already
/// holds those values, or when no skill renders and the view holds none.
fn catalog_file(
    tree: &Committed,
    read: Option<(Json, &[u8])>,
    entries: &[(&Rendered, PluginVersion)],
    disabled: &[String],
    findings: &mut Vec<SkillFinding>,
) -> Result<Option<PlannedFile>, PublicationError> {
    let (mut document, bytes) = match read {
        Some((document, bytes)) => (document, Some(bytes)),
        None if entries.is_empty() => return Ok(None),
        None => match new_catalog(tree) {
            Ok(document) => (document, None),
            Err(finding) => {
                findings.push(finding);
                return Ok(None);
            }
        },
    };
    let owner = document["owner"]["name"].as_str().map(str::to_owned);
    let Some(Json::Array(plugins)) = document.get_mut("plugins") else {
        return Ok(None);
    };
    let mut changed = bytes.is_none();
    let before = plugins.len();
    plugins.retain(|entry| {
        entry
            .get("name")
            .and_then(Json::as_str)
            .is_none_or(|name| !disabled.iter().any(|disabled| disabled == name))
    });
    changed |= plugins.len() != before;
    for (skill, version) in entries {
        let author = skill.author.clone().or_else(|| owner.clone());
        let wanted = wanted_entry(skill, version, author.as_deref());
        let listed = plugins
            .iter_mut()
            .filter_map(Json::as_object_mut)
            .find(|entry| entry.get("name").and_then(Json::as_str) == Some(skill.name.as_str()));
        match listed {
            Some(entry) => {
                for (member, value) in wanted {
                    if entry.get(member) != Some(&value) {
                        entry.insert(member.to_owned(), value);
                        changed = true;
                    }
                }
            }
            None => {
                plugins.push(Json::Object(
                    wanted
                        .into_iter()
                        .map(|(member, value)| (member.to_owned(), value))
                        .collect(),
                ));
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    Ok(Some(PlannedFile {
        path: PathBuf::from(CATALOG),
        text: json_document(&document, CATALOG)?,
        current: bytes.map(<[u8]>::to_vec),
    }))
}

/// The members of the managed entry of the skill `name` that decide which
/// files an installed plugin holds and loads. The client copies the folder
/// `source` names, whole, and reads `skills` from inside it; the skill's own
/// folder keeps every other file of the repository out of the copy.
fn delivery(name: &str) -> [(&'static str, Json); 3] {
    [
        ("source", Json::from(format!("./{}", skill_folder(name)))),
        ("strict", Json::from(false)),
        ("skills", serde_json::json!(["./"])),
    ]
}

/// Whether the catalog `document`'s entry `name` already delivers the
/// skill's own folder. A client keeps the copy it installed until the
/// version changes, so an entry that delivers anything else is corrected
/// under a raised version.
fn delivers_folder(document: &Json, name: &str) -> bool {
    entry_named(document, name).is_some_and(|entry| {
        delivery(name)
            .iter()
            .all(|(member, value)| entry.get(member) == Some(value))
    })
}

/// A managed skill's catalog entry, which is its plugin's manifest: its
/// name, what it delivers ([`delivery`]), its version, description and
/// author.
fn wanted_entry(
    skill: &Rendered,
    version: &PluginVersion,
    author: Option<&str>,
) -> Vec<(&'static str, Json)> {
    let mut entry = vec![("name", Json::from(skill.name.as_str()))];
    entry.extend(delivery(&skill.name));
    entry.extend([
        ("version", Json::from(version.to_string())),
        ("description", Json::from(skill.entry_description.as_str())),
    ]);
    if let Some(author) = author {
        entry.push(("author", serde_json::json!({ "name": author })));
    }
    entry
}

/// The catalog a repository without one receives: in a company's
/// repository named by the company's key with the company as its owner;
/// otherwise named by the committed `project` slug with the owner segment of
/// the committed `github.repository` as its owner, as configuration decodes
/// them. Configuration's finding on missing or malformed metadata is the
/// finding here; nothing is guessed.
fn new_catalog(tree: &Committed) -> Result<Json, SkillFinding> {
    let document = tree.file(CONFIG_FILE_NAME);
    if let Ok(identity) = company_identity(document) {
        return Ok(serde_json::json!({
            "name": identity.key.as_str(),
            "owner": { "name": identity.name.as_str() },
            "plugins": [],
        }));
    }
    let CatalogOwner { project, owner } =
        catalog_owner(document).map_err(SkillFinding::Metadata)?;
    Ok(serde_json::json!({
        "name": project.as_str(),
        "owner": { "name": owner },
        "plugins": [],
    }))
}
