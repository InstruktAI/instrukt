//! Owned and registered-project root labeling and local resolution for
//! disk-headroom reporting (`project/instrukt/spec/feature/runner/host-resource-admission`,
//! `project/instrukt/spec/feature/runner/module-installation`).
//!
//! Opaque labels keep project names and machine-local paths out of events and
//! external operator alerts (`system/policy/information-boundaries`), while
//! local `instrukt events status` joins them back to current home/project paths.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::publication::PublishedRecord;
use serde::Serialize;

const PROJECT_ROOT_PREFIX: &str = "project:";
const PROJECT_ROOT_HEX_LEN: usize = 16;
const PROJECT_ROOT_NAMESPACE: &str = "disk_headroom_project_root_v1";

type HomeRootResolver = fn(&Home) -> PathBuf;

/// Fixed owned home directory labels and their path resolvers under [`Home`].
pub(crate) const HOME_ROOTS: &[(&str, HomeRootResolver)] = &[
    ("home", home_root_path),
    ("home:state", Home::state_dir),
    ("home:backups", home_backups_dir),
    ("home:cache", home_cache_dir),
    ("home:companies", Home::companies_dir),
    ("home:workspaces", Home::workspaces_dir),
    ("home:docs", Home::docs_dir),
    ("home:rendered", Home::rendered_dir),
    ("home:platform", Home::platform_dir),
    ("home:locks", Home::locks_dir),
];

fn home_root_path(home: &Home) -> PathBuf {
    home.root().to_path_buf()
}

fn home_backups_dir(home: &Home) -> PathBuf {
    home.root().join("backups")
}

fn home_cache_dir(home: &Home) -> PathBuf {
    home.root().join("cache")
}

/// Whether `label` fits the closed opaque root-reference grammar admitted in
/// `instrukt.upkeep.disk_headroom.stalled` events and operator alerts.
pub fn is_valid_root_label(label: &str) -> bool {
    if HOME_ROOTS.iter().any(|(known, _)| *known == label) {
        return true;
    }
    let Some(hex_part) = label.strip_prefix(PROJECT_ROOT_PREFIX) else {
        return false;
    };
    hex_part.len() == PROJECT_ROOT_HEX_LEN
        && hex_part
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Deterministic opaque label (`project:<16-hex>`) for a registered project
/// checkout on this computer, length-framed over its slug, lossless checkout
/// bytes, device ID, and inode number.
pub fn project_root_label(slug: &ProjectSlug, checkout: &Path, dev: u64, ino: u64) -> String {
    let checkout_hex = hex::encode(checkout.as_os_str().as_encoded_bytes());
    let dev_text = dev.to_string();
    let ino_text = ino.to_string();
    let digest = crate::events::occurrence_id(&[
        PROJECT_ROOT_NAMESPACE,
        slug.as_str(),
        &checkout_hex,
        &dev_text,
        &ino_text,
    ]);
    format!("{PROJECT_ROOT_PREFIX}{}", &digest[..PROJECT_ROOT_HEX_LEN])
}

/// Local resolution of an opaque root label from a stored disk-headroom event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "resolution", rename_all = "snake_case")]
pub enum ResolvedRoot {
    /// Matched a fixed owned directory under the local home on the recorded device.
    Home { path: PathBuf },
    /// Uniquely matched a currently registered project checkout on the recorded device.
    Project {
        project: ProjectSlug,
        checkout: PathBuf,
    },
    /// No unambiguous current home directory or registered checkout on the recorded device matched.
    Unresolved { reason: String },
}

/// Resolves an opaque root label locally against `home` and `records` on
/// `device`. Event labels are never interpreted as filesystem paths.
pub fn resolve_local_root(
    home: &Home,
    records: &[PublishedRecord],
    device: u64,
    label: &str,
) -> ResolvedRoot {
    if let Some((_, resolver)) = HOME_ROOTS.iter().find(|(known, _)| *known == label) {
        let path = resolver(home);
        return match std::fs::metadata(&path) {
            Ok(meta) if meta.dev() == device => ResolvedRoot::Home { path },
            Ok(_) => ResolvedRoot::Unresolved {
                reason: "home directory is now on a different device".into(),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ResolvedRoot::Unresolved {
                reason: "home directory is not present".into(),
            },
            Err(_) => ResolvedRoot::Unresolved {
                reason: "home directory metadata is unreadable".into(),
            },
        };
    }
    if label.starts_with(PROJECT_ROOT_PREFIX) && is_valid_root_label(label) {
        let mut matches = Vec::new();
        let mut had_unreadable = false;
        for record in records {
            match std::fs::metadata(&record.checkout) {
                Ok(meta) if meta.is_dir() && meta.dev() == device => {
                    if project_root_label(&record.project, &record.checkout, meta.dev(), meta.ino())
                        == label
                    {
                        matches.push((record.project.clone(), record.checkout.clone()));
                    }
                }
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) => {}
                Err(_) => had_unreadable = true,
            }
        }
        return match matches.len() {
            1 => {
                if let Some((project, checkout)) = matches.into_iter().next() {
                    ResolvedRoot::Project { project, checkout }
                } else {
                    ResolvedRoot::Unresolved {
                        reason: "no current registered checkout matches this reference".into(),
                    }
                }
            }
            0 => ResolvedRoot::Unresolved {
                reason: if had_unreadable {
                    "no readable registered checkout on this device matches this reference".into()
                } else {
                    "no current registered checkout on this device matches this reference".into()
                },
            },
            _ => ResolvedRoot::Unresolved {
                reason: "multiple registered checkouts match this reference".into(),
            },
        };
    }
    ResolvedRoot::Unresolved {
        reason: "unrecognized root reference".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::ids::CommitSha;

    #[test]
    fn valid_root_label_accepts_fixed_home_and_16_hex_project_labels_only() {
        for (label, _) in HOME_ROOTS {
            assert!(is_valid_root_label(label), "home label {label}");
        }
        assert!(is_valid_root_label("project:0123456789abcdef"));

        for bad in [
            "",
            "home:other",
            "home/../etc",
            "project:",
            "project:0123456789abcde",
            "project:0123456789abcdef0",
            "project:0123456789ABCDEF",
            "project:demo",
            "/Users/someone/repo",
            "home\nstate",
        ] {
            assert!(!is_valid_root_label(bad), "expected rejection for {bad:?}");
        }
    }

    #[test]
    fn project_root_label_is_deterministic_opaque_and_sensitive_to_identity_parts()
    -> Result<(), Box<dyn std::error::Error>> {
        let slug = ProjectSlug::parse("secret-client-repo")?;
        let path = Path::new("/private/workspaces/secret-client-repo");
        let label = project_root_label(&slug, path, 42, 99);
        assert!(is_valid_root_label(&label));
        assert!(!label.contains("secret"));
        assert!(!label.contains("private"));
        assert_eq!(label, project_root_label(&slug, path, 42, 99));
        assert_ne!(label, project_root_label(&slug, path, 42, 100));
        assert_ne!(label, project_root_label(&slug, path, 43, 99));
        assert_ne!(
            label,
            project_root_label(&ProjectSlug::parse("other-repo")?, path, 42, 99)
        );
        Ok(())
    }

    #[test]
    fn resolve_local_root_matches_home_and_registered_projects_and_reports_unresolved()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir())?;
        let checkout = dir.path().join("demo-checkout");
        std::fs::create_dir_all(&checkout)?;

        let home_meta = std::fs::metadata(home.state_dir())?;
        let checkout_meta = std::fs::metadata(&checkout)?;
        let slug = ProjectSlug::parse("demo")?;
        let proj_label =
            project_root_label(&slug, &checkout, checkout_meta.dev(), checkout_meta.ino());
        let record = PublishedRecord {
            project: slug.clone(),
            commit: CommitSha::parse(&"a".repeat(40))?,
            checkout: checkout.clone(),
            remote: None,
        };

        assert_eq!(
            resolve_local_root(
                &home,
                std::slice::from_ref(&record),
                home_meta.dev(),
                "home:state"
            ),
            ResolvedRoot::Home {
                path: home.state_dir()
            }
        );
        assert!(matches!(
            resolve_local_root(
                &home,
                std::slice::from_ref(&record),
                home_meta.dev().wrapping_add(1),
                "home:state"
            ),
            ResolvedRoot::Unresolved { .. }
        ));
        assert_eq!(
            resolve_local_root(
                &home,
                std::slice::from_ref(&record),
                checkout_meta.dev(),
                &proj_label
            ),
            ResolvedRoot::Project {
                project: slug,
                checkout: checkout.clone(),
            }
        );

        // Moving/removing checkout reports unresolved rather than failing.
        std::fs::remove_dir_all(&checkout)?;
        assert!(matches!(
            resolve_local_root(&home, &[record], checkout_meta.dev(), &proj_label),
            ResolvedRoot::Unresolved { .. }
        ));
        Ok(())
    }
}
