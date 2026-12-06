//! Skills published at a repository's root and their plugin catalog
//! (`project/instrukt/spec/feature/publication/domain-plugin`,
//! `project/instrukt/spec/feature/publication/company-plugin`): the layout
//! every skill shares, the content-change version its catalog entry carries,
//! the catalog itself ([`_catalog`]) and the one repository-wide skill plan
//! ([`_skills`]).

use std::collections::BTreeMap;

mod _catalog;
mod _skills;

pub(super) use _catalog::is_earlier_manifest;

pub use _skills::{SkillCleanup, SkillDrift, SkillFinding, SkillPlan};
pub(super) use _skills::{plan as plan_skills, skill_folder};

/// The folder below a repository's root that holds its skills.
pub(super) const SKILLS: &str = "skills";

/// The repository's plugin catalog, from its root.
pub(super) const CATALOG: &str = ".claude-plugin/marketplace.json";

/// A skill's main file, inside the skill's folder.
const SKILL_FILE: &str = "SKILL.md";

/// The folder of a skill that holds each document carried as a file of
/// its own.
const REFERENCES: &str = "references";

/// A plugin's version: three numbers, of which instrukt raises only the
/// last. Each number is held as the ASCII digits it is written with, so the
/// first two stay exactly what the catalog entry holds and the last has no
/// bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginVersion {
    /// The first two numbers with the dot between them, as written.
    series: String,
    /// The last number's digits, as written.
    patch: String,
}

impl PluginVersion {
    /// `text` as three numbers joined by dots, each of ASCII digits only;
    /// `None` for anything else.
    fn parse(text: &str) -> Option<Self> {
        let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let (series, patch) = text.rsplit_once('.')?;
        let (major, minor) = series.split_once('.')?;
        [major, minor, patch].into_iter().all(number).then(|| Self {
            series: series.to_owned(),
            patch: patch.to_owned(),
        })
    }

    /// The version a plugin starts from where the repository's catalog
    /// holds no entry for it: 0.1.0.
    fn first() -> Self {
        Self {
            series: "0.1".to_owned(),
            patch: "0".to_owned(),
        }
    }

    /// This version with its last number raised by one, the first two as
    /// they are.
    fn raised(&self) -> Self {
        let mut digits = self.patch.clone().into_bytes();
        let mut carry = true;
        for digit in digits.iter_mut().rev() {
            if *digit == b'9' {
                *digit = b'0';
            } else {
                *digit += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
        Self {
            series: self.series.clone(),
            patch: digits.into_iter().map(char::from).collect(),
        }
    }
}

impl std::fmt::Display for PluginVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.series, self.patch)
    }
}

/// Whether `link` is `place` or a folder above it.
fn on_the_way(link: &str, place: &str) -> bool {
    place == link
        || place
            .strip_prefix(link)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether `link` lies inside the folder `folder`.
fn within(link: &str, folder: &str) -> bool {
    link.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether the rendering `files` is what `holds` holds, file for file.
fn same(files: &BTreeMap<String, String>, holds: &BTreeMap<String, &[u8]>) -> bool {
    files.len() == holds.len()
        && files
            .iter()
            .all(|(path, text)| holds.get(path) == Some(&text.as_bytes()))
}

/// The path of the file `to` relative to the folder of the file `from`,
/// both relative to one folder.
fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').collect();
    let from = &from[..from.len().saturating_sub(1)];
    let to: Vec<&str> = to.split('/').collect();
    let common = from
        .iter()
        .zip(&to)
        .take_while(|(a, b)| a == b)
        .count()
        .min(to.len().saturating_sub(1));
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    parts.join("/")
}

#[cfg(test)]
mod tests;
