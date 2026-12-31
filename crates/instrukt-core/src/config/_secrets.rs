//! Protected, literal secret storage: the machine's file and each company
//! home's own. No environment fallback.
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::Duration;

use zeroize::Zeroizing;

use super::ConfigError;
use crate::{
    fsx::{LockGuard, atomic_write_with_permissions},
    home::Home,
    ids::ProjectSlug,
};

/// A resolved secret value held in memory for I/O only: redacted in `Debug`,
/// zeroized on drop, and never serializable.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(Zeroizing<String>);

impl SecretValue {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

pub(super) fn reference(text: &str) -> Option<&str> {
    let name = text.strip_prefix("${")?.strip_suffix('}')?;
    valid_name(name).then_some(name)
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The protected file a `${NAME}` reference resolves from: the machine's
/// one secrets file, or a company home's own. Neither falls back to the
/// other, to the process environment or to any `.env`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSource {
    /// `~/.instrukt/secrets.env`.
    Machine,
    /// `~/.instrukt/companies/<name>/secrets.env`.
    Company(ProjectSlug),
}

impl SecretSource {
    fn path(&self, home: &Home) -> PathBuf {
        match self {
            SecretSource::Machine => home.secrets_file(),
            SecretSource::Company(name) => home.company_secrets_file(name),
        }
    }

    /// The home whose file it is, as diagnostics name it.
    pub(super) fn label(&self) -> String {
        match self {
            SecretSource::Machine => "machine-local secrets.env".into(),
            SecretSource::Company(name) => format!("company {name} secrets.env"),
        }
    }

    fn lock(&self) -> String {
        match self {
            SecretSource::Machine => "secrets.lock".into(),
            SecretSource::Company(name) => format!("secrets-company-{name}.lock"),
        }
    }

    /// The lock file path serializing writes to this secrets file under `home`.
    pub fn lock_path(&self, home: &Home) -> PathBuf {
        home.locks_dir().join(self.lock())
    }
}

fn error(source: &SecretSource, reference: &str, cause: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: reference.into(),
        message: format!("{}: {cause}", source.label()),
    }
}

fn read(
    home: &Home,
    source: &SecretSource,
    name: &str,
) -> Result<BTreeMap<String, String>, ConfigError> {
    read_values(home, source).map_err(|cause| error(source, name, cause))
}

/// The values of `source`'s file, or why it cannot be read.
fn read_values(
    home: &Home,
    source: &SecretSource,
) -> Result<BTreeMap<String, String>, &'static str> {
    let path = source.path(home);
    let link = std::fs::symlink_metadata(&path).map_err(|_| "missing or unreadable file")?;
    if !link.file_type().is_file() {
        return Err("expected a regular owner-only file");
    }
    let mut file = std::fs::File::open(&path).map_err(|_| "unreadable file")?;
    let metadata = file.metadata().map_err(|_| "cannot inspect permissions")?;
    let owner = rustix::process::geteuid().as_raw();
    if metadata.uid() != owner || metadata.mode() & 0o077 != 0 || metadata.mode() & 0o400 == 0 {
        return Err("file must be readable by its owner only (chmod 600)");
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|_| "unreadable UTF-8 file")?;
    // Escape interpolation before dotenv parsing: stored material is literal.
    let literal = literal_values(&text);
    dotenvy::from_read_iter(literal.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|_| "malformed secret file")
}

/// One read of a secrets file, from which every reference resolves: what is
/// judged and what is used are then the same values.
pub(crate) struct SecretSnapshot {
    source: SecretSource,
    values: Result<BTreeMap<String, String>, &'static str>,
}

impl SecretSnapshot {
    pub(crate) fn read(home: &Home, source: &SecretSource) -> Self {
        Self {
            source: source.clone(),
            values: read_values(home, source),
        }
    }

    /// As [`resolve_secret_from`], from this read.
    pub(crate) fn resolve(&self, reference_text: &str) -> Result<String, ConfigError> {
        let name = reference(reference_text)
            .ok_or_else(|| error(&self.source, "secret reference", "expected exact ${NAME}"))?;
        let values = self
            .values
            .as_ref()
            .map_err(|cause| error(&self.source, reference_text, cause))?;
        values
            .get(name)
            .filter(|v| !v.trim().is_empty())
            .cloned()
            .ok_or_else(|| {
                error(
                    &self.source,
                    reference_text,
                    "missing or blank required value",
                )
            })
    }
}

/// Whether `value` is a nonempty bearer token composed solely of visible ASCII
/// (`0x21..=0x7E`, no whitespace or control characters).
pub(super) fn is_valid_bearer_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// Resolve a reference from the machine's protected secrets file.
pub fn resolve_secret(home: &Home, reference_text: &str) -> Result<String, ConfigError> {
    resolve_secret_from(home, &SecretSource::Machine, reference_text)
}

/// Resolve a reference from `source` alone.
pub fn resolve_secret_from(
    home: &Home,
    source: &SecretSource,
    reference_text: &str,
) -> Result<String, ConfigError> {
    let name = reference(reference_text)
        .ok_or_else(|| error(source, "secret reference", "expected exact ${NAME}"))?;
    read(home, source, reference_text)?
        .remove(name)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| error(source, reference_text, "missing or blank required value"))
}

fn read_existing_values(
    home: &Home,
    source: &SecretSource,
    name: &str,
) -> Result<BTreeMap<String, String>, ConfigError> {
    let path = source.path(home);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => read(home, source, name),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(error(source, name, "cannot inspect file")),
    }
}

fn write_secret_values(
    home: &Home,
    source: &SecretSource,
    name: &str,
    values: &BTreeMap<String, String>,
) -> Result<(), ConfigError> {
    let text = Zeroizing::new(
        values
            .iter()
            .map(|(k, v)| {
                // dotenv double quotes support multiline material and escaped quotes.
                let escaped = v
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('$', "\\$");
                format!("{k}=\"{escaped}\"\n")
            })
            .collect::<String>(),
    );
    atomic_write_with_permissions(
        &source.path(home),
        text.as_bytes(),
        std::fs::Permissions::from_mode(0o600),
    )?;
    tracing::info!(event = "secret_written", reference = name, home = %source.label());
    Ok(())
}

fn random_hex_secret(source: &SecretSource, name: &str) -> Result<Zeroizing<String>, ConfigError> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(bytes.as_mut()))
        .map_err(|_| error(source, name, "secure random source unavailable"))?;
    Ok(Zeroizing::new(hex::encode(bytes.as_ref())))
}

/// Store one value in the machine's file without returning or logging
/// material.
pub fn set_secret(home: &Home, name: &str, value: &str) -> Result<(), ConfigError> {
    set_secret_in(home, &SecretSource::Machine, name, value)
}

/// Store one value in `source`'s file without returning or logging
/// material. This is the only writer used by the secrets command surface.
/// A company's file is written only inside its existing home.
pub fn set_secret_in(
    home: &Home,
    source: &SecretSource,
    name: &str,
    value: &str,
) -> Result<(), ConfigError> {
    if !valid_name(name) || value.trim().is_empty() || value.contains('\0') {
        return Err(error(
            source,
            "secret",
            "requires a valid name and nonblank value",
        ));
    }
    if let SecretSource::Company(company) = source {
        // Only an existing company home has a secrets file of its own.
        super::Configuration::load_company(home, company)?;
    }
    let _lock = LockGuard::acquire(&source.lock_path(home), Duration::from_secs(10))?;
    let mut values = read_existing_values(home, source, name)?;
    values.insert(name.into(), value.into());
    write_secret_values(home, source, name, &values)
}

/// Generate and store a random value in the machine's file.
pub fn generate_secret(home: &Home, name: &str) -> Result<(), ConfigError> {
    generate_secret_in(home, &SecretSource::Machine, name)
}

/// Generate and store a random value in `source`'s file.
pub fn generate_secret_in(
    home: &Home,
    source: &SecretSource,
    name: &str,
) -> Result<(), ConfigError> {
    let generated = random_hex_secret(source, name)?;
    set_secret_in(home, source, name, generated.as_str())
}

/// Return the existing non-blank value for `name` in the machine's file, or
/// atomically generate and store a fresh 32-byte random hex value under
/// `secrets.lock`.
pub fn ensure_generated_secret(home: &Home, name: &str) -> Result<SecretValue, ConfigError> {
    ensure_generated_secret_in(home, &SecretSource::Machine, name)
}

/// Return the existing non-blank value for `name` in `source`'s file, or
/// atomically generate and store a fresh 32-byte random hex value under the
/// source's lock. Existing files with wrong permissions, symlinks, or
/// malformed syntax fail closed without modification.
pub fn ensure_generated_secret_in(
    home: &Home,
    source: &SecretSource,
    name: &str,
) -> Result<SecretValue, ConfigError> {
    if !valid_name(name) {
        return Err(error(source, "secret", "requires a valid name"));
    }
    if let SecretSource::Company(company) = source {
        super::Configuration::load_company(home, company)?;
    }
    // Lock-free fast path when the file already holds a non-blank value;
    // bad permissions, symlinks, or syntax errors fail closed immediately.
    if let Some(existing) = read_existing_values(home, source, name)?
        .remove(name)
        .filter(|v| !v.trim().is_empty())
    {
        return Ok(SecretValue::new(existing));
    }
    let _lock = LockGuard::acquire(&source.lock_path(home), Duration::from_secs(10))?;
    let mut values = read_existing_values(home, source, name)?;
    if let Some(existing) = values.remove(name).filter(|v| !v.trim().is_empty()) {
        return Ok(SecretValue::new(existing));
    }
    let generated = random_hex_secret(source, name)?;
    values.insert(name.into(), generated.as_str().to_owned());
    write_secret_values(home, source, name, &values)?;
    Ok(SecretValue(generated))
}

fn literal_values(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    let mut prior_space = true;
    for ch in text.chars() {
        if comment {
            out.push(ch);
            if ch == '\n' {
                comment = false;
                prior_space = true;
            }
            continue;
        }
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            out.push(ch);
            escaped = true;
        } else if ch == '#' && quote.is_none() && prior_space {
            comment = true;
            out.push(ch);
        } else if matches!(ch, '\'' | '"') && (quote.is_none() || quote == Some(ch)) {
            quote = if quote.is_some() { None } else { Some(ch) };
            out.push(ch);
        } else {
            if ch == '$' && quote != Some('\'') {
                out.push('\\');
            }
            out.push(ch);
        }
        prior_space = ch.is_whitespace();
    }
    out
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::{
        ConfigError, SecretSource, ensure_generated_secret, ensure_generated_secret_in,
        literal_values, resolve_secret, set_secret,
    };
    use crate::home::Home;

    #[test]
    fn dotenv_values_preserve_literal_dollar_signs() -> Result<(), Box<dyn std::error::Error>> {
        let value = "literal$EXPAND_ME";
        let document = literal_values(&format!("VALUE=\"{value}\"\n"));
        let entries =
            dotenvy::from_read_iter(document.as_bytes()).collect::<Result<Vec<_>, _>>()?;
        assert_eq!(entries, [("VALUE".to_owned(), value.to_owned())]);
        Ok(())
    }

    #[test]
    fn ensure_generated_secret_creates_owner_only_hex_key_when_absent()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let first = ensure_generated_secret(&home, "INSTRUKT_STATE_KEY")?;
        assert_eq!(first.expose().len(), 64);
        assert_eq!(hex::decode(first.expose())?.len(), 32);

        let metadata = std::fs::symlink_metadata(home.secrets_file())?;
        assert!(metadata.file_type().is_file());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

        let resolved = resolve_secret(&home, "${INSTRUKT_STATE_KEY}")?;
        assert_eq!(resolved, first.expose());
        Ok(())
    }

    #[test]
    fn ensure_generated_secret_reuses_preprovisioned_value_without_overwriting()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let preprovisioned = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        set_secret(&home, "INSTRUKT_STATE_KEY", preprovisioned)?;

        let loaded = ensure_generated_secret(&home, "INSTRUKT_STATE_KEY")?;
        assert_eq!(loaded.expose(), preprovisioned);
        assert_eq!(
            resolve_secret(&home, "${INSTRUKT_STATE_KEY}")?,
            preprovisioned
        );
        Ok(())
    }

    #[test]
    fn ensure_generated_secret_refuses_symlink_and_world_readable_file_without_modification()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root())?;

        // Mode 0644 file must fail closed untouched.
        let initial = "OTHER=\"keep\"\n";
        std::fs::write(home.secrets_file(), initial)?;
        std::fs::set_permissions(home.secrets_file(), std::fs::Permissions::from_mode(0o644))?;
        let err = ensure_generated_secret_in(&home, &SecretSource::Machine, "INSTRUKT_STATE_KEY")
            .unwrap_err();
        assert!(matches!(err, ConfigError::InvalidValue { .. }));
        assert_eq!(std::fs::read_to_string(home.secrets_file())?, initial);

        // Symlink (including dangling) must fail closed untouched.
        std::fs::remove_file(home.secrets_file())?;
        let target = dir.path().join("outside-target.env");
        symlink(&target, home.secrets_file())?;
        let err = ensure_generated_secret(&home, "INSTRUKT_STATE_KEY").unwrap_err();
        assert!(matches!(err, ConfigError::InvalidValue { .. }));
        assert!(
            std::fs::symlink_metadata(home.secrets_file())?
                .file_type()
                .is_symlink()
        );
        assert!(!target.exists());
        Ok(())
    }
}
