//! Machine-local macOS stable code-signing authority, unattended keychain
//! readiness, signing, and strict verification
//! (`project/instrukt/spec/feature/distribution/release-installer`,
//! `sdlc/procedure/macos-stable-code-signing`).
//!
//! External `/usr/bin/security`, `/usr/bin/codesign`, and `/usr/bin/openssl`
//! executables are required because macOS Keychain ACLs, partition lists, and
//! Mach-O code-signature sealing are exposed through Apple's native CLI tools
//! with no Rust crate equivalent here. Every invocation is bounded by its own
//! monotonic deadline, and secret-bearing `security` calls send one command per
//! invocation on stdin (`security -i`) so secrets never appear in process
//! arguments and earlier command failures are never masked.

use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::home::Home;
use instrukt_core::process::{Invocation, Limit};
use ring::rand::{SecureRandom as _, SystemRandom};
use zeroize::Zeroizing;

/// Common name and keychain label of the machine-local signing authority.
pub const SIGNING_AUTHORITY_NAME: &str = "InstruktAI Local Code Signing";

/// Lifetime reverse-DNS signing identifier applied to every live macOS
/// `instrukt` binary.
pub const SIGNING_IDENTIFIER: &str = "ai.instrukt.cli";

/// Idle auto-lock backstop (seconds) configured on the dedicated signing
/// keychain (`sdlc/procedure/macos-stable-code-signing`).
const KEYCHAIN_IDLE_LOCK_SECONDS: &str = "300";

/// Validity window (days) for the self-signed Code Signing certificate.
const CERT_LIFETIME_DAYS: &str = "3650";

/// Per-step monotonic deadline for each `security`, `codesign`, or `openssl`
/// invocation.
pub(crate) const STEP_TIMEOUT: Duration = Duration::from_secs(45);

/// Partition list authorizing unattended `codesign` use on macOS.
const SIGNING_PARTITIONS: &str = "apple-tool:,apple:,codesign:";

/// Bytes of cryptographic entropy generated for unlock and backup passphrases.
const SECRET_ENTROPY_BYTES: usize = 32;

/// Paths of the machine-local macOS signing store inside a live `Home`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningStorePaths {
    pub dir: PathBuf,
    pub keychain: PathBuf,
    pub unlock_secret: PathBuf,
    pub backup_p12: PathBuf,
    pub backup_passphrase: PathBuf,
    pub lock_file: PathBuf,
}

impl SigningStorePaths {
    pub fn from_home(home: &Home) -> Self {
        Self {
            dir: home.signing_dir(),
            keychain: home.signing_keychain_file(),
            unlock_secret: home.signing_unlock_secret_file(),
            backup_p12: home.signing_backup_p12_file(),
            backup_passphrase: home.signing_backup_passphrase_file(),
            lock_file: home.signing_lock_file(),
        }
    }
}

/// Absolute paths to the macOS signing toolchain executables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningTools {
    pub security: PathBuf,
    pub codesign: PathBuf,
    pub openssl: PathBuf,
}

impl SigningTools {
    pub fn system() -> Self {
        Self {
            security: PathBuf::from("/usr/bin/security"),
            codesign: PathBuf::from("/usr/bin/codesign"),
            openssl: PathBuf::from("/usr/bin/openssl"),
        }
    }
}

/// Verified signature metadata extracted from `codesign -dvvv` and `-d -r-`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSignature {
    pub fingerprint: String,
    pub identifier: String,
    pub authority: String,
    pub cdhash: String,
}

/// Structured outcome returned after signing and strictly verifying a staged
/// macOS executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningOutcome {
    pub fingerprint: String,
    pub identifier: String,
    pub authority: String,
    pub authority_created: bool,
    pub previous_authority: Option<String>,
}

impl SigningOutcome {
    /// Human-readable one-line summary naming the signing authority, identifier,
    /// whether the authority was created or reused, and any re-grant notice.
    pub fn summary_line(&self) -> String {
        let action = if self.authority_created {
            "created"
        } else {
            "reused"
        };
        let mut line = format!(
            "Signed with authority `{}` ({}) [{}]; identifier `{}`.",
            self.authority, self.fingerprint, action, self.identifier
        );
        if self.authority_created
            && let Some(prev) = &self.previous_authority
            && prev != &self.fingerprint
        {
            line.push_str(&format!(
                " Previous binary was signed by a different authority ({prev}); renew macOS Full Disk Access and firewall grants for instrukt."
            ));
        }
        line
    }
}

/// Sanitized, actionable error from macOS code-signing preparation, signing, or
/// verification. Error values never embed unlock secrets or passphrases.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SigningError {
    #[error("candidate binary `{path}` is not a regular Mach-O executable")]
    NotMachO { path: PathBuf },
    #[error("signing store path `{path}` failed permission or type check: {detail}")]
    StorePermission { path: PathBuf, detail: String },
    #[error(
        "signing store exists but its unlock secret is missing; restore the secret or recover from the local backup rather than recreating the authority"
    )]
    SecretMissing,
    #[error("dedicated signing keychain rejected the stored unlock secret")]
    SecretRejected,
    #[error(
        "found {count} duplicate certificates named `{SIGNING_AUTHORITY_NAME}` ({}); remove the unintended certificate(s) by SHA-1 fingerprint before retrying",
        fingerprints.join(", ")
    )]
    DuplicateAuthority {
        count: usize,
        fingerprints: Vec<String>,
    },
    #[error(
        "an existing certificate named `{SIGNING_AUTHORITY_NAME}` ({fingerprint}) lives outside the dedicated signing store; remove or reconcile it by fingerprint rather than creating a second authority"
    )]
    AuthorityOutsideStore { fingerprint: String },
    #[error("signing authority is not ready for unattended use: {detail}")]
    AuthorityUnready { detail: String },
    #[error("macOS user keychain search list check failed: {detail}")]
    SearchList { detail: String },
    #[error("macOS signing step `{step}` failed: {detail}")]
    CommandFailed { step: &'static str, detail: String },
    #[error("strict code-signature verification failed: {detail}")]
    VerificationFailed { detail: String },
    #[error("signing filesystem step `{step}` failed: {detail}")]
    Io { step: &'static str, detail: String },
}

/// Cheap read-only preflight check for live macOS self-update builds:
/// verifies that no duplicate authority certificates exist and, when the
/// dedicated signing store already exists, confirms its secret permissions and
/// unattended readiness before running an expensive local Cargo build.
pub(crate) fn check_signing_preflight(home: &Home) -> Result<(), SigningError> {
    let paths = SigningStorePaths::from_home(home);
    check_signing_preflight_with(&paths, &SigningTools::system(), None)
}

pub(crate) fn check_signing_preflight_with(
    paths: &SigningStorePaths,
    tools: &SigningTools,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let _lock = if paths.dir.exists() {
        validate_directory_non_symlink(&paths.dir)?;
        let lock_timeout = step_timeout(limit)?;
        Some(
            LockGuard::acquire(&paths.lock_file, lock_timeout).map_err(|err| SigningError::Io {
                step: "acquire signing lock",
                detail: err.to_string(),
            })?,
        )
    } else {
        None
    };

    let search_certs = find_certificates_in_search_list(tools, limit)?;
    let store_exists = check_regular_if_exists(&paths.keychain)?;
    let store_certs = if store_exists {
        find_certificates_in_keychain(tools, &paths.keychain, limit)?
    } else {
        Vec::new()
    };
    let all_certs = union_ordered(&search_certs, &store_certs);
    if all_certs.len() > 1 {
        return Err(SigningError::DuplicateAuthority {
            count: all_certs.len(),
            fingerprints: all_certs,
        });
    }
    if !store_exists {
        if let Some(fp) = all_certs.first() {
            return Err(SigningError::AuthorityOutsideStore {
                fingerprint: fp.clone(),
            });
        }
        if paths.unlock_secret.exists() {
            let _ = read_validated_secret(&paths.unlock_secret)?;
        }
        return Ok(());
    }

    if let Some(fp) = search_certs.first()
        && !store_certs.contains(fp)
    {
        return Err(SigningError::AuthorityOutsideStore {
            fingerprint: fp.clone(),
        });
    }
    let secret = read_validated_secret(&paths.unlock_secret)?;
    unlock_keychain(tools, &paths.keychain, &secret, limit)?;
    let _relock = KeychainLockGuard {
        tools,
        keychain: &paths.keychain,
    };
    let _ = read_user_keychain_search_list(tools, limit)?;
    let _ = read_default_keychain(tools, limit)?;
    if let Some(fp) = store_certs.first() {
        verify_authority_ready(tools, &paths.keychain, fp, limit)?;
    }
    Ok(())
}

/// Ensures the dedicated macOS signing store and authority are ready (creating
/// the authority once only when the store holds none and no conflicting cert
/// exists), signs `staged_file` with `SIGNING_IDENTIFIER` and hardened runtime,
/// and verifies the resulting signature strictly before returning.
pub(crate) fn sign_and_verify_staged_binary(
    paths: &SigningStorePaths,
    tools: &SigningTools,
    staged_file: &Path,
    existing_target: Option<&Path>,
    limit: Option<Limit>,
) -> Result<SigningOutcome, SigningError> {
    if cfg!(target_os = "macos") {
        verify_regular_macho(staged_file)?;
    }
    let previous_authority =
        existing_target.and_then(|target| inspect_existing_authority(tools, target, limit));

    ensure_signing_directory(&paths.dir)?;
    let lock_timeout = step_timeout(limit)?;
    let _lock =
        LockGuard::acquire(&paths.lock_file, lock_timeout).map_err(|err| SigningError::Io {
            step: "acquire signing lock",
            detail: err.to_string(),
        })?;

    let search_certs = find_certificates_in_search_list(tools, limit)?;
    let store_exists = check_regular_if_exists(&paths.keychain)?;
    let store_certs = if store_exists {
        find_certificates_in_keychain(tools, &paths.keychain, limit)?
    } else {
        Vec::new()
    };
    let all_certs = union_ordered(&search_certs, &store_certs);
    if all_certs.len() > 1 {
        return Err(SigningError::DuplicateAuthority {
            count: all_certs.len(),
            fingerprints: all_certs,
        });
    }
    if let Some(fp) = search_certs.first()
        && (!store_exists || !store_certs.contains(fp))
    {
        return Err(SigningError::AuthorityOutsideStore {
            fingerprint: fp.clone(),
        });
    }

    let (secret, created_keychain) = if store_exists {
        let secret = read_validated_secret(&paths.unlock_secret)?;
        (secret, false)
    } else {
        let secret = ensure_or_generate_secret(&paths.unlock_secret)?;
        create_keychain(tools, &paths.keychain, &secret, limit)?;
        (secret, true)
    };

    unlock_keychain(tools, &paths.keychain, &secret, limit)?;
    let _relock = KeychainLockGuard {
        tools,
        keychain: &paths.keychain,
    };
    configure_keychain_idle_lock(tools, &paths.keychain, limit)?;
    register_keychain_in_search_list(tools, &paths.keychain, limit)?;

    let (fingerprint, authority_created) =
        if !created_keychain && let Some(existing_fp) = store_certs.first() {
            verify_authority_ready(tools, &paths.keychain, existing_fp, limit)?;
            (existing_fp.clone(), false)
        } else {
            let fp = create_authority_in_store(paths, tools, &secret, limit)?;
            verify_authority_ready(tools, &paths.keychain, &fp, limit)?;
            (fp, true)
        };

    sign_binary(tools, &paths.keychain, &fingerprint, staged_file, limit)?;
    let verified = verify_signed_binary(tools, staged_file, Some(&fingerprint), limit)?;

    Ok(SigningOutcome {
        fingerprint: verified.fingerprint,
        identifier: verified.identifier,
        authority: verified.authority,
        authority_created,
        previous_authority,
    })
}

/// Strictly verifies a signed binary via `codesign --verify --strict`,
/// `codesign -dvvv`, and `codesign -d -r-`.
pub(crate) fn verify_signed_binary(
    tools: &SigningTools,
    binary: &Path,
    expected_fingerprint: Option<&str>,
    limit: Option<Limit>,
) -> Result<VerifiedSignature, SigningError> {
    let binary_arg = path_utf8(binary, "verify binary")?;
    let verified = run_tool(
        &tools.codesign,
        &["--verify", "--strict", binary_arg],
        None,
        "codesign verify",
        limit,
    )?;
    if !verified.success {
        let detail = non_empty_diagnostic(&verified.stderr, &verified.stdout)
            .unwrap_or("codesign --verify --strict exited non-zero");
        return Err(SigningError::VerificationFailed {
            detail: detail.to_owned(),
        });
    }

    let details = run_tool(
        &tools.codesign,
        &["-dvvv", binary_arg],
        None,
        "codesign details",
        limit,
    )?;
    if !details.success {
        return Err(SigningError::VerificationFailed {
            detail: "codesign -dvvv could not read signature details".into(),
        });
    }
    let combined_details = format!("{}\n{}", details.stderr, details.stdout);
    let (identifier, authority, cdhash) = parse_codesign_details(&combined_details)?;
    if identifier != SIGNING_IDENTIFIER {
        return Err(SigningError::VerificationFailed {
            detail: format!(
                "identifier `{identifier}` differs from expected `{SIGNING_IDENTIFIER}`"
            ),
        });
    }
    if authority != SIGNING_AUTHORITY_NAME {
        return Err(SigningError::VerificationFailed {
            detail: format!(
                "authority `{authority}` differs from expected `{SIGNING_AUTHORITY_NAME}`"
            ),
        });
    }

    let requirement = run_tool(
        &tools.codesign,
        &["-d", "-r-", binary_arg],
        None,
        "codesign requirement",
        limit,
    )?;
    if !requirement.success {
        return Err(SigningError::VerificationFailed {
            detail: "codesign -d -r- could not read designated requirement".into(),
        });
    }
    let combined_req = format!("{}\n{}", requirement.stderr, requirement.stdout);
    let Some(observed_fp) = parse_codesign_requirement_fingerprint(&combined_req) else {
        return Err(SigningError::VerificationFailed {
            detail: "designated requirement did not report a leaf certificate fingerprint".into(),
        });
    };
    if let Some(expected_fp) = expected_fingerprint
        && !observed_fp.eq_ignore_ascii_case(expected_fp)
    {
        return Err(SigningError::VerificationFailed {
            detail: format!(
                "leaf certificate fingerprint `{observed_fp}` differs from expected `{expected_fp}`"
            ),
        });
    }

    Ok(VerifiedSignature {
        fingerprint: observed_fp,
        identifier,
        authority,
        cdhash,
    })
}

fn inspect_existing_authority(
    tools: &SigningTools,
    target: &Path,
    limit: Option<Limit>,
) -> Option<String> {
    let meta = std::fs::symlink_metadata(target).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    verify_signed_binary(tools, target, None, limit)
        .ok()
        .map(|sig| sig.fingerprint)
}

struct KeychainLockGuard<'a> {
    tools: &'a SigningTools,
    keychain: &'a Path,
}

impl Drop for KeychainLockGuard<'_> {
    fn drop(&mut self) {
        if let Ok(kc_arg) = path_utf8(self.keychain, "lock keychain") {
            let result = Invocation::program(
                &self.tools.security.display().to_string(),
                &["lock-keychain", kc_arg],
            )
            .run(Duration::from_secs(10));
            if let Err(err) = result {
                tracing::debug!(
                    event = "macos_signing_keychain_relock_failed",
                    error = %err,
                );
            }
        }
    }
}

fn step_timeout(limit: Option<Limit>) -> Result<Duration, SigningError> {
    match limit {
        Some(lim) => {
            let remaining = lim.remaining();
            if remaining.is_zero() {
                Err(SigningError::CommandFailed {
                    step: "deadline",
                    detail: "outer operation deadline already expired".into(),
                })
            } else {
                Ok(STEP_TIMEOUT.min(remaining))
            }
        }
        None => Ok(STEP_TIMEOUT),
    }
}

fn run_tool(
    program: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    step: &'static str,
    limit: Option<Limit>,
) -> Result<instrukt_core::process::Finished, SigningError> {
    let timeout = step_timeout(limit)?;
    let mut inv = Invocation::program(&program.display().to_string(), args);
    if let Some(bytes) = input {
        inv = inv.input(bytes);
    }
    inv.run(timeout).map_err(|err| SigningError::CommandFailed {
        step,
        detail: err.to_string(),
    })
}

fn run_security_interactive_single(
    tools: &SigningTools,
    args: &[&str],
    step: &'static str,
    limit: Option<Limit>,
) -> Result<instrukt_core::process::Finished, SigningError> {
    let line = Zeroizing::new(format_security_interactive_line(args)?);
    run_tool(&tools.security, &["-i"], Some(line.as_bytes()), step, limit)
}

fn ensure_signing_directory(dir: &Path) -> Result<(), SigningError> {
    if dir.exists() {
        validate_directory_non_symlink(dir)?;
    } else {
        fsx::create_dir_all(dir).map_err(|err| SigningError::Io {
            step: "create signing directory",
            detail: err.to_string(),
        })?;
    }
    fsx::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
        SigningError::StorePermission {
            path: dir.to_path_buf(),
            detail: err.to_string(),
        }
    })
}

fn validate_directory_non_symlink(dir: &Path) -> Result<(), SigningError> {
    let meta = std::fs::symlink_metadata(dir).map_err(|err| SigningError::StorePermission {
        path: dir.to_path_buf(),
        detail: err.to_string(),
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(SigningError::StorePermission {
            path: dir.to_path_buf(),
            detail: "expected an owner-only regular directory".into(),
        });
    }
    Ok(())
}

fn check_regular_if_exists(path: &Path) -> Result<bool, SigningError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err(SigningError::StorePermission {
                path: path.to_path_buf(),
                detail: "must be a regular file, not a symlink or directory".into(),
            })
        }
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(SigningError::StorePermission {
            path: path.to_path_buf(),
            detail: err.to_string(),
        }),
    }
}

fn read_validated_secret(path: &Path) -> Result<Zeroizing<String>, SigningError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(SigningError::SecretMissing);
        }
        Err(err) => {
            return Err(SigningError::StorePermission {
                path: path.to_path_buf(),
                detail: err.to_string(),
            });
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(SigningError::StorePermission {
            path: path.to_path_buf(),
            detail: "unlock secret must be a regular file".into(),
        });
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(SigningError::StorePermission {
            path: path.to_path_buf(),
            detail: "unlock secret must have owner-only permissions (0600)".into(),
        });
    }
    let raw = Zeroizing::new(
        std::fs::read_to_string(path).map_err(|err| SigningError::Io {
            step: "read unlock secret",
            detail: err.to_string(),
        })?,
    );
    let trimmed = Zeroizing::new(raw.trim_end_matches(['\r', '\n']).to_owned());
    if trimmed.is_empty() || trimmed.contains(['\n', '\r', '\0']) {
        return Err(SigningError::SecretRejected);
    }
    Ok(trimmed)
}

fn generate_random_secret() -> Result<Zeroizing<String>, SigningError> {
    let mut bytes = [0u8; SECRET_ENTROPY_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SigningError::Io {
            step: "generate signing secret",
            detail: "OS random number generator failed".into(),
        })?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    Ok(Zeroizing::new(encoded))
}

fn write_secret_exclusively(path: &Path, secret: &str) -> Result<(), SigningError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true).mode(0o600);
    let mut file = fsx::open(&opts, path).map_err(|err| SigningError::Io {
        step: "create unlock secret",
        detail: err.to_string(),
    })?;
    file.write_all(secret.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|err| SigningError::Io {
            step: "write unlock secret",
            detail: err.to_string(),
        })?;
    fsx::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
        SigningError::StorePermission {
            path: path.to_path_buf(),
            detail: err.to_string(),
        }
    })
}

fn ensure_or_generate_secret(path: &Path) -> Result<Zeroizing<String>, SigningError> {
    if path.exists() {
        return read_validated_secret(path);
    }
    let generated = generate_random_secret()?;
    write_secret_exclusively(path, &generated)?;
    read_validated_secret(path)
}

fn create_keychain(
    tools: &SigningTools,
    keychain: &Path,
    secret: &str,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let kc_arg = path_utf8(keychain, "create keychain")?;
    let out = run_security_interactive_single(
        tools,
        &["create-keychain", "-p", secret, kc_arg],
        "create keychain",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::CommandFailed {
            step: "create keychain",
            detail: "dedicated signing keychain could not be created".into(),
        });
    }
    Ok(())
}

fn unlock_keychain(
    tools: &SigningTools,
    keychain: &Path,
    secret: &str,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let kc_arg = path_utf8(keychain, "unlock keychain")?;
    let out = run_security_interactive_single(
        tools,
        &["unlock-keychain", "-p", secret, kc_arg],
        "unlock keychain",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::SecretRejected);
    }
    Ok(())
}

fn configure_keychain_idle_lock(
    tools: &SigningTools,
    keychain: &Path,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let kc_arg = path_utf8(keychain, "configure keychain idle lock")?;
    let out = run_tool(
        &tools.security,
        &[
            "set-keychain-settings",
            "-lut",
            KEYCHAIN_IDLE_LOCK_SECONDS,
            kc_arg,
        ],
        None,
        "configure keychain idle lock",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::CommandFailed {
            step: "configure keychain idle lock",
            detail: non_empty_diagnostic(&out.stderr, &out.stdout)
                .unwrap_or("set-keychain-settings failed")
                .to_owned(),
        });
    }
    Ok(())
}

fn read_user_keychain_search_list(
    tools: &SigningTools,
    limit: Option<Limit>,
) -> Result<Vec<String>, SigningError> {
    let out = run_tool(
        &tools.security,
        &["list-keychains", "-d", "user"],
        None,
        "list user keychains",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::SearchList {
            detail: "security list-keychains -d user failed".into(),
        });
    }
    parse_keychain_list(&out.stdout)
}

fn read_default_keychain(
    tools: &SigningTools,
    limit: Option<Limit>,
) -> Result<String, SigningError> {
    let out = run_tool(
        &tools.security,
        &["default-keychain", "-d", "user"],
        None,
        "read default keychain",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::SearchList {
            detail: "security default-keychain -d user failed".into(),
        });
    }
    let entries = parse_keychain_list(&out.stdout)?;
    if entries.len() != 1 {
        return Err(SigningError::SearchList {
            detail: "default-keychain returned unexpected entry count".into(),
        });
    }
    entries
        .into_iter()
        .next()
        .ok_or_else(|| SigningError::SearchList {
            detail: "default-keychain output was empty".into(),
        })
}

fn register_keychain_in_search_list(
    tools: &SigningTools,
    keychain: &Path,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let target = canonical_or_raw(keychain);
    let existing = read_user_keychain_search_list(tools, limit)?;
    let default_before = canonical_or_raw(Path::new(&read_default_keychain(tools, limit)?));
    let resolved_existing: Vec<PathBuf> = existing
        .iter()
        .map(|entry| canonical_or_raw(Path::new(entry)))
        .collect();
    if resolved_existing.iter().any(|entry| entry == &target) {
        return Ok(());
    }

    let target_str = path_utf8(&target, "register keychain")?;
    let mut intended = existing;
    intended.push(target_str.to_owned());

    let mut args = vec!["list-keychains", "-d", "user", "-s"];
    for entry in &intended {
        args.push(entry.as_str());
    }
    let updated = run_tool(
        &tools.security,
        &args,
        None,
        "register signing keychain",
        limit,
    )?;
    if !updated.success {
        return Err(SigningError::SearchList {
            detail: "failed to append dedicated signing keychain to user search list".into(),
        });
    }

    let confirmed = read_user_keychain_search_list(tools, limit)?;
    let default_after = canonical_or_raw(Path::new(&read_default_keychain(tools, limit)?));
    let resolved_confirmed: Vec<PathBuf> = confirmed
        .iter()
        .map(|entry| canonical_or_raw(Path::new(entry)))
        .collect();
    let resolved_intended: Vec<PathBuf> = intended
        .iter()
        .map(|entry| canonical_or_raw(Path::new(entry)))
        .collect();
    if resolved_confirmed != resolved_intended {
        return Err(SigningError::SearchList {
            detail: "user keychain search list after registration did not match expected order"
                .into(),
        });
    }
    if default_after != default_before {
        return Err(SigningError::SearchList {
            detail: "default keychain changed unexpectedly during registration".into(),
        });
    }
    Ok(())
}

fn find_certificates_in_search_list(
    tools: &SigningTools,
    limit: Option<Limit>,
) -> Result<Vec<String>, SigningError> {
    let out = run_tool(
        &tools.security,
        &["find-certificate", "-a", "-c", SIGNING_AUTHORITY_NAME, "-Z"],
        None,
        "find certificates in search list",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::CommandFailed {
            step: "find certificates in search list",
            detail: non_empty_diagnostic(&out.stderr, &out.stdout)
                .unwrap_or("security find-certificate failed")
                .to_owned(),
        });
    }
    Ok(parse_named_certificate_hashes(
        &out.stdout,
        SIGNING_AUTHORITY_NAME,
    ))
}

fn find_certificates_in_keychain(
    tools: &SigningTools,
    keychain: &Path,
    limit: Option<Limit>,
) -> Result<Vec<String>, SigningError> {
    let kc_arg = path_utf8(keychain, "find certificates in store")?;
    let out = run_tool(
        &tools.security,
        &[
            "find-certificate",
            "-a",
            "-c",
            SIGNING_AUTHORITY_NAME,
            "-Z",
            kc_arg,
        ],
        None,
        "find certificates in store",
        limit,
    )?;
    if !out.success {
        return Err(SigningError::CommandFailed {
            step: "find certificates in store",
            detail: non_empty_diagnostic(&out.stderr, &out.stdout)
                .unwrap_or("security find-certificate failed on dedicated keychain")
                .to_owned(),
        });
    }
    Ok(parse_named_certificate_hashes(
        &out.stdout,
        SIGNING_AUTHORITY_NAME,
    ))
}

fn create_authority_in_store(
    paths: &SigningStorePaths,
    tools: &SigningTools,
    unlock_secret: &str,
    limit: Option<Limit>,
) -> Result<String, SigningError> {
    let scratch = fsx::temp_dir_in(
        tempfile::Builder::new().prefix(".authority-gen-"),
        &paths.dir,
    )
    .map_err(|err| SigningError::Io {
        step: "create authority scratch dir",
        detail: err.to_string(),
    })?;
    fsx::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700)).map_err(
        |err| SigningError::StorePermission {
            path: scratch.path().to_path_buf(),
            detail: err.to_string(),
        },
    )?;

    let key_pem = scratch.path().join("authority-key.pem");
    let cert_pem = scratch.path().join("authority-cert.pem");
    let staged_p12 = scratch.path().join("authority-backup.p12");
    let staged_pass = scratch.path().join("authority-backup.passphrase");
    let p12_pass = generate_random_secret()?;
    write_secret_exclusively(&staged_pass, &p12_pass)?;

    let key_arg = path_utf8(&key_pem, "generate authority")?;
    let cert_arg = path_utf8(&cert_pem, "generate authority")?;
    let p12_arg = path_utf8(&staged_p12, "export authority")?;
    let pass_file_arg = format!("file:{}", path_utf8(&staged_pass, "export authority")?);
    let subject = format!("/CN={SIGNING_AUTHORITY_NAME}");

    let generated = run_tool(
        &tools.openssl,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            CERT_LIFETIME_DAYS,
            "-keyout",
            key_arg,
            "-out",
            cert_arg,
            "-subj",
            &subject,
            "-addext",
            "basicConstraints=critical,CA:false",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-addext",
            "extendedKeyUsage=critical,codeSigning",
        ],
        None,
        "generate self-signed certificate",
        limit,
    )?;
    if !generated.success {
        return Err(SigningError::CommandFailed {
            step: "generate self-signed certificate",
            detail: "openssl req failed to create Code Signing certificate".into(),
        });
    }
    fsx::set_permissions(&key_pem, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
        SigningError::StorePermission {
            path: key_pem.clone(),
            detail: err.to_string(),
        }
    })?;

    let exported = run_tool(
        &tools.openssl,
        &[
            "pkcs12",
            "-export",
            "-certpbe",
            "PBE-SHA1-3DES",
            "-keypbe",
            "PBE-SHA1-3DES",
            "-macalg",
            "sha1",
            "-inkey",
            key_arg,
            "-in",
            cert_arg,
            "-name",
            SIGNING_AUTHORITY_NAME,
            "-out",
            p12_arg,
            "-passout",
            &pass_file_arg,
        ],
        None,
        "export pkcs12 authority bundle",
        limit,
    )?;
    if !exported.success {
        return Err(SigningError::CommandFailed {
            step: "export pkcs12 authority bundle",
            detail: "openssl pkcs12 -export failed".into(),
        });
    }
    fsx::set_permissions(&staged_p12, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
        SigningError::StorePermission {
            path: staged_p12.clone(),
            detail: err.to_string(),
        }
    })?;

    // Prove creation-time backup readability with its passphrase before relying
    // on or importing it (`sdlc/procedure/macos-stable-code-signing`).
    let backup_check = run_tool(
        &tools.openssl,
        &[
            "pkcs12",
            "-in",
            p12_arg,
            "-passin",
            &pass_file_arg,
            "-noout",
        ],
        None,
        "verify pkcs12 backup readability",
        limit,
    )?;
    if !backup_check.success {
        return Err(SigningError::CommandFailed {
            step: "verify pkcs12 backup readability",
            detail: "creation-time PKCS#12 backup could not be verified with its passphrase".into(),
        });
    }

    let p12_bytes = std::fs::read(&staged_p12).map_err(|err| SigningError::Io {
        step: "read staged pkcs12 backup",
        detail: err.to_string(),
    })?;
    fsx::atomic_write_with_permissions(
        &paths.backup_p12,
        &p12_bytes,
        std::fs::Permissions::from_mode(0o600),
    )
    .map_err(|err| SigningError::Io {
        step: "persist pkcs12 backup",
        detail: err.to_string(),
    })?;
    let mut pass_payload = Zeroizing::new(p12_pass.as_bytes().to_vec());
    pass_payload.push(b'\n');
    fsx::atomic_write_with_permissions(
        &paths.backup_passphrase,
        &pass_payload,
        std::fs::Permissions::from_mode(0o600),
    )
    .map_err(|err| SigningError::Io {
        step: "persist pkcs12 backup passphrase",
        detail: err.to_string(),
    })?;

    let kc_arg = path_utf8(&paths.keychain, "import authority")?;
    let codesign_arg = path_utf8(&tools.codesign, "import authority")?;
    let security_arg = path_utf8(&tools.security, "import authority")?;
    let imported = run_security_interactive_single(
        tools,
        &[
            "import",
            p12_arg,
            "-k",
            kc_arg,
            "-P",
            &p12_pass,
            "-T",
            codesign_arg,
            "-T",
            security_arg,
        ],
        "import signing authority",
        limit,
    )?;
    if !imported.success {
        return Err(SigningError::CommandFailed {
            step: "import signing authority",
            detail: "security import failed on dedicated signing keychain".into(),
        });
    }

    let partitioned = run_security_interactive_single(
        tools,
        &[
            "set-key-partition-list",
            "-S",
            SIGNING_PARTITIONS,
            "-s",
            "-l",
            SIGNING_AUTHORITY_NAME,
            "-k",
            unlock_secret,
            kc_arg,
        ],
        "authorize signing key partition list",
        limit,
    )?;
    if !partitioned.success {
        return Err(SigningError::AuthorityUnready {
            detail: "failed to authorize signing partition list for unattended use".into(),
        });
    }

    let certs = find_certificates_in_keychain(tools, &paths.keychain, limit)?;
    match certs.as_slice() {
        [fp] => Ok(fp.clone()),
        [] => Err(SigningError::AuthorityUnready {
            detail: "signing authority was not found in store immediately after import".into(),
        }),
        many => Err(SigningError::DuplicateAuthority {
            count: many.len(),
            fingerprints: many.to_vec(),
        }),
    }
}

fn verify_authority_ready(
    tools: &SigningTools,
    keychain: &Path,
    fingerprint: &str,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let kc_arg = path_utf8(keychain, "verify authority readiness")?;
    let cert_pem = run_tool(
        &tools.security,
        &[
            "find-certificate",
            "-c",
            SIGNING_AUTHORITY_NAME,
            "-p",
            kc_arg,
        ],
        None,
        "read authority certificate",
        limit,
    )?;
    if !cert_pem.success || cert_pem.stdout.trim().is_empty() {
        return Err(SigningError::AuthorityUnready {
            detail: "authority certificate could not be read from dedicated keychain".into(),
        });
    }

    let expiry = run_tool(
        &tools.openssl,
        &["x509", "-checkend", "0", "-noout", "-in", "/dev/stdin"],
        Some(cert_pem.stdout.as_bytes()),
        "check authority expiry",
        limit,
    )?;
    if !expiry.success {
        return Err(SigningError::AuthorityUnready {
            detail: format!("authority certificate `{fingerprint}` is expired"),
        });
    }

    // Never pass `-v` to `find-identity`: a self-signed certificate is not in
    // the system trust root, yet `codesign` signs and verifies with it.
    let identities = run_tool(
        &tools.security,
        &["find-identity", "-p", "codesigning", kc_arg],
        None,
        "check authority private key",
        limit,
    )?;
    if !identities.success
        || !parse_identity_has_fingerprint(&identities.stdout, fingerprint, SIGNING_AUTHORITY_NAME)
    {
        return Err(SigningError::AuthorityUnready {
            detail: format!(
                "private key for authority `{fingerprint}` is missing from dedicated keychain"
            ),
        });
    }

    let acl = run_tool(
        &tools.security,
        &["dump-keychain", "-a", kc_arg],
        None,
        "check authority ACL",
        limit,
    )?;
    let codesign_path = path_utf8(&tools.codesign, "check authority ACL")?;
    if !acl.success
        || !parse_acl_authorizes_codesign(&acl.stdout, SIGNING_AUTHORITY_NAME, codesign_path)
    {
        return Err(SigningError::AuthorityUnready {
            detail: "authority private key is not authorized for unattended codesign access".into(),
        });
    }
    Ok(())
}

fn sign_binary(
    tools: &SigningTools,
    keychain: &Path,
    fingerprint: &str,
    staged_file: &Path,
    limit: Option<Limit>,
) -> Result<(), SigningError> {
    let kc_arg = path_utf8(keychain, "codesign")?;
    let bin_arg = path_utf8(staged_file, "codesign")?;
    let signed = run_tool(
        &tools.codesign,
        &[
            "--force",
            "--options",
            "runtime",
            "--timestamp=none",
            "--keychain",
            kc_arg,
            "--identifier",
            SIGNING_IDENTIFIER,
            "--sign",
            fingerprint,
            bin_arg,
        ],
        None,
        "codesign binary",
        limit,
    )?;
    if !signed.success {
        let detail = non_empty_diagnostic(&signed.stderr, &signed.stdout)
            .unwrap_or("codesign exited non-zero");
        return Err(SigningError::CommandFailed {
            step: "codesign binary",
            detail: detail.to_owned(),
        });
    }
    Ok(())
}

fn verify_regular_macho(path: &Path) -> Result<(), SigningError> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| SigningError::NotMachO {
        path: path.to_path_buf(),
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(SigningError::NotMachO {
            path: path.to_path_buf(),
        });
    }
    let mut file = std::fs::File::open(path).map_err(|err| SigningError::Io {
        step: "inspect candidate Mach-O header",
        detail: err.to_string(),
    })?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .map_err(|_| SigningError::NotMachO {
            path: path.to_path_buf(),
        })?;
    if !has_macho_magic(&magic) {
        return Err(SigningError::NotMachO {
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// Returns whether `bytes` begins with a Mach-O thin or fat/universal magic
/// header (32-bit, 64-bit, big/little endian).
pub(crate) fn has_macho_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    matches!(
        [bytes[0], bytes[1], bytes[2], bytes[3]],
        [0xFE, 0xED, 0xFA, 0xCE]
            | [0xCE, 0xFA, 0xED, 0xFE]
            | [0xFE, 0xED, 0xFA, 0xCF]
            | [0xCF, 0xFA, 0xED, 0xFE]
            | [0xCA, 0xFE, 0xBA, 0xBE]
            | [0xBE, 0xBA, 0xFE, 0xCA]
            | [0xCA, 0xFE, 0xBA, 0xBF]
            | [0xBF, 0xBA, 0xFE, 0xCA]
    )
}

/// Formats one command invocation for `/usr/bin/security -i` stdin. Refuses
/// control characters that could split a single command into multiple lines.
pub(crate) fn format_security_interactive_line(args: &[&str]) -> Result<String, SigningError> {
    if args.is_empty() {
        return Err(SigningError::CommandFailed {
            step: "format security command",
            detail: "empty security command".into(),
        });
    }
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        if arg.contains(['\n', '\r', '\0']) {
            return Err(SigningError::CommandFailed {
                step: "format security command",
                detail: "argument contains disallowed control character".into(),
            });
        }
        if arg.is_empty() {
            parts.push("''".to_owned());
        } else if arg.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b',')
        }) {
            parts.push((*arg).to_owned());
        } else {
            let escaped = arg.replace('\'', "'\"'\"'");
            parts.push(format!("'{escaped}'"));
        }
    }
    let mut line = parts.join(" ");
    line.push('\n');
    Ok(line)
}

/// Strictly parses quoted keychain paths from `security list-keychains` or
/// `security default-keychain`.
pub(crate) fn parse_keychain_list(stdout: &str) -> Result<Vec<String>, SigningError> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            return Err(SigningError::SearchList {
                detail: "unexpected unquoted entry in keychain search list".into(),
            });
        };
        if inner.is_empty() || inner.contains('"') {
            return Err(SigningError::SearchList {
                detail: "malformed quoted entry in keychain search list".into(),
            });
        }
        entries.push(inner.to_owned());
    }
    if entries.is_empty() {
        return Err(SigningError::SearchList {
            detail: "keychain search list was empty".into(),
        });
    }
    Ok(entries)
}

/// Extracts deduplicated uppercase 40-hex SHA-1 fingerprints from
/// `security find-certificate -a -c <name> -Z`, matching only blocks whose
/// exact `"labl"<blob>="<expected_name>"` equals `expected_name` (defeating
/// Apple `security -c`'s case-insensitive substring matching).
pub(crate) fn parse_named_certificate_hashes(stdout: &str, expected_name: &str) -> Vec<String> {
    let target_label = format!("\"labl\"<blob>=\"{expected_name}\"");
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();

    let mut current_sha1: Option<String> = None;
    let mut label_matches = false;

    let flush = |sha1: &mut Option<String>,
                 matched: &mut bool,
                 out: &mut Vec<String>,
                 seen: &mut BTreeSet<String>| {
        if *matched
            && let Some(fp) = sha1.take()
            && seen.insert(fp.clone())
        {
            out.push(fp);
        } else {
            *sha1 = None;
        }
        *matched = false;
    };

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("SHA-256 hash:") {
            flush(
                &mut current_sha1,
                &mut label_matches,
                &mut result,
                &mut seen,
            );
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("SHA-1 hash:") {
            if current_sha1.is_some() {
                flush(
                    &mut current_sha1,
                    &mut label_matches,
                    &mut result,
                    &mut seen,
                );
            }
            let hash = rest.trim();
            if is_hex_len(hash, 40) {
                current_sha1 = Some(hash.to_ascii_uppercase());
            }
            continue;
        }
        if trimmed == target_label {
            label_matches = true;
        }
    }
    flush(
        &mut current_sha1,
        &mut label_matches,
        &mut result,
        &mut seen,
    );
    result
}

/// Checks whether `security find-identity -p codesigning <keychain>` lists an
/// identity pairing `fingerprint` with exact label `expected_name`.
pub(crate) fn parse_identity_has_fingerprint(
    stdout: &str,
    fingerprint: &str,
    expected_name: &str,
) -> bool {
    let quoted_name = format!("\"{expected_name}\"");
    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((_, after_idx)) = trimmed.split_once(") ") else {
            continue;
        };
        let rest = after_idx.trim_start();
        let Some((fp, remainder)) = rest.split_once(' ') else {
            continue;
        };
        if fp.eq_ignore_ascii_case(fingerprint) && remainder.trim_start().starts_with(&quoted_name)
        {
            return true;
        }
    }
    false
}

/// Checks whether `security dump-keychain -a <keychain>` shows a private key
/// item (`class: 0x00000010`) carrying label `expected_name` with an access
/// entry authorizing `sign` without password for `codesign_path` (`(OK)`).
pub(crate) fn parse_acl_authorizes_codesign(
    stdout: &str,
    expected_name: &str,
    codesign_path: &str,
) -> bool {
    let label_marker = format!("0x00000001 <blob>=\"{expected_name}\"");
    let app_marker = format!(": {codesign_path} (OK)");

    let mut is_private_key = false;
    let mut key_label_matches = false;
    let mut entry_allows_sign = false;
    let mut entry_no_password = false;
    let mut entry_has_codesign = false;

    let entry_ready = |priv_key: bool, label_ok: bool, sign: bool, no_pw: bool, app: bool| {
        priv_key && label_ok && sign && no_pw && app
    };

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("keychain: ") {
            if entry_ready(
                is_private_key,
                key_label_matches,
                entry_allows_sign,
                entry_no_password,
                entry_has_codesign,
            ) {
                return true;
            }
            is_private_key = false;
            key_label_matches = false;
            entry_allows_sign = false;
            entry_no_password = false;
            entry_has_codesign = false;
            continue;
        }
        if trimmed == "class: 0x00000010" {
            is_private_key = true;
            continue;
        }
        if trimmed == label_marker {
            key_label_matches = true;
            continue;
        }
        if trimmed.starts_with("entry ") && trimmed.ends_with(':') {
            if entry_ready(
                is_private_key,
                key_label_matches,
                entry_allows_sign,
                entry_no_password,
                entry_has_codesign,
            ) {
                return true;
            }
            entry_allows_sign = false;
            entry_no_password = false;
            entry_has_codesign = false;
            continue;
        }
        if trimmed.starts_with("authorizations ") {
            if let Some((_, list)) = trimmed.split_once(':')
                && list.split_whitespace().any(|tok| tok == "sign")
            {
                entry_allows_sign = true;
            }
            continue;
        }
        if trimmed == "don't-require-password" {
            entry_no_password = true;
            continue;
        }
        if trimmed.ends_with(&app_marker) {
            entry_has_codesign = true;
        }
    }

    entry_ready(
        is_private_key,
        key_label_matches,
        entry_allows_sign,
        entry_no_password,
        entry_has_codesign,
    )
}

/// Parses `codesign -dvvv` output, returning `(Identifier, Authority, CDHash)`
/// and rejecting ad-hoc signatures or missing/ambiguous authorities.
pub(crate) fn parse_codesign_details(
    combined: &str,
) -> Result<(String, String, String), SigningError> {
    let mut identifier = None;
    let mut authorities = Vec::new();
    let mut cdhash = None;
    let mut is_adhoc = false;

    for line in combined.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("Signature=")
            && val.trim() == "adhoc"
        {
            is_adhoc = true;
        } else if let Some(val) = trimmed.strip_prefix("Identifier=") {
            let v = val.trim();
            if !v.is_empty() {
                identifier = Some(v.to_owned());
            }
        } else if let Some(val) = trimmed.strip_prefix("Authority=") {
            let v = val.trim();
            if !v.is_empty() {
                authorities.push(v.to_owned());
            }
        } else if let Some(val) = trimmed.strip_prefix("CDHash=") {
            let v = val.trim();
            if !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                cdhash = Some(v.to_ascii_uppercase());
            }
        }
    }

    if is_adhoc {
        return Err(SigningError::VerificationFailed {
            detail: "binary carries an ad-hoc signature instead of the machine signing authority"
                .into(),
        });
    }
    let identifier = identifier.ok_or_else(|| SigningError::VerificationFailed {
        detail: "codesign -dvvv did not report Identifier".into(),
    })?;
    let authority = match authorities.as_slice() {
        [single] => single.clone(),
        [] => {
            return Err(SigningError::VerificationFailed {
                detail: "codesign -dvvv did not report Authority".into(),
            });
        }
        many => {
            return Err(SigningError::VerificationFailed {
                detail: format!(
                    "expected single self-signed Authority, found {} ({})",
                    many.len(),
                    many.join(", ")
                ),
            });
        }
    };
    let cdhash = cdhash.ok_or_else(|| SigningError::VerificationFailed {
        detail: "codesign -dvvv did not report CDHash".into(),
    })?;
    Ok((identifier, authority, cdhash))
}

/// Extracts the leaf certificate fingerprint from `codesign -d -r-` output
/// (`certificate leaf = H"<40-hex>"`).
pub(crate) fn parse_codesign_requirement_fingerprint(combined: &str) -> Option<String> {
    let marker = "certificate leaf = H\"";
    let start = combined.find(marker)? + marker.len();
    let rest = &combined[start..];
    let end = rest.find('"')?;
    let candidate = &rest[..end];
    is_hex_len(candidate, 40).then(|| candidate.to_ascii_uppercase())
}

fn is_hex_len(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn union_ordered(first: &[String], second: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in first.iter().chain(second.iter()) {
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    out
}

fn path_utf8<'a>(path: &'a Path, step: &'static str) -> Result<&'a str, SigningError> {
    path.to_str().ok_or_else(|| SigningError::Io {
        step,
        detail: "path is not valid UTF-8".into(),
    })
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn non_empty_diagnostic<'a>(stderr: &'a str, stdout: &'a str) -> Option<&'a str> {
    let err = stderr.trim();
    if !err.is_empty() {
        return Some(err);
    }
    let out = stdout.trim();
    if !out.is_empty() {
        return Some(out);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macho_magic_recognizes_thin_and_universal_and_rejects_scripts() {
        assert!(has_macho_magic(&[0xCF, 0xFA, 0xED, 0xFE, 0x00]));
        assert!(has_macho_magic(&[0xFE, 0xED, 0xFA, 0xCF]));
        assert!(has_macho_magic(&[0xCA, 0xFE, 0xBA, 0xBE]));
        assert!(!has_macho_magic(b"#!/bin/sh\necho hi\n"));
        assert!(!has_macho_magic(&[0x7F, b'E', b'L', b'F']));
        assert!(!has_macho_magic(&[0xCF, 0xFA]));
    }

    #[test]
    fn security_interactive_line_quotes_safely_and_rejects_control_chars() {
        let line = format_security_interactive_line(&[
            "unlock-keychain",
            "-p",
            "secret with space",
            "/Users/dev/.instrukt/signing/code-signing.keychain-db",
        ])
        .unwrap();
        assert_eq!(
            line,
            "unlock-keychain -p 'secret with space' /Users/dev/.instrukt/signing/code-signing.keychain-db\n"
        );
        assert!(format_security_interactive_line(&["cmd", "bad\nline"]).is_err());
        assert!(format_security_interactive_line(&["cmd", "bad\0nul"]).is_err());
    }

    #[test]
    fn parse_keychain_list_handles_quoted_entries_and_rejects_malformed() {
        let list = parse_keychain_list(
            "    \"/Users/dev/Library/Keychains/login.keychain-db\"\n    \"/Users/dev/.instrukt/signing/code-signing.keychain-db\"\n",
        )
        .unwrap();
        assert_eq!(
            list,
            vec![
                "/Users/dev/Library/Keychains/login.keychain-db",
                "/Users/dev/.instrukt/signing/code-signing.keychain-db",
            ]
        );
        assert!(parse_keychain_list("").is_err());
        assert!(parse_keychain_list("unquoted/path.keychain-db\n").is_err());
    }

    #[test]
    fn parse_named_certificate_hashes_matches_exact_label_and_deduplicates() {
        let sample = "\
SHA-256 hash: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
SHA-1 hash: 1111111111111111111111111111111111111111
keychain: \"/Users/dev/Library/Keychains/login.keychain-db\"
attributes:
    \"labl\"<blob>=\"InstruktAI Local Code Signing Extra\"
SHA-256 hash: BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB
SHA-1 hash: 2222222222222222222222222222222222222222
keychain: \"/Users/dev/.instrukt/signing/code-signing.keychain-db\"
attributes:
    \"labl\"<blob>=\"InstruktAI Local Code Signing\"
SHA-256 hash: BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB
SHA-1 hash: 2222222222222222222222222222222222222222
keychain: \"/Users/dev/.instrukt/signing/code-signing.keychain-db\"
attributes:
    \"labl\"<blob>=\"InstruktAI Local Code Signing\"
";
        let hashes = parse_named_certificate_hashes(sample, SIGNING_AUTHORITY_NAME);
        assert_eq!(hashes, vec!["2222222222222222222222222222222222222222"]);
    }

    #[test]
    fn parse_identity_and_acl_validate_exact_key_authorization() {
        let fp = "738603ED1776194F7EBD2323602285228AF3E65C";
        let id_out = format!(
            "\nPolicy: Code Signing\n  Matching identities\n  1) {fp} \"{SIGNING_AUTHORITY_NAME}\" (CSSMERR_TP_NOT_TRUSTED)\n     1 identities found\n\n  Valid identities only\n     0 valid identities found\n"
        );
        assert!(parse_identity_has_fingerprint(
            &id_out,
            fp,
            SIGNING_AUTHORITY_NAME
        ));
        assert!(!parse_identity_has_fingerprint(
            &id_out,
            "0000000000000000000000000000000000000000",
            SIGNING_AUTHORITY_NAME
        ));

        let acl_ok = format!(
            "keychain: \"/tmp/test.keychain-db\"\nversion: 256\nclass: 0x00000010 \nattributes:\n    0x00000001 <blob>=\"{SIGNING_AUTHORITY_NAME}\"\naccess: 2 entries\n    entry 0:\n        authorizations (6): decrypt derive export_clear export_wrapped mac sign\n        don't-require-password\n        description: authority-backup.p12\n        applications (2):\n            0: /usr/bin/codesign (OK)\n            1: /usr/bin/security (OK)\n"
        );
        assert!(parse_acl_authorizes_codesign(
            &acl_ok,
            SIGNING_AUTHORITY_NAME,
            "/usr/bin/codesign"
        ));

        let acl_wrong_label = acl_ok.replace(SIGNING_AUTHORITY_NAME, "Other Key");
        assert!(!parse_acl_authorizes_codesign(
            &acl_wrong_label,
            SIGNING_AUTHORITY_NAME,
            "/usr/bin/codesign"
        ));

        let acl_needs_pw = acl_ok.replace("don't-require-password", "require-password");
        assert!(!parse_acl_authorizes_codesign(
            &acl_needs_pw,
            SIGNING_AUTHORITY_NAME,
            "/usr/bin/codesign"
        ));
    }

    #[test]
    fn parse_codesign_details_and_requirement_reject_adhoc_and_accept_authority() {
        let adhoc = "Executable=/tmp/instrukt\nIdentifier=instrukt-abc123\nCDHash=17e50253593ac8471c4c5a18749d6836a580dec8\nSignature=adhoc\n";
        assert!(parse_codesign_details(adhoc).is_err());

        let signed = format!(
            "Executable=/tmp/instrukt\nIdentifier={SIGNING_IDENTIFIER}\nCDHash=abcdef0123456789abcdef0123456789abcdef01\nAuthority={SIGNING_AUTHORITY_NAME}\n"
        );
        let (id, auth, cdhash) = parse_codesign_details(&signed).unwrap();
        assert_eq!(id, SIGNING_IDENTIFIER);
        assert_eq!(auth, SIGNING_AUTHORITY_NAME);
        assert_eq!(cdhash, "ABCDEF0123456789ABCDEF0123456789ABCDEF01");

        let req = "Executable=/tmp/instrukt\ndesignated => identifier \"ai.instrukt.cli\" and certificate leaf = H\"738603ed1776194f7ebd2323602285228af3e65c\"\n";
        assert_eq!(
            parse_codesign_requirement_fingerprint(req).as_deref(),
            Some("738603ED1776194F7EBD2323602285228AF3E65C")
        );
    }

    #[test]
    fn verify_regular_macho_accepts_macho_header_and_rejects_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let macho = dir.path().join("bin-macho");
        std::fs::write(&macho, [0xCF, 0xFA, 0xED, 0xFE, 0x00, 0x00]).unwrap();
        assert!(verify_regular_macho(&macho).is_ok());

        let script = dir.path().join("bin-script");
        std::fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
        assert!(matches!(
            verify_regular_macho(&script),
            Err(SigningError::NotMachO { .. })
        ));
    }

    #[test]
    fn secret_validation_refuses_missing_and_group_readable_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("unlock-secret");
        assert_eq!(
            read_validated_secret(&missing),
            Err(SigningError::SecretMissing)
        );

        std::fs::write(&missing, "super-secret-value\n").unwrap();
        std::fs::set_permissions(&missing, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            read_validated_secret(&missing),
            Err(SigningError::StorePermission { .. })
        ));

        std::fs::set_permissions(&missing, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_validated_secret(&missing).unwrap().as_str(),
            "super-secret-value"
        );
    }

    #[test]
    fn outcome_summary_reports_creation_reuse_and_regrant_notice() {
        let reused = SigningOutcome {
            fingerprint: "AA".repeat(20),
            identifier: SIGNING_IDENTIFIER.to_owned(),
            authority: SIGNING_AUTHORITY_NAME.to_owned(),
            authority_created: false,
            previous_authority: Some("AA".repeat(20)),
        };
        let reused_line = reused.summary_line();
        assert!(reused_line.contains("[reused]"));
        assert!(!reused_line.contains("renew macOS"));

        let replaced = SigningOutcome {
            fingerprint: "BB".repeat(20),
            identifier: SIGNING_IDENTIFIER.to_owned(),
            authority: SIGNING_AUTHORITY_NAME.to_owned(),
            authority_created: true,
            previous_authority: Some("AA".repeat(20)),
        };
        let replaced_line = replaced.summary_line();
        assert!(replaced_line.contains("[created]"));
        assert!(replaced_line.contains("renew macOS"));
    }
}
