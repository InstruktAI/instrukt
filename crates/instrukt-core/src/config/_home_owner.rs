//! Whose environment a home is
//! (`project/instrukt/spec/feature/configuration/company-homes`): a home
//! beside a company's settings document is that company's.

use std::path::Path;

use serde_yaml_ng::Value;

use super::{COMPANY_DOCUMENT, CONFIG_FILE_NAME, RootDocument, classify_root};
use crate::home::Home;
use crate::ids::ProjectSlug;

/// Whose environment a home is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeOwner {
    /// The developer's or operator's own.
    Operator,
    Company(ProjectSlug),
}

/// Whose environment `home` is. Fails with the reason where that cannot be
/// told, which a caller treats as a company's.
pub fn home_owner(home: &Home) -> Result<HomeOwner, String> {
    let parent = home.root().parent().ok_or("the home has no parent")?;
    if let Some(settings) = read(&parent.join(COMPANY_DOCUMENT))? {
        let named = serde_yaml_ng::from_slice::<Value>(&settings)
            .ok()
            .and_then(|document| ProjectSlug::parse(document.get("company")?.as_str()?).ok());
        return named
            .map(HomeOwner::Company)
            .ok_or_else(|| "company settings have no valid identity".to_owned());
    }
    match classify_root(read(&parent.join(CONFIG_FILE_NAME))?.as_deref()) {
        RootDocument::ProjectLayer {
            company_repository: true,
            ..
        } => Err("company settings are unavailable".to_owned()),
        RootDocument::Unreadable(_) => Err("whose home this is cannot be read".to_owned()),
        _ => Ok(HomeOwner::Operator),
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let linked = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if linked {
        return Err("the document that tells whose home this is is a symbolic link".to_owned());
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}
