//! Application-level AEAD encryption for stored credentials in
//! `state/instrukt.db` (`project/instrukt/spec/feature/work/state-database`).
//!
//! Uses `ring::aead::AES_256_GCM` with a fresh 96-bit CSPRNG nonce per write
//! and length-prefixed Associated Authenticated Data binding each ciphertext
//! to its table, column, and canonical primary key. The 256-bit key lives
//! outside SQLite in machine-local `<selected INSTRUKT_HOME>/secrets.env`
//! under [`STATE_KEY_SECRET`].

use std::fmt;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use zeroize::Zeroizing;

use super::{
    BUSY_TIMEOUT, STATE_DATABASE, StateDbError, protect, quick_check, refuse_database_links,
};
use crate::config::{ensure_generated_secret, resolve_secret};
use crate::home::Home;

/// Secret name in machine-local `<selected INSTRUKT_HOME>/secrets.env`.
pub const STATE_KEY_SECRET: &str = "INSTRUKT_STATE_KEY";

/// Wire prefix identifying an AES-256-GCM encrypted credential envelope.
pub const ENVELOPE_PREFIX: &str = "enc:v1:";

const AAD_DOMAIN: &[u8] = b"instrukt-state-cred-v1";
const KEY_LEN: usize = 32;

/// 256-bit state-database credential encryption key loaded from machine-local
/// `secrets.env`. Zeroized on drop and redacted in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct StateCredentialKey(Zeroizing<[u8; KEY_LEN]>);

impl fmt::Debug for StateCredentialKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StateCredentialKey(<redacted>)")
    }
}

/// Canonical table/column/primary-key context bound as Associated Authenticated
/// Data to each encrypted credential value so ciphertexts cannot be swapped
/// across columns or rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialAad<'a> {
    McpLoginAccessToken {
        company: &'a str,
        person: &'a str,
        server: &'a str,
    },
    McpLoginRefreshToken {
        company: &'a str,
        person: &'a str,
        server: &'a str,
    },
    McpRegistrationClientSecret {
        return_id: &'a str,
    },
    McpSignInCodeVerifier {
        state_digest: &'a str,
    },
}

impl CredentialAad<'_> {
    /// Human-readable `table.column` label for diagnostics.
    pub fn field_name(self) -> &'static str {
        match self {
            Self::McpLoginAccessToken { .. } => "mcp_logins.access_token",
            Self::McpLoginRefreshToken { .. } => "mcp_logins.refresh_token",
            Self::McpRegistrationClientSecret { .. } => "mcp_registrations.client_secret",
            Self::McpSignInCodeVerifier { .. } => "mcp_sign_ins.code_verifier",
        }
    }

    fn to_bytes(self) -> Result<Vec<u8>, StateDbError> {
        let segments: [&[u8]; 6] = match self {
            Self::McpLoginAccessToken {
                company,
                person,
                server,
            } => [
                AAD_DOMAIN,
                b"mcp_logins",
                b"access_token",
                company.as_bytes(),
                person.as_bytes(),
                server.as_bytes(),
            ],
            Self::McpLoginRefreshToken {
                company,
                person,
                server,
            } => [
                AAD_DOMAIN,
                b"mcp_logins",
                b"refresh_token",
                company.as_bytes(),
                person.as_bytes(),
                server.as_bytes(),
            ],
            Self::McpRegistrationClientSecret { return_id } => [
                AAD_DOMAIN,
                b"mcp_registrations",
                b"client_secret",
                return_id.as_bytes(),
                &[],
                &[],
            ],
            Self::McpSignInCodeVerifier { state_digest } => [
                AAD_DOMAIN,
                b"mcp_sign_ins",
                b"code_verifier",
                state_digest.as_bytes(),
                &[],
                &[],
            ],
        };
        let count = match self {
            Self::McpLoginAccessToken { .. } | Self::McpLoginRefreshToken { .. } => 6,
            Self::McpRegistrationClientSecret { .. } | Self::McpSignInCodeVerifier { .. } => 4,
        };
        let mut out = Vec::new();
        for segment in &segments[..count] {
            let len = u32::try_from(segment.len()).map_err(|_| StateDbError::Invalid {
                path: PathBuf::from("state/instrukt.db"),
                message: format!(
                    "credential AAD segment for {} exceeds u32",
                    self.field_name()
                ),
            })?;
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(segment);
        }
        Ok(out)
    }
}

impl StateCredentialKey {
    /// Parse a 64-character hex string into a 256-bit credential key.
    pub fn try_from_hex(raw: &str) -> Result<Self, &'static str> {
        if raw.len() != KEY_LEN * 2 {
            return Err("INSTRUKT_STATE_KEY must be 64 hexadecimal characters (256 bits)");
        }
        let decoded = Zeroizing::new(
            hex::decode(raw)
                .map_err(|_| "INSTRUKT_STATE_KEY must be 64 hexadecimal characters (256 bits)")?,
        );
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        if decoded.len() != KEY_LEN {
            return Err("INSTRUKT_STATE_KEY must be 64 hexadecimal characters (256 bits)");
        }
        key.copy_from_slice(decoded.as_slice());
        Ok(Self(key))
    }

    /// Load `INSTRUKT_STATE_KEY` read-only from machine-local `secrets.env`.
    /// Never creates `secrets.env` or generates a key.
    pub fn load(home: &Home) -> Result<Self, StateDbError> {
        let reference = format!("${{{STATE_KEY_SECRET}}}");
        let raw = Zeroizing::new(resolve_secret(home, &reference).map_err(|err| {
            StateDbError::Invalid {
                path: home.state_db_file(),
                message: format!(
                    "cannot load {STATE_KEY_SECRET} from machine-local secrets.env: {err}"
                ),
            }
        })?);
        Self::try_from_hex(raw.as_str()).map_err(|cause| StateDbError::Invalid {
            path: home.state_db_file(),
            message: format!("invalid {STATE_KEY_SECRET} in machine-local secrets.env: {cause}"),
        })
    }

    /// Load `INSTRUKT_STATE_KEY` from machine-local `secrets.env`, or atomically
    /// generate a fresh 256-bit key under `secrets.lock` when absent. Fails
    /// closed on invalid permissions, symlinks, malformed files, or an existing
    /// invalid hex value without overwriting.
    pub fn ensure(home: &Home) -> Result<Self, StateDbError> {
        let secret = ensure_generated_secret(home, STATE_KEY_SECRET).map_err(|err| {
            StateDbError::Invalid {
                path: home.state_db_file(),
                message: format!(
                    "cannot provision {STATE_KEY_SECRET} in machine-local secrets.env: {err}"
                ),
            }
        })?;
        Self::try_from_hex(secret.expose()).map_err(|cause| StateDbError::Invalid {
            path: home.state_db_file(),
            message: format!("invalid {STATE_KEY_SECRET} in machine-local secrets.env: {cause}"),
        })
    }

    /// Encrypt `plaintext` with a fresh 96-bit CSPRNG nonce bound to `aad`.
    pub fn encrypt(&self, aad: CredentialAad<'_>, plaintext: &str) -> Result<String, StateDbError> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce_bytes)
            .map_err(|_| StateDbError::Invalid {
                path: PathBuf::from("state/instrukt.db"),
                message: format!(
                    "secure random source unavailable while encrypting {}",
                    aad.field_name()
                ),
            })?;
        let unbound =
            UnboundKey::new(&AES_256_GCM, self.0.as_ref()).map_err(|_| StateDbError::Invalid {
                path: PathBuf::from("state/instrukt.db"),
                message: format!("invalid {STATE_KEY_SECRET} key length"),
            })?;
        let sealing = LessSafeKey::new(unbound);
        let aad_bytes = aad.to_bytes()?;
        let mut in_out = Zeroizing::new(plaintext.as_bytes().to_vec());
        sealing
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(aad_bytes.as_slice()),
                &mut *in_out,
            )
            .map_err(|_| StateDbError::Invalid {
                path: PathBuf::from("state/instrukt.db"),
                message: format!("failed to encrypt stored credential {}", aad.field_name()),
            })?;
        let mut payload = Vec::with_capacity(NONCE_LEN + in_out.len());
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(in_out.as_slice());
        Ok(format!(
            "{ENVELOPE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(payload)
        ))
    }

    /// Decrypt an `enc:v1:` credential envelope and verify its AEAD tag and `aad`.
    /// Fails closed without disclosing plaintext, ciphertext, or key bytes.
    pub fn decrypt(&self, aad: CredentialAad<'_>, stored: &str) -> Result<String, StateDbError> {
        let Some(encoded) = stored.strip_prefix(ENVELOPE_PREFIX) else {
            return Err(StateDbError::Invalid {
                path: PathBuf::from("state/instrukt.db"),
                message: format!(
                    "stored credential {} is not encrypted ({ENVELOPE_PREFIX} envelope required); verify {STATE_KEY_SECRET} in machine-local secrets.env or run `instrukt mcp sign-out` to clear unusable logins",
                    aad.field_name()
                ),
            });
        };
        let mut payload = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(|_| decrypt_failed_error(aad))?,
        );
        if payload.len() < NONCE_LEN + AES_256_GCM.tag_len() {
            return Err(decrypt_failed_error(aad));
        }
        let nonce_bytes: [u8; NONCE_LEN] = payload[..NONCE_LEN]
            .try_into()
            .map_err(|_| decrypt_failed_error(aad))?;
        let unbound = UnboundKey::new(&AES_256_GCM, self.0.as_ref())
            .map_err(|_| decrypt_failed_error(aad))?;
        let opening = LessSafeKey::new(unbound);
        let aad_bytes = aad.to_bytes()?;
        let opened = opening
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(aad_bytes.as_slice()),
                &mut payload[NONCE_LEN..],
            )
            .map_err(|_| decrypt_failed_error(aad))?;
        String::from_utf8(opened.to_vec()).map_err(|_| decrypt_failed_error(aad))
    }
}

fn decrypt_failed_error(aad: CredentialAad<'_>) -> StateDbError {
    StateDbError::Invalid {
        path: PathBuf::from("state/instrukt.db"),
        message: format!(
            "cannot decrypt stored credential {} under {STATE_KEY_SECRET} in machine-local secrets.env (wrong key, tampered ciphertext, or mismatched context); restore the matching {STATE_KEY_SECRET} or run `instrukt mcp sign-out` to clear unusable logins",
            aad.field_name()
        ),
    }
}

/// Classification of one non-`NULL` stored credential value shared by read-only
/// inspection and transactional encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredCredentialKind {
    Plaintext,
    Envelope,
}

/// Classify a stored credential value as either an `enc:v1:` envelope or
/// plaintext.
pub fn classify_stored_credential(value: &str) -> StoredCredentialKind {
    if value.starts_with(ENVELOPE_PREFIX) {
        StoredCredentialKind::Envelope
    } else {
        StoredCredentialKind::Plaintext
    }
}

/// Count of plaintext vs `enc:v1:` credential values found in a state database.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CredentialInventory {
    pub plaintext_values: usize,
    pub envelope_values: usize,
}

impl CredentialInventory {
    pub fn has_plaintext(self) -> bool {
        self.plaintext_values > 0
    }

    pub fn has_envelopes(self) -> bool {
        self.envelope_values > 0
    }

    pub fn has_any(self) -> bool {
        self.has_plaintext() || self.has_envelopes()
    }

    fn record(&mut self, value: &str) {
        match classify_stored_credential(value) {
            StoredCredentialKind::Plaintext => self.plaintext_values += 1,
            StoredCredentialKind::Envelope => self.envelope_values += 1,
        }
    }
}

fn table_exists(conn: &Connection, path: &Path, table: &str) -> Result<bool, StateDbError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get::<_, bool>(0),
    )
    .map_err(StateDbError::sqlite(path))
}

/// Read-only inventory of stored credential columns across `mcp_logins`,
/// `mcp_registrations`, and `mcp_sign_ins`. Safely returns zeros for older
/// databases lacking those tables and requires no `INSTRUKT_STATE_KEY`.
pub fn inspect_stored_credentials(
    conn: &Connection,
    path: &Path,
) -> Result<CredentialInventory, StateDbError> {
    let mut inventory = CredentialInventory::default();
    if table_exists(conn, path, "mcp_logins")? {
        let mut stmt = conn
            .prepare("SELECT access_token, refresh_token FROM mcp_logins")
            .map_err(StateDbError::sqlite(path))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(StateDbError::sqlite(path))?;
        for row in rows {
            let (access_token, refresh_token) = row.map_err(StateDbError::sqlite(path))?;
            inventory.record(&access_token);
            if let Some(refresh_token) = refresh_token {
                inventory.record(&refresh_token);
            }
        }
    }
    if table_exists(conn, path, "mcp_registrations")? {
        let mut stmt = conn
            .prepare("SELECT client_secret FROM mcp_registrations WHERE client_secret IS NOT NULL")
            .map_err(StateDbError::sqlite(path))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StateDbError::sqlite(path))?;
        for row in rows {
            inventory.record(&row.map_err(StateDbError::sqlite(path))?);
        }
    }
    if table_exists(conn, path, "mcp_sign_ins")? {
        let mut stmt = conn
            .prepare("SELECT code_verifier FROM mcp_sign_ins WHERE code_verifier IS NOT NULL")
            .map_err(StateDbError::sqlite(path))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StateDbError::sqlite(path))?;
        for row in rows {
            inventory.record(&row.map_err(StateDbError::sqlite(path))?);
        }
    }
    Ok(inventory)
}

fn ensure_encrypted_value(
    path: &Path,
    key: &StateCredentialKey,
    aad: CredentialAad<'_>,
    value: &str,
) -> Result<Option<String>, StateDbError> {
    match classify_stored_credential(value) {
        StoredCredentialKind::Plaintext => key.encrypt(aad, value).map(Some),
        StoredCredentialKind::Envelope => {
            // Never double-encrypt an existing envelope; authenticate under the
            // active key and AAD and fail closed if verification does not pass.
            key.decrypt(aad, value).map_err(|_| StateDbError::Invalid {
                path: path.to_path_buf(),
                message: format!(
                    "stored credential {} in {} holds an {ENVELOPE_PREFIX} envelope that failed verification under {STATE_KEY_SECRET} (wrong key, tampered ciphertext, or mismatched context)",
                    aad.field_name(),
                    path.display()
                ),
            })?;
            Ok(None)
        }
    }
}

/// Idempotently encrypt every plaintext credential value across `mcp_logins`,
/// `mcp_registrations`, and `mcp_sign_ins` inside `tx`.
///
/// Existing `enc:v1:` envelopes are authenticated under `key` and their
/// table/column/row AAD: valid envelopes are left untouched (zero
/// double-encryption), while foreign-key or tampered envelopes fail closed
/// without ever re-encrypting. Returns `Ok(true)` iff at least one plaintext
/// value was encrypted.
pub(super) fn encrypt_stored_credentials_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    key: &StateCredentialKey,
) -> Result<bool, StateDbError> {
    let mut changed = false;

    if table_exists(tx, path, "mcp_logins")? {
        type LoginRow = (String, String, String, String, Option<String>);
        let rows: Vec<LoginRow> = {
            let mut stmt = tx
                .prepare(
                    "SELECT company, person, server, access_token, refresh_token FROM mcp_logins",
                )
                .map_err(StateDbError::sqlite(path))?;
            stmt.query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(StateDbError::sqlite(path))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StateDbError::sqlite(path))?
        };
        let mut update = tx
            .prepare(
                "UPDATE mcp_logins
                 SET access_token = ?1, refresh_token = ?2
                 WHERE company = ?3 AND person = ?4 AND server = ?5",
            )
            .map_err(StateDbError::sqlite(path))?;
        for (company, person, server, access_token, refresh_token) in rows {
            let new_access = ensure_encrypted_value(
                path,
                key,
                CredentialAad::McpLoginAccessToken {
                    company: &company,
                    person: &person,
                    server: &server,
                },
                &access_token,
            )?;
            let new_refresh = match refresh_token.as_deref() {
                Some(refresh) => ensure_encrypted_value(
                    path,
                    key,
                    CredentialAad::McpLoginRefreshToken {
                        company: &company,
                        person: &person,
                        server: &server,
                    },
                    refresh,
                )?,
                None => None,
            };
            if new_access.is_some() || new_refresh.is_some() {
                let stored_access = new_access.as_deref().unwrap_or(&access_token);
                let stored_refresh = new_refresh.as_deref().or(refresh_token.as_deref());
                update
                    .execute(params![
                        stored_access,
                        stored_refresh,
                        company,
                        person,
                        server,
                    ])
                    .map_err(StateDbError::sqlite(path))?;
                changed = true;
            }
        }
    }

    if table_exists(tx, path, "mcp_registrations")? {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT return_id, client_secret FROM mcp_registrations WHERE client_secret IS NOT NULL",
                )
                .map_err(StateDbError::sqlite(path))?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(StateDbError::sqlite(path))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(StateDbError::sqlite(path))?
        };
        let mut update = tx
            .prepare("UPDATE mcp_registrations SET client_secret = ?1 WHERE return_id = ?2")
            .map_err(StateDbError::sqlite(path))?;
        for (return_id, client_secret) in rows {
            if let Some(encrypted) = ensure_encrypted_value(
                path,
                key,
                CredentialAad::McpRegistrationClientSecret {
                    return_id: &return_id,
                },
                &client_secret,
            )? {
                update
                    .execute(params![encrypted, return_id])
                    .map_err(StateDbError::sqlite(path))?;
                changed = true;
            }
        }
    }

    if table_exists(tx, path, "mcp_sign_ins")? {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT state_digest, code_verifier FROM mcp_sign_ins WHERE code_verifier IS NOT NULL",
                )
                .map_err(StateDbError::sqlite(path))?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(StateDbError::sqlite(path))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(StateDbError::sqlite(path))?
        };
        let mut update = tx
            .prepare("UPDATE mcp_sign_ins SET code_verifier = ?1 WHERE state_digest = ?2")
            .map_err(StateDbError::sqlite(path))?;
        for (state_digest, code_verifier) in rows {
            if let Some(encrypted) = ensure_encrypted_value(
                path,
                key,
                CredentialAad::McpSignInCodeVerifier {
                    state_digest: &state_digest,
                },
                &code_verifier,
            )? {
                update
                    .execute(params![encrypted, state_digest])
                    .map_err(StateDbError::sqlite(path))?;
                changed = true;
            }
        }
    }

    Ok(changed)
}

/// Replace plaintext stored credentials in place inside a pre-migration backup
/// SQLite copy (`backup_db_path`), preserving `PRAGMA user_version` and every
/// non-credential table/row.
///
/// Refuses symlinks on the database and its sidecars. Fails closed without
/// modifying the copy if any existing `enc:v1:` envelope fails verification
/// under `key`. When any plaintext value is encrypted, switches to `DELETE`
/// journal mode, runs `VACUUM` to eradicate freelist pages and cell slack,
/// enforces mode `0600`, and verifies `PRAGMA quick_check`. Returns `Ok(true)`
/// iff plaintext credentials were replaced.
pub fn encrypt_stored_credentials_in_backup(
    backup_db_path: &Path,
    key: &StateCredentialKey,
) -> Result<bool, StateDbError> {
    refuse_database_links(STATE_DATABASE, backup_db_path)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = crate::fsx::open_database(backup_db_path, flags)
        .map_err(StateDbError::sqlite(backup_db_path))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(StateDbError::sqlite(backup_db_path))?;

    let changed = {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StateDbError::sqlite(backup_db_path))?;
        let changed = encrypt_stored_credentials_in_tx(&tx, backup_db_path, key)?;
        if changed {
            tx.commit().map_err(StateDbError::sqlite(backup_db_path))?;
        }
        changed
    };

    if changed {
        conn.pragma_update(None, "journal_mode", "DELETE")
            .map_err(StateDbError::sqlite(backup_db_path))?;
        conn.execute_batch("VACUUM")
            .map_err(StateDbError::sqlite(backup_db_path))?;
        drop(conn);
        protect(backup_db_path)?;
        quick_check(backup_db_path)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn test_key(byte: u8) -> StateCredentialKey {
        let hex_key = hex::encode([byte; KEY_LEN]);
        StateCredentialKey::try_from_hex(&hex_key).unwrap()
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn aead_round_trip_uses_fresh_nonces_and_rejects_plaintext_wrong_key_tampering_and_swapped_aad()
    {
        let key = test_key(0x11);
        let other_key = test_key(0x22);
        let aad = CredentialAad::McpLoginAccessToken {
            company: "acme",
            person: "alice@example.com",
            server: "drive",
        };
        let secret = "ya29.super-secret-oauth-access-token";

        let ct1 = key.encrypt(aad, secret).unwrap();
        let ct2 = key.encrypt(aad, secret).unwrap();
        assert_eq!(
            classify_stored_credential(&ct1),
            StoredCredentialKind::Envelope
        );
        assert_ne!(
            ct1, ct2,
            "fresh 96-bit nonces must yield distinct ciphertexts"
        );
        assert!(!ct1.contains(secret));
        assert_eq!(key.decrypt(aad, &ct1).unwrap(), secret);
        assert_eq!(key.decrypt(aad, &ct2).unwrap(), secret);

        // Plaintext without enc:v1: prefix fails closed without disclosing value.
        let plain_err = key.decrypt(aad, secret).unwrap_err();
        assert!(!plain_err.to_string().contains(secret));
        insta::assert_snapshot!(
            plain_err,
            @"stored credential mcp_logins.access_token is not encrypted (enc:v1: envelope required); verify INSTRUKT_STATE_KEY in machine-local secrets.env or run `instrukt mcp sign-out` to clear unusable logins"
        );

        // Wrong key fails closed without disclosing ciphertext or key material.
        let wrong_key_err = other_key.decrypt(aad, &ct1).unwrap_err();
        assert!(!wrong_key_err.to_string().contains(&ct1));
        insta::assert_snapshot!(
            wrong_key_err,
            @"cannot decrypt stored credential mcp_logins.access_token under INSTRUKT_STATE_KEY in machine-local secrets.env (wrong key, tampered ciphertext, or mismatched context); restore the matching INSTRUKT_STATE_KEY or run `instrukt mcp sign-out` to clear unusable logins"
        );

        // Flipped ciphertext/tag bit fails closed.
        let mut raw = URL_SAFE_NO_PAD
            .decode(ct1.strip_prefix(ENVELOPE_PREFIX).unwrap())
            .unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = format!("{ENVELOPE_PREFIX}{}", URL_SAFE_NO_PAD.encode(&raw));
        assert!(matches!(
            key.decrypt(aad, &tampered),
            Err(StateDbError::Invalid { .. })
        ));

        // Swapped AAD (company, person, server, or column) fails closed.
        for wrong_aad in [
            CredentialAad::McpLoginAccessToken {
                company: "other",
                person: "alice@example.com",
                server: "drive",
            },
            CredentialAad::McpLoginAccessToken {
                company: "acme",
                person: "bob@example.com",
                server: "drive",
            },
            CredentialAad::McpLoginAccessToken {
                company: "acme",
                person: "alice@example.com",
                server: "gmail",
            },
            CredentialAad::McpLoginRefreshToken {
                company: "acme",
                person: "alice@example.com",
                server: "drive",
            },
        ] {
            assert!(matches!(
                key.decrypt(wrong_aad, &ct1),
                Err(StateDbError::Invalid { .. })
            ));
        }
    }

    #[test]
    fn key_hex_validation_rejects_malformed_input_and_debug_redacts_material() {
        let hex_key = hex::encode([0xab; KEY_LEN]);
        let key = StateCredentialKey::try_from_hex(&hex_key).unwrap();
        assert_eq!(format!("{key:?}"), "StateCredentialKey(<redacted>)");
        assert!(!format!("{key:?}").contains("abab"));

        for invalid in ["", "abcd", &"zz".repeat(32), &format!("{hex_key}00")] {
            assert!(StateCredentialKey::try_from_hex(invalid).is_err());
        }
    }

    #[test]
    fn backup_encryption_replaces_plaintext_vacuums_preserves_version_is_idempotent_and_refuses_foreign_envelopes()
     {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("backup-state.db");
        let key = test_key(0x33);
        let foreign_key = test_key(0x44);

        let access = "plain-backup-access-token-8821";
        let refresh = "plain-backup-refresh-token-9932";
        let client_secret = "plain-backup-dcr-secret-7743";
        let verifier = "plain-backup-pkce-verifier-6654";

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(include_str!("schema-v45.sql")).unwrap();
            conn.execute(
                "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
                 VALUES ('11111111111111111111111111111111', 'demo', 'keep-work', 'change', 'active', '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mcp_registrations (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at)
                 VALUES ('ret-1', 'acme', 'drive', NULL, 'https://issuer.example', 0, 'cid-1', ?1, NULL, 'https://in.example/ret-1', '2026-12-01T00:00:00Z', NULL)",
                [client_secret],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
                 VALUES ('acme', 'alice@example.com', 'drive', 'https://mcp.example', 'sub:alice', 'ret-1', ?1, NULL, 1, ?2, 'openid', '2026-12-01T00:00:00Z', NULL, NULL)",
                params![access, refresh],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mcp_sign_ins (state_digest, company, person, server, return_id, resource, scopes, generation, connector, conversation, message, recipient, code_verifier, nonce, link, created_at, expires_at, state)
                 VALUES ('digest-1', 'acme', 'alice@example.com', 'drive', 'ret-1', 'https://mcp.example', 'openid', 0, 'slack', 'D1', 'm1', 'UALICE', ?1, NULL, 'https://auth.example', '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open')",
                [verifier],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 55).unwrap();
        }

        // First pass encrypts all 4 columns, scrubs plaintext via VACUUM, keeps v55 & retained work.
        assert!(encrypt_stored_credentials_in_backup(&db_path, &key).unwrap());
        let raw_bytes = std::fs::read(&db_path).unwrap();
        for plain in [access, refresh, client_secret, verifier] {
            assert!(
                !contains_bytes(&raw_bytes, plain.as_bytes()),
                "plaintext leaked in backup file"
            );
        }
        assert_eq!(
            std::fs::symlink_metadata(&db_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let (stored_access, stored_refresh, stored_secret, stored_verifier) = {
            let conn = Connection::open(&db_path).unwrap();
            let version: u32 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(version, 55);
            let todos: i64 = conn
                .query_row(
                    "SELECT count(*) FROM todos WHERE slug = 'keep-work'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(todos, 1);
            let (a, r): (String, String) = conn
                .query_row(
                    "SELECT access_token, refresh_token FROM mcp_logins WHERE company = 'acme'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            let s: String = conn
                .query_row(
                    "SELECT client_secret FROM mcp_registrations WHERE return_id = 'ret-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let v: String = conn
                .query_row(
                    "SELECT code_verifier FROM mcp_sign_ins WHERE state_digest = 'digest-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            (a, r, s, v)
        };
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginAccessToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &stored_access
            )
            .unwrap(),
            access
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &stored_refresh
            )
            .unwrap(),
            refresh
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpRegistrationClientSecret { return_id: "ret-1" },
                &stored_secret
            )
            .unwrap(),
            client_secret
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpSignInCodeVerifier {
                    state_digest: "digest-1",
                },
                &stored_verifier
            )
            .unwrap(),
            verifier
        );

        // Second pass with the same key is a complete no-op (zero double-encryption).
        let bytes_before_rerun = std::fs::read(&db_path).unwrap();
        assert!(!encrypt_stored_credentials_in_backup(&db_path, &key).unwrap());
        assert_eq!(std::fs::read(&db_path).unwrap(), bytes_before_rerun);

        // Foreign key refuses existing enc:v1: envelopes without modifying the file.
        let err = encrypt_stored_credentials_in_backup(&db_path, &foreign_key).unwrap_err();
        let normalized = err
            .to_string()
            .replace(db_path.to_str().unwrap(), "[BACKUP]");
        insta::assert_snapshot!(
            normalized,
            @"stored credential mcp_logins.access_token in [BACKUP] holds an enc:v1: envelope that failed verification under INSTRUKT_STATE_KEY (wrong key, tampered ciphertext, or mismatched context)"
        );
        assert_eq!(std::fs::read(&db_path).unwrap(), bytes_before_rerun);

        // Pre-v45 DB lacking MCP tables returns false cleanly.
        let pre_v45 = dir.path().join("pre-v45.db");
        {
            let conn = Connection::open(&pre_v45).unwrap();
            conn.execute_batch(
                "CREATE TABLE legacy (id INTEGER PRIMARY KEY); PRAGMA user_version = 40;",
            )
            .unwrap();
        }
        assert!(!encrypt_stored_credentials_in_backup(&pre_v45, &key).unwrap());

        // Symlink backup path is refused before opening.
        let link_path = dir.path().join("link.db");
        symlink(&db_path, &link_path).unwrap();
        assert!(matches!(
            encrypt_stored_credentials_in_backup(&link_path, &key),
            Err(StateDbError::Symlink { .. })
        ));
    }
}
