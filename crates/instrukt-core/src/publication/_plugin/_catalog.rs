//! A repository's plugin catalog: reading it, and the version a managed
//! entry holds (from an earlier rendering's manifest where the entry holds
//! none).

use serde_json::Value as Json;

use super::super::_source::Committed;
use super::super::PublicationError;
use super::{CATALOG, PluginVersion};

/// The manifest an earlier rendering of the plugin `name` wrote, from the
/// repository's root: read for its version alone, never written or removed.
pub(in crate::publication) fn earlier_manifest(name: &str) -> String {
    format!("plugins/{name}/.claude-plugin/plugin.json")
}

/// Whether the repository path `path` is an earlier rendering's manifest
/// ([`earlier_manifest`]) of some plugin.
pub(in crate::publication) fn is_earlier_manifest(path: &str) -> bool {
    path.strip_prefix("plugins/")
        .and_then(|rest| rest.strip_suffix("/.claude-plugin/plugin.json"))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// The catalog `document`'s entry `name`, or `None` when it lists none.
pub(super) fn entry_named<'a>(document: &'a Json, name: &str) -> Option<&'a Json> {
    document["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry.get("name").and_then(Json::as_str) == Some(name))
}

/// The version the catalog `document`'s entry `name` holds: `None` when it
/// lists no entry of that name. An entry an earlier rendering wrote holds no
/// version: the version of the manifest that rendering left in `tree`
/// ([`earlier_manifest`]) is the one held. The error is the entry's version
/// as written when it is not three numbers, or `None` when it holds none and
/// no such manifest of three numbers stands in.
pub(super) fn held_version(
    tree: &Committed,
    document: &Json,
    name: &str,
) -> Result<Option<PluginVersion>, Option<String>> {
    let Some(entry) = entry_named(document, name) else {
        return Ok(None);
    };
    match entry.get("version") {
        Some(Json::String(text)) => PluginVersion::parse(text)
            .map(Some)
            .ok_or_else(|| Some(text.clone())),
        Some(other) => Err(Some(other.to_string())),
        None => tree
            .file(&earlier_manifest(name))
            .and_then(|bytes| serde_json::from_slice::<Json>(bytes).ok())
            .and_then(|manifest| manifest.get("version")?.as_str().map(PluginVersion::parse))
            .flatten()
            .map(Some)
            .ok_or(None),
    }
}

/// `value` as one JSON document: indented by two spaces, ending in one
/// newline.
pub(super) fn json_document(value: &Json, file: &str) -> Result<String, PublicationError> {
    serde_json::to_string_pretty(value)
        .map(|text| format!("{text}\n"))
        .map_err(|err| PublicationError::Rendering {
            file: file.to_owned(),
            reason: err.to_string(),
        })
}

/// The catalog the view holds, as read, with its bytes; `None` when it
/// holds none, or the finding that it is no JSON object holding a list of
/// plugins.
pub(super) fn read_catalog(tree: &Committed) -> Result<Option<(Json, &[u8])>, String> {
    let Some(bytes) = tree.file(CATALOG) else {
        return Ok(None);
    };
    let document = match serde_json::from_slice::<Json>(bytes) {
        Ok(document @ Json::Object(_)) => document,
        Ok(_) => return Err("it is not a JSON object".to_owned()),
        Err(err) => return Err(format!("it is not JSON: {err}")),
    };
    if !matches!(document.get("plugins"), Some(Json::Array(_))) {
        return Err("it holds no `plugins` list".to_owned());
    }
    Ok(Some((document, bytes)))
}
