---
description: Encrypt stored credentials in state/instrukt.db at rest using application-level AES-256-GCM AEAD via ring with table/column/row AAD and a machine-local key in secrets.env, rather than SQLCipher whole-database encryption or per-column age encryption.
number: 9
date: 2026-12-09
---

# Application-Level AEAD for State Database Credentials — ADR

## Context

`state/instrukt.db` stores OAuth credentials obtained during MCP sign-in (`mcp_logins.access_token`, `mcp_logins.refresh_token`), confidential dynamic client secrets returned by RFC 7591 registration (`mcp_registrations.client_secret`), and active PKCE verifiers while a sign-in is open (`mcp_sign_ins.code_verifier`). Google's Workspace API User Data and Developer Policy requires OAuth tokens to be encrypted at rest, and leaving tokens in plaintext inside `state/instrukt.db` violates that policy and exposes them in any raw copy of the database file.

Three architectural constraints govern the encryption mechanism:

1. **Stay on SQLite with unchanged tooling and sidecar-free inspection.** `state/instrukt.db` is read without opening a disk connection or creating sidecars via raw page and WAL inspection (`_snapshot.rs`), snapshotted live via `rusqlite`'s online backup API for `instrukt backup run` and pre-migration backups, and inspected with standard SQLite tooling.
2. **Zero added SQLite lock waits or busy timeouts.** Every write to `state/instrukt.db` serializes under `state/writer.lock`; non-credential writes (`todos`, `events`, `conversation_turns`, reviews) must pay zero cryptographic overhead, and credential writes must perform key loading and encryption outside `state/writer.lock`.
3. **Zero new workspace dependencies or advisory exceptions.** The workspace already pins `ring` (`0.17.14`), `base64`, `hex`, and `zeroize`, and keeps `age` (`0.11`) for streaming whole-archive home backups (`home-backup`), where `age` currently carries tracked RustSec advisory ignores.

## Decision

Encrypt stored credential column values in the application layer inside `instrukt-core::state_db` before writing them to SQLite, and decrypt them after reading:

- **Cipher and envelope:** `ring::aead::AES_256_GCM` with a fresh 96-bit random nonce (`ring::rand::SystemRandom`) per write, encoded as a self-identifying versioned `TEXT` envelope: `enc:v1:<base64url-no-pad(nonce_12 || ciphertext || tag_16)>`.
- **Associated Authenticated Data (AAD):** Every encrypted value binds its table name, column name, and canonical row primary key via length-prefixed AAD so ciphertexts cannot be swapped across rows, companies, speakers, servers, or columns.
- **Key home:** One 256-bit key (`INSTRUKT_STATE_KEY`, 64 lowercase hex characters) stored in the machine's owner-only secrets file `<selected INSTRUKT_HOME>/secrets.env` (`project/instrukt/spec/feature/configuration/owned-files`), never in `state/instrukt.db`, `instrukt.yaml`, or any company home. It is reused if pre-provisioned by the operator, or generated atomically under `secrets.lock` (mode `0600`) at the schema upgrade boundary or first encrypted credential write.
- **Lock boundary:** Key loading/provisioning and encryption run before acquiring `state/writer.lock` (or in memory using a pre-loaded key during schema migration and compare-and-swap renewal); decryption runs outside the lock or in memory on already-loaded keys.
- **Fail-closed reads:** Any non-NULL value in an encrypted column on schema 56 or newer that lacks the `enc:v1:` envelope, fails AEAD verification, or cannot load a valid 256-bit `INSTRUKT_STATE_KEY` refuses the operation without disclosing key bytes or ciphertext. Explicit sign-out still deletes unusable rows while skipping best-effort revocation so operators and speakers can always recover.

## Alternatives Considered

- **Whole-database encryption with SQLCipher.** Rejected: replaces `rusqlite`'s bundled SQLite build with a non-standard crypto-linked native SQLite build, breaks `_snapshot.rs`'s sidecar-free raw SQLite header/WAL reader, complicates `sqlite3` recovery and `online_backup`, and forces page-level encryption overhead onto every non-credential table write under `state/writer.lock`.
- **Per-column `age` (X25519) encryption.** Rejected: `age` is designed for streaming files/archives (as used by `home-backup`), carries a ~200+ byte asymmetric header and Curve25519 scalar multiplication per field, offers no native AAD for row/column binding against ciphertext substitution, and deepens reliance on a crate with active advisory ignores.
- **Company-scoped keys (`companies/<name>/secrets.env`).** Rejected: `state/instrukt.db` is machine-scoped across companies (and holds host-level registrations), and company homes are agent-accessible checkouts where neither OAuth tokens nor their decryption key belong (`project/instrukt/spec/feature/runner/mcp-access`).

## Consequences

- **Positive:** Standard SQLite file format, `_snapshot.rs`, `online_backup`, and `home-backup` stay intact; non-credential transactions incur zero overhead; `state/writer.lock` holds no filesystem I/O for `secrets.env`; zero new crates enter `Cargo.lock`; `home-backup` automatically backs up and restores `secrets.env` alongside `state/instrukt.db` inside its client-side `age`-encrypted archive.
- **Negative:** Losing `INSTRUKT_STATE_KEY` without a backup makes previously stored MCP logins unreadable until cleared via `instrukt mcp sign-out` and re-signed in. Online multi-key rotation is not included in `enc:v1:`; the versioned prefix reserves `enc:v2:` if key-ID rotation is needed later.
