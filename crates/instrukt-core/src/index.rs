//! The global index: `~/.instrukt/state/index.yaml`, every published entry of
//! every project, each carrying its owner.
//!
//! This is the persisted format shared by its writer and its readers:
//! publication builds entries from a project's committed docs and patches
//! the index by owner (`docs/project/spec/domain/publication.md`, "Global
//! index"); docs lists and resolves from it (`docs index`, `docs get`).
//! Every entry carries a path relative to the published docs store. The
//! publication record retains source checkout provenance.
//!
//! The index is at the schema version `SCHEMA_VERSION` names: each
//! delivered entry carries its source digest, and an entry whose snippet has
//! a published compressed unit carries that unit's two lineage facts
//! (`docs/project/spec/domain/publication.md`, Lineage facts). Older or newer
//! schema versions fail closed.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsx::FsError;
use crate::home::Home;
use crate::ids::{ProjectSlug, RoleName, SnippetId, TodoSlug};
use crate::subscription::{SubscriptionAttendance, SubscriptionHome, SubscriptionIdentity};

/// The global index could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is not a valid index: {source}")]
    Parse {
        path: PathBuf,
        source: serde_yaml_ng::Error,
    },
    #[error("cannot render the index: {0}")]
    Render(serde_yaml_ng::Error),
    #[error(
        "index {path} has schema_version {found}, older than the {baseline} this instrukt requires; remove {path} and re-run `instrukt sync` (or upgrade through the pre-rebase bridging release documented in UPGRADING.md)"
    )]
    OlderVersion {
        path: PathBuf,
        found: u64,
        baseline: u64,
    },
    #[error(
        "index {path} has schema_version {found}, newer than this instrukt supports ({current}); upgrade with `{}`",
        crate::INSTALLER_COMMAND
    )]
    NewerVersion {
        path: PathBuf,
        found: u64,
        current: u64,
    },
    #[error(transparent)]
    Write(#[from] FsError),
}

/// The whole global index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalIndex {
    pub schema_version: u64,
    /// Taxonomy snippets, global and local.
    pub snippets: Vec<IndexEntry>,
}

/// Whether an entry is of a published domain or a project's local half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndexScope {
    Global,
    Local,
}

/// What the home records about one snippet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub id: SnippetId,
    pub description: String,
    /// The taxonomy: principle, concept, policy, procedure, design, spec, adr.
    #[serde(rename = "type")]
    pub taxonomy: String,
    pub scope: IndexScope,
    /// The published domain, or the local half's structural domain.
    pub domain: String,
    /// Relative to `~/.instrukt/docs/`, including `project/<slug>/…`.
    pub path: PathBuf,
    /// The owning project.
    pub source_project: ProjectSlug,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivered_by: Vec<TodoSlug>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_by: Vec<TodoSlug>,
    /// Procedure entry metadata; absent for every other snippet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscriptions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_home: Option<SubscriptionHome>,
    #[serde(default)]
    pub subscription_identity: SubscriptionIdentity,
    #[serde(default)]
    pub subscription_attendance: SubscriptionAttendance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<IndexParameter>,
    #[serde(default = "default_interruptible")]
    pub interruptible: bool,
    /// Optional advisory default five-field cron schedule (`default_schedule`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_schedule: Option<String>,
    /// Optional advisory default missed-run policy (`default_catch_up`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_catch_up: Option<crate::cron::CatchUp>,
    /// Optional advisory default event type patterns (`default_subscriptions`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_subscriptions: Vec<String>,
    /// Optional jailed execution declaration (`jail:`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jail: Option<crate::docs::JailSpec>,
    /// The snippet's source digest, from the bytes its owner's sync
    /// published; absent on a pending entry, and on an entry brought forward
    /// whose published file could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    /// The source digest the snippet's published unit declares; absent when
    /// no unit was published for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_source_sha256: Option<String>,
    /// The SHA-256 of the snippet's published unit's body; absent when no
    /// unit was published for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressed_content_sha256: Option<String>,
}

impl IndexEntry {
    /// Decodes `visibility` into the closed `Visibility` enum, defaulting to
    /// `Visibility::Internal` when omitted.
    pub fn visibility_level(&self) -> crate::docs::Visibility {
        self.visibility
            .as_deref()
            .and_then(crate::docs::Visibility::parse)
            .unwrap_or_default()
    }
}

/// One declared procedure parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexParameter {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rest: bool,
}

/// A procedure declaring a role, as the index holds it: delivered, or still
/// pending its delivering todo. Each consumer decides what a pending one
/// means for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RoleProcedure<'i> {
    /// Delivered: its contract is current.
    Delivered(&'i IndexEntry),
    /// Pending: published with its pending ownership, not yet delivered.
    Pending(&'i IndexEntry),
}

impl GlobalIndex {
    /// The procedures of the published positions (`system` and the
    /// domains, never a project's) that declare `role`, in index order.
    /// Validation lets one procedure declare a role, so there is at most one.
    pub fn procedures_declaring(&self, role: &RoleName) -> Vec<RoleProcedure<'_>> {
        self.snippets
            .iter()
            .filter(|entry| {
                entry.taxonomy == "procedure"
                    && entry.scope == IndexScope::Global
                    && entry.role.as_deref() == Some(role.as_str())
            })
            .map(|entry| {
                if entry.delivered_by.is_empty() {
                    RoleProcedure::Delivered(entry)
                } else {
                    RoleProcedure::Pending(entry)
                }
            })
            .collect()
    }

    /// The home's index; `None` when nothing has been published yet.
    pub fn load(home: &Home) -> Result<Option<Self>, IndexError> {
        let path = home.index_file();
        let Some(text) = read_text(&path)? else {
            return Ok(None);
        };
        Self::parse(&path, &text).map(Some)
    }

    /// The home's snippet entries, each decoded on its own: an entry this
    /// version cannot decode is dropped and named, and every other entry is
    /// kept. `None` when nothing has been published yet; an index that cannot
    /// be read as a whole is an error, never taken as empty.
    pub fn load_entries(home: &Home) -> Result<Option<IndexEntries>, IndexError> {
        let path = home.index_file();
        let Some(text) = read_text(&path)? else {
            return Ok(None);
        };
        Self::entries(&path, &text).map(Some)
    }

    /// Read available entries and log the ones this version cannot decode.
    /// Publication uses the strict loader before rewriting the index.
    pub fn load_readable(home: &Home) -> Result<Option<Self>, IndexError> {
        Ok(Self::load_entries(home)?.map(|entries| {
            for dropped in &entries.dropped {
                tracing::warn!(event = "published_index_entry_dropped", entry = dropped.label(), reason = %dropped.reason);
            }
            entries.into_index()
        }))
    }

    fn entries(path: &Path, text: &str) -> Result<IndexEntries, IndexError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Document {
            schema_version: u64,
            snippets: Vec<serde_yaml_ng::Value>,
        }

        let document: Document =
            serde_yaml_ng::from_value(Self::prepared(path, text)?).map_err(|source| {
                IndexError::Parse {
                    path: path.into(),
                    source,
                }
            })?;
        debug_assert_eq!(document.schema_version, SCHEMA_VERSION);
        let mut out = IndexEntries::default();
        out.entries = decode_entries(document.snippets, &mut out.dropped);
        Ok(out)
    }

    /// Validates the index document's schema version before decoding its body:
    /// older or missing versions fail closed with rebuild guidance; newer ones
    /// fail closed directing to upgrade instrukt.
    fn prepared(path: &Path, text: &str) -> Result<serde_yaml_ng::Value, IndexError> {
        let map: serde_yaml_ng::Mapping =
            serde_yaml_ng::from_str(text).map_err(|source| IndexError::Parse {
                path: path.into(),
                source,
            })?;
        let value = serde_yaml_ng::Value::Mapping(map);
        let Some(found) = value
            .get("schema_version")
            .and_then(serde_yaml_ng::Value::as_u64)
        else {
            return Err(IndexError::OlderVersion {
                path: path.into(),
                found: 0,
                baseline: SCHEMA_VERSION,
            });
        };
        if found < SCHEMA_VERSION {
            return Err(IndexError::OlderVersion {
                path: path.into(),
                found,
                baseline: SCHEMA_VERSION,
            });
        }
        if found > SCHEMA_VERSION {
            return Err(IndexError::NewerVersion {
                path: path.into(),
                found,
                current: SCHEMA_VERSION,
            });
        }
        if value
            .get("snippets")
            .is_some_and(|entries| !entries.is_sequence())
        {
            return Err(IndexError::Parse {
                path: path.into(),
                source: <serde_yaml_ng::Error as serde::de::Error>::custom(
                    "snippets must be a YAML sequence",
                ),
            });
        }
        Ok(value)
    }

    fn parse(path: &Path, text: &str) -> Result<Self, IndexError> {
        let value = Self::prepared(path, text)?;
        serde_yaml_ng::from_value(value).map_err(|source| IndexError::Parse {
            path: path.into(),
            source,
        })
    }
}

/// The schema version this release writes and requires.
const SCHEMA_VERSION: u64 = 4;

fn decode_entries(
    values: Vec<serde_yaml_ng::Value>,
    dropped: &mut Vec<DroppedEntry>,
) -> Vec<IndexEntry> {
    values
        .into_iter()
        .filter_map(|value| {
            let id = value
                .get("id")
                .and_then(serde_yaml_ng::Value::as_str)
                .map(str::to_owned);
            match serde_yaml_ng::from_value::<IndexEntry>(value) {
                Ok(entry) => {
                    if let Some(raw) = entry.visibility.as_deref()
                        && crate::docs::Visibility::parse(raw).is_none()
                    {
                        dropped.push(DroppedEntry {
                            id: Some(entry.id.as_str().to_owned()),
                            reason: format!(
                                "invalid visibility `{raw}`: expected `local`, `internal`, or `public`"
                            ),
                        });
                        return None;
                    }
                    if let Some(jail) = entry.jail.as_ref()
                        && jail.tools.is_empty()
                    {
                        dropped.push(DroppedEntry {
                            id: Some(entry.id.as_str().to_owned()),
                            reason: "invalid jail declaration: `tools` must be non-empty".into(),
                        });
                        return None;
                    }
                    Some(entry)
                }
                Err(error) => {
                    dropped.push(DroppedEntry {
                        id,
                        reason: error.to_string(),
                    });
                    None
                }
            }
        })
        .collect()
}

/// The index's text; `None` when it does not exist.
fn read_text(path: &Path) -> Result<Option<String>, IndexError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(IndexError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The snippet entries of the index, each decoded on its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexEntries {
    pub entries: Vec<IndexEntry>,
    /// The entries this version could not decode.
    pub dropped: Vec<DroppedEntry>,
}

impl IndexEntries {
    pub fn into_index(self) -> GlobalIndex {
        GlobalIndex {
            schema_version: SCHEMA_VERSION,
            snippets: self.entries,
        }
    }
}

/// An index entry that was dropped: its id when it has one, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DroppedEntry {
    pub id: Option<String>,
    pub reason: String,
}

impl DroppedEntry {
    pub fn label(&self) -> &str {
        self.id.as_deref().unwrap_or("<missing id>")
    }
}

fn default_interruptible() -> bool {
    true
}

impl Default for GlobalIndex {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            snippets: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An index entry for a procedure `id` in `domain`, with `scope`,
    /// declaring `role`, pending `pending`'s delivering todo when given.
    fn procedure(id: &str, scope: &str, domain: &str, role: &str, pending: Option<&str>) -> String {
        let delivered_by =
            pending.map_or(String::new(), |slug| format!("  delivered_by: [{slug}]\n"));
        format!(
            "- id: {id}\n  description: A procedure.\n  type: procedure\n  scope: {scope}\n  domain: {domain}\n  path: {id}.md\n  source_project: demo\n  role: {role}\n{delivered_by}"
        )
    }

    fn index(entries: &[String]) -> GlobalIndex {
        GlobalIndex::parse(
            Path::new("index.yaml"),
            &format!(
                "schema_version: {SCHEMA_VERSION}\nsnippets:\n{}",
                entries.concat()
            ),
        )
        .unwrap()
    }

    #[test]
    fn a_role_is_answered_by_the_published_procedure_that_declares_it_and_its_pending_state() {
        let index = index(&[
            procedure(
                "project/demo/procedure/local",
                "local",
                "project",
                "helper",
                None,
            ),
            procedure("acme/procedure/other", "global", "acme", "reviewer", None),
            procedure(
                "general/procedure/helping",
                "global",
                "general",
                "helper",
                None,
            ),
            procedure(
                "acme/procedure/drafting",
                "global",
                "acme",
                "drafter",
                Some("draft-it"),
            ),
        ]);
        assert_eq!(
            index.procedures_declaring(&RoleName::parse("helper").unwrap()),
            [RoleProcedure::Delivered(&index.snippets[2])]
        );
        assert_eq!(
            index.procedures_declaring(&RoleName::parse("drafter").unwrap()),
            [RoleProcedure::Pending(&index.snippets[3])]
        );
        assert_eq!(
            index.procedures_declaring(&RoleName::parse("nobody").unwrap()),
            []
        );
    }

    #[test]
    fn an_entry_this_version_cannot_decode_is_dropped_and_named_beside_the_others() {
        let text = format!(
            "schema_version: {SCHEMA_VERSION}\nsnippets:\n{}- id: acme/procedure/broken\n  type: procedure\n- 7\n",
            procedure("acme/procedure/kept", "global", "acme", "helper", None)
        );
        let entries = GlobalIndex::entries(Path::new("index.yaml"), &text).unwrap();
        assert_eq!(
            entries
                .entries
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            ["acme/procedure/kept"]
        );
        insta::assert_debug_snapshot!(entries.dropped, @r#"
        [
            DroppedEntry {
                id: Some(
                    "acme/procedure/broken",
                ),
                reason: "missing field `description`",
            },
            DroppedEntry {
                id: None,
                reason: "invalid type: integer `7`, expected struct IndexEntry",
            },
        ]
        "#);
        assert!(matches!(
            GlobalIndex::entries(
                Path::new("index.yaml"),
                &format!("schema_version: {SCHEMA_VERSION}\nsnippets: 7\n"),
            ),
            Err(IndexError::Parse { .. })
        ));
    }

    #[test]
    fn older_and_missing_schema_versions_fail_closed_with_recovery_guidance() {
        for (input, expected_found) in [
            ("snippets: []\n", 0),
            ("schema_version: 1\nsnippets: []\n", 1),
            ("schema_version: 2\nsnippets: []\n", 2),
            ("schema_version: 3\nsnippets: []\n", 3),
        ] {
            let err = GlobalIndex::parse(Path::new("index.yaml"), input).unwrap_err();
            assert!(
                matches!(
                    err,
                    IndexError::OlderVersion {
                        found,
                        baseline: SCHEMA_VERSION,
                        ..
                    } if found == expected_found
                ),
                "{err:?}"
            );
            assert!(err.to_string().contains("instrukt sync"), "{err}");
        }
    }

    #[test]
    fn a_newer_index_does_not_require_this_versions_body_shape() {
        let newer = "schema_version: 5\nfuture_field: future_value\n";
        let err = GlobalIndex::parse(Path::new("index.yaml"), newer).unwrap_err();
        assert!(
            matches!(
                err,
                IndexError::NewerVersion {
                    found: 5,
                    current: SCHEMA_VERSION,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn visibility_decodes_all_levels_defaults_when_omitted_and_drops_corrupt_entries() {
        use crate::docs::Visibility;

        let yaml = "schema_version: 4
snippets:
- id: acme/policy/local-only
  description: Local.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/local-only.md
  source_project: demo
  visibility: local
- id: acme/policy/internal-explicit
  description: Internal.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/internal-explicit.md
  source_project: demo
  visibility: internal
- id: acme/policy/internal-omitted
  description: Omitted.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/internal-omitted.md
  source_project: demo
- id: acme/policy/public-doc
  description: Public.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/public-doc.md
  source_project: demo
  visibility: public
- id: acme/policy/corrupt-vis
  description: Corrupt.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/corrupt-vis.md
  source_project: demo
  visibility: secret
- id: acme/policy/empty-vis
  description: Empty.
  type: policy
  scope: global
  domain: acme
  path: acme/policy/empty-vis.md
  source_project: demo
  visibility: ''
";
        let loaded = GlobalIndex::entries(Path::new("index.yaml"), yaml).unwrap();
        let levels: Vec<(&str, Visibility)> = loaded
            .entries
            .iter()
            .map(|e| (e.id.as_str(), e.visibility_level()))
            .collect();
        assert_eq!(
            levels,
            [
                ("acme/policy/local-only", Visibility::Local),
                ("acme/policy/internal-explicit", Visibility::Internal),
                ("acme/policy/internal-omitted", Visibility::Internal),
                ("acme/policy/public-doc", Visibility::Public),
            ]
        );
        assert_eq!(loaded.dropped.len(), 2);
        assert_eq!(
            loaded.dropped[0].id.as_deref(),
            Some("acme/policy/corrupt-vis")
        );
        assert_eq!(
            loaded.dropped[1].id.as_deref(),
            Some("acme/policy/empty-vis")
        );
    }
}
