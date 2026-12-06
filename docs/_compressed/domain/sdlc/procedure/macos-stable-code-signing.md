---
source_sha256: 72ac184a461ddfc0897351144eefeb457cc17fcaf715d9b428b911ea0d6a3517
model: gpt-6.2-astra
---
- scope = locally built binary/app bundle on machine that runs it, project build path capable of signing; direct toolchain builds bypass signing. Distribution to uncontrolled machines requires separately decided issued developer identity.
- stable OS identity = signing authority + signing identifier; shared machine-local authority, unique identifier per executable preserve Full Disk Access, other TCC, firewall and keychain grants.
### 1. Ensure authority exists
- MUST count named certificates with `security find-certificate -a -c "<name>"`; none -> create one self-signed Code Signing certificate under that name for all projects on machine. NEVER require presence in `security find-identity -v` -- no trusted root, yet `codesign` signs and verifies.
- MUST fail on duplicate names; deletion by name also refused, address each by fingerprint. Treat certificate itself as durable machine state, never casually recreate -- OS remembers certificate, not human name.
### 2. Set stable unique identifier
- MUST pass `--identifier` with lifetime reverse-DNS name per executable. Bundle -> read declared bundle identifier, never infer from existing signature -- linker may name executable, automatic toolchain may embed build-specific suffix.
### 3. Sign during build
- MUST run `codesign --force --options runtime --timestamp=none --keychain <dedicated-keychain> --identifier <reverse-dns-name> --sign <authority-fingerprint> <artifact>` in project build target immediately after production; fingerprint prevents ambiguous selection, `--force` replaces signature idempotently; omit trusted timestamp for reproducible offline signing.
- MUST for unattended builds use dedicated signing keychain opened for bounded run window by machine-generated secret stored outside that keychain. If absent from user's search list, append without removing/reordering entries or changing default keychain. Confirm registration before key use; existing registration untouched -- explicit `--keychain` still requires discovery.
- MUST bound every keychain and `codesign` call by its own deadline; fail if unable to sign, never wait for person -- login keychain auto-unlocks only at graphical login, otherwise requires keychain password (normally login password), risking dialog or `errSecInternalComponent`.
### 4. Confirm on every run
- MUST pass `codesign --verify --strict`; check `codesign -dvvv <artifact>` reports expected certificate authority and identifier. Linker `Signature=adhoc` = no authority, code-directory hash identity; unsigned = executable hash -- both change across rebuilds.
### 5. Grant per executable
- MUST grant Full Disk Access and firewall rules per executable; never share identifiers -- shared identifier permits inherited grants. Key-only network filter treats all artifacts under key as one; constrain each rule by executable path with identity checking.
### 6. Prove grant survives
- MUST rebuild and re-sign via same build path, exercise permission again, evidence one rebuild without prompt. Failed survival -> resolve what else OS matched before attaching more grants.
- MUST on recurring prompts check signed vs ad-hoc, explicit identifier and project build path. Identifier change -> re-sign before attaching grants; later identifier/certificate change voids existing grants.
- missing authority = same-name replacement voids old grants; reissue unless original certificate/private key restored. Optional export creates second private-key copy: keep on same machine with its credentials, outside repositories, random passphrase, prove readability with passphrase before relying on backup.
- MUST at import grant access to signing and keychain tools; keep creation-time export as backup -- signing-only key access can prevent later export.
- MUST create separate authority on each additional machine -- grants are machine-local; importing authority only spreads key.
