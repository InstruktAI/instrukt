//! Compiled platform documentation carried inside the `instrukt` binary.
//!
//! Contains `docs/system/**`, every ordinary `docs/domain/<x>/**` except
//! `company-base` (which keeps its separate company-skill release path), and
//! their matching `docs/_compressed/**` unit trees.

use std::sync::OnceLock;

use include_dir::{Dir, include_dir};

static SYSTEM: Dir<'static> = include_dir!("$INSTRUKT_PLATFORM_SYSTEM_DIR");
static DOMAINS: Dir<'static> = include_dir!("$INSTRUKT_PLATFORM_DOMAINS_DIR");
#[cfg(platform_compressed_system)]
static COMPRESSED_SYSTEM: Dir<'static> = include_dir!("$INSTRUKT_PLATFORM_COMPRESSED_SYSTEM_DIR");
#[cfg(platform_compressed_domains)]
static COMPRESSED_DOMAINS: Dir<'static> = include_dir!("$INSTRUKT_PLATFORM_COMPRESSED_DOMAINS_DIR");

const EXCLUDED_DOMAIN: &str = "company-base";

/// Every release-carried platform documentation file, sorted by canonical
/// repository-relative POSIX path.
pub fn files() -> &'static [(String, &'static [u8])] {
    static INVENTORY: OnceLock<Vec<(String, &'static [u8])>> = OnceLock::new();
    INVENTORY.get_or_init(|| {
        let mut out = Vec::new();
        collect_all("docs/system", &SYSTEM, &mut out);
        collect_domains("docs/domain", &DOMAINS, &mut out);
        #[cfg(platform_compressed_system)]
        collect_all("docs/_compressed/system", &COMPRESSED_SYSTEM, &mut out);
        #[cfg(platform_compressed_domains)]
        collect_domains("docs/_compressed/domain", &COMPRESSED_DOMAINS, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    })
}

fn collect_domains(prefix: &str, dir: &Dir<'static>, out: &mut Vec<(String, &'static [u8])>) {
    for sub in dir.dirs() {
        let Some(name) = sub.path().file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == EXCLUDED_DOMAIN || name.starts_with('_') {
            continue;
        }
        collect_all(prefix, sub, out);
    }
}

fn collect_all(prefix: &str, dir: &Dir<'static>, out: &mut Vec<(String, &'static [u8])>) {
    for file in dir.files() {
        let rel = file.path().to_string_lossy().replace('\\', "/");
        out.push((format!("{prefix}/{rel}"), file.contents()));
    }
    for sub in dir.dirs() {
        collect_all(prefix, sub, out);
    }
}

#[cfg(test)]
mod tests {
    use super::files;

    #[test]
    fn embedded_inventory_is_sorted_unique_and_holds_core_platform_positions() {
        let files = files();
        assert!(!files.is_empty());
        for pair in files.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "expected strictly sorted paths, found `{}` before `{}`",
                pair[0].0,
                pair[1].0
            );
        }
        let has = |path: &str| files.iter().any(|(p, _)| p == path);
        assert!(has("docs/system/index.yaml"));
        assert!(has("docs/domain/general/index.yaml"));
        assert!(has("docs/domain/sdlc/index.yaml"));
        assert!(has("docs/domain/sdlc/workflow/workflow.yaml"));
        assert!(has("docs/domain/company/index.yaml"));
        assert!(has("docs/domain/marketing/index.yaml"));
    }

    #[test]
    fn embedded_inventory_excludes_company_base_and_project_docs() {
        for (path, _) in files() {
            assert!(
                !path.starts_with("docs/domain/company-base/"),
                "company-base must not be in platform docs: {path}"
            );
            assert!(
                !path.starts_with("docs/_compressed/domain/company-base/"),
                "company-base units must not be in platform docs: {path}"
            );
            assert!(
                !path.starts_with("docs/project/"),
                "project docs must not be in platform docs: {path}"
            );
            assert!(
                !path.starts_with("docs/_compressed/project/"),
                "project units must not be in platform docs: {path}"
            );
        }
    }
}
