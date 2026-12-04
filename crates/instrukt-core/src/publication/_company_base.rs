//! Publication's immutable release source, decoded through the ordinary docs model.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::Utf8Error;

use include_dir::{Dir, include_dir};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::docs::{
    Corpus, DomainIndex, INDEX_FILE, Position, PositionIndex, PositionSchema, SCHEMA_FILE,
    SourceFile,
};
use crate::ids::{DomainName, IdError};

pub(super) const ROOT: &str = env!("INSTRUKT_COMPANY_BASE_ROOT");
pub(super) const UNIT_ROOT: &str = env!("INSTRUKT_COMPANY_BASE_UNITS");
static BASE: Dir<'static> = include_dir!("$INSTRUKT_COMPANY_BASE_DIRECTORY");
#[cfg(company_base_units)]
static UNITS: Dir<'static> = include_dir!("$INSTRUKT_COMPANY_BASE_UNIT_DIRECTORY");

/// Authored company usage text, before a consumer supplies company identity.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanyUsage {
    pub plugin_description: String,
    pub skill_description: String,
}

impl CompanyUsage {
    /// The identity slot the authored metadata declares.
    pub const COMPANY_NAME_SLOT: &str = "{{company_name}}";
}

/// Canonical release data; composition and output locations belong to its consumer.
#[derive(Debug)]
pub struct CompanyBaseSource {
    files: BTreeMap<String, &'static [u8]>,
    domain: DomainName,
    sources: Vec<SourceFile>,
    corpus: Corpus,
    index_text: &'static str,
    index: DomainIndex,
    schema: Option<PositionSchema>,
    usage: CompanyUsage,
    digest: String,
}

impl CompanyBaseSource {
    /// Every supplied asset, keyed by its canonical repository-relative path.
    pub fn files(&self) -> &BTreeMap<String, &'static [u8]> {
        &self.files
    }

    /// The domain the base's canonical identities belong to.
    pub fn domain(&self) -> &DomainName {
        &self.domain
    }

    pub fn sources(&self) -> &[SourceFile] {
        &self.sources
    }

    /// Ordinary parsed snippets and their canonical identities, with no published home.
    pub fn corpus(&self) -> &Corpus {
        &self.corpus
    }

    pub fn index_text(&self) -> &str {
        self.index_text
    }

    pub fn index(&self) -> &DomainIndex {
        &self.index
    }

    pub fn schema(&self) -> Option<&PositionSchema> {
        self.schema.as_ref()
    }

    /// Associated unit bytes, without an eligibility or currency decision.
    pub fn unit_assets(&self) -> BTreeMap<&str, &'static [u8]> {
        let prefix = format!("{UNIT_ROOT}/");
        self.files
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .map(|(path, bytes)| (path.as_str(), *bytes))
            .collect()
    }

    pub fn usage(&self) -> &CompanyUsage {
        &self.usage
    }

    pub fn release_version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    /// SHA-256 of the complete sorted, length-framed path-and-byte inventory.
    pub fn inventory_digest(&self) -> &str {
        &self.digest
    }
}

/// The canonical release source cannot be constructed.
#[derive(Debug, thiserror::Error)]
pub enum CompanyBaseError {
    #[error("{path}: required release asset is absent")]
    Missing { path: String },
    #[error("{}: compiled asset path is not UTF-8", path.display())]
    Path { path: PathBuf },
    #[error("{path}: release asset is not UTF-8: {source}")]
    Text { path: String, source: Utf8Error },
    #[error("{path}: cannot decode release source: {source}")]
    Parse {
        path: String,
        source: serde_yaml_ng::Error,
    },
    #[error("{ROOT}: invalid source domain: {0}")]
    Domain(#[source] IdError),
}

/// Loads the compiled company base without configuration, filesystem or home reads.
/// Canonical build/CI validation admits its assets; this query performs typed decoding.
pub fn company_base_source() -> Result<CompanyBaseSource, CompanyBaseError> {
    let mut files = BTreeMap::new();
    collect_files(&BASE, ROOT, &mut files)?;
    #[cfg(company_base_units)]
    collect_files(&UNITS, UNIT_ROOT, &mut files)?;

    let index_path = format!("{ROOT}/{INDEX_FILE}");
    let index_text = required_text(&files, &index_path)?;
    let domain = DomainName::parse(ROOT.trim_start_matches("docs/domain/"))
        .map_err(CompanyBaseError::Domain)?;
    let position = Position::Domain(domain.clone());
    let PositionIndex::Domain(index) =
        PositionIndex::parse(&position, index_text).map_err(|source| CompanyBaseError::Parse {
            path: index_path,
            source,
        })?
    else {
        unreachable!("a domain position reads a domain index")
    };

    let schema_path = format!("{ROOT}/{SCHEMA_FILE}");
    let schema = if files.contains_key(&schema_path) {
        Some(
            PositionSchema::parse(required_text(&files, &schema_path)?).map_err(|source| {
                CompanyBaseError::Parse {
                    path: schema_path,
                    source,
                }
            })?,
        )
    } else {
        None
    };
    let usage_path = format!("{ROOT}/_publication/company.yaml");
    let usage = serde_yaml_ng::from_str(required_text(&files, &usage_path)?).map_err(|source| {
        CompanyBaseError::Parse {
            path: usage_path,
            source,
        }
    })?;
    let prefix = format!("{ROOT}/");
    let sources = files
        .keys()
        .filter(|path| path.starts_with(&prefix) && path.ends_with(".md"))
        .map(|path| {
            Ok(SourceFile {
                path: path.clone(),
                text: required_text(&files, path)?.to_owned(),
            })
        })
        .collect::<Result<Vec<_>, CompanyBaseError>>()?;
    let corpus = Corpus::from_sources(None, None, sources.iter().cloned());
    let digest = inventory_digest(&files);
    Ok(CompanyBaseSource {
        files,
        domain,
        sources,
        corpus,
        index_text,
        index,
        schema,
        usage,
        digest,
    })
}

fn collect_files(
    directory: &'static Dir<'static>,
    root: &str,
    files: &mut BTreeMap<String, &'static [u8]>,
) -> Result<(), CompanyBaseError> {
    for file in directory.files() {
        let relative = file.path().to_str().ok_or_else(|| CompanyBaseError::Path {
            path: PathBuf::from(root).join(file.path()),
        })?;
        files.insert(format!("{root}/{relative}"), file.contents());
    }
    for child in directory.dirs() {
        collect_files(child, root, files)?;
    }
    Ok(())
}

fn required_text(
    files: &BTreeMap<String, &'static [u8]>,
    path: &str,
) -> Result<&'static str, CompanyBaseError> {
    let bytes = files
        .get(path)
        .copied()
        .ok_or_else(|| CompanyBaseError::Missing {
            path: path.to_owned(),
        })?;
    std::str::from_utf8(bytes).map_err(|source| CompanyBaseError::Text {
        path: path.to_owned(),
        source,
    })
}

fn inventory_digest(files: &BTreeMap<String, &[u8]>) -> String {
    let mut hash = Sha256::new();
    for (path, bytes) in files {
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    hex::encode(hash.finalize())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::inventory_digest;
    use crate::docs::Corpus;
    use crate::publication::company_base_source;

    // Compiler/API smoke: the released source connects to the ordinary model.
    #[test]
    fn the_release_selection_and_its_prerequisites_resolve_from_the_supplied_sources() {
        let base = company_base_source().unwrap();
        let corpus = Corpus::from_sources(None, None, base.sources().iter().cloned());
        assert!(!base.index().expanded.is_empty());
        let triggered: Vec<_> = corpus
            .snippets()
            .iter()
            .filter(|snippet| {
                snippet
                    .current()
                    .frontmatter()
                    .entry
                    .activation_trigger
                    .is_some()
            })
            .map(|snippet| snippet.id().clone())
            .collect();
        assert!(!triggered.is_empty());
        let mut prerequisite_seen = false;
        for id in base
            .index()
            .expanded
            .iter()
            .chain(&base.index().listed)
            .chain(&triggered)
        {
            let snippet = corpus.snippet(id).unwrap();
            for reference in snippet.current().required_reads() {
                prerequisite_seen = true;
                assert!(corpus.resolves(reference.target.as_ref().unwrap()));
            }
        }
        assert!(prerequisite_seen);
    }

    #[test]
    fn inventory_identity_preserves_the_boundary_between_a_path_and_its_bytes() {
        let first = BTreeMap::from([("a".to_owned(), b"bc".as_slice())]);
        let second = BTreeMap::from([("ab".to_owned(), b"c".as_slice())]);
        assert_ne!(inventory_digest(&first), inventory_digest(&second));
    }
}
