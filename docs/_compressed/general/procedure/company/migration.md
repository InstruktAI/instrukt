---
source_sha256: 44260aa65277ddf4768ff9e96a5e0079e1b9def86b258571783cba112ee27c03
model: gemini-4-neon
---
- Required reads = [general/policy/onboarding](../../policy/onboarding.md).
- goal = move one hosted company cleanly between host boxes keeping `instrukt` state, conversations, runtime threads, and provider logins intact with zero dual-active connector overlap.
- preconditions = source guest running | storage readable; operator access on both host boxes; destination host box ready per `general/procedure/company/hosting`; secrets/keys/passkeys move only via owner-only storage | private secret entry (`general/policy/onboarding`), NEVER chat or committed files.
## Steps
1. MUST choose transfer mode: default (safe across `arm64` <-> `x86_64` and across Lima/OrbStack/Incus) -> fresh guest on destination (`general/procedure/company/hosting` Steps 1-3 + base tool install of Step 4) + 3-root state transfer; optional shortcut ONLY on matching CPU arch + guest backend -> direct guest image export/import after Step 2 git cleanliness check, then Steps 5-6.
2. MUST pre-flight source guest before stopping: inspect `~/.instrukt/companies/<key>/` and all `projects/` repos, commit/push wanted work | confirm discard with owner (state-bundle migration re-clones from remotes); record company and project remote URLs; confirm offsite backup credentials and age identity key if using `instrukt backup run` / `instrukt backup restore`.
3. MUST provision fresh destination guest for `<key>` (`general/procedure/company/hosting` Steps 1-3 + Docker, `instrukt`, runtime, agent CLIs); NEVER start `instrukt run` or connectors yet -- prevents dual-active overlap.
4. MUST snapshot `~/.instrukt/` via `instrukt backup run` (or offline consistent copy if offsite backup unconfigured); stop source guest `instrukt` runner and runtime service cleanly (keep stopped as rollback, do not delete yet); transfer 3 portable state roots over encrypted channel preserving owner-only perms (`0700`/`0600`):
- `~/.instrukt/` via `instrukt backup restore` (verified SQLite integrity).
- runtime data dir (e.g. `~/.t3/userdata`: projects, threads, server keys).
- provider CLI login dirs (e.g. `~/.claude`, `~/.codex`: BYOS logins).
5. MUST re-clone company repo into `~/.instrukt/companies/<key>/` and `projects/` repos preserving restored gitignored files (`company.yaml`, `secrets.env`, `.instrukt/`); adopt/sync doctrine (`instrukt sync`); run `instrukt install`, confirm `instrukt install --check` and `instrukt config validate --company <key>` clean; start destination runtime + runner while source stays stopped; confirm `instrukt events status` shows all connectors healthy; re-link operator remote runtime UI (and verify owner link if used).
6. MUST prove live operation on destination (connector answer + member-login tool call + prior thread history visible) and confirm offsite `instrukt backup run` succeeds from destination; ONLY THEN remove stopped source guest and prune stale remote link (`general/policy/shared-machine-resources`).
## Outputs
- company guest running live on destination host box with restored `instrukt` state, runtime threads, and provider logins; zero duplicate replies; live proof confirmed; source guest retired.
## Recovery
- destination fails validation/admission before cutover -> keep destination stopped, fix prerequisite | restart untouched source guest immediately for zero data loss.
- restored provider login rejected -> re-sign that CLI in once inside destination (`general/procedure/company/hosting` Step 4) leaving other state intact.
- cross-arch binary/cache mismatch -> remove only regenerable caches/binaries and reinstall for destination arch; NEVER delete restored SQLite DBs, `secrets.env`, or login tokens.
- accidental dual-active connectors -> stop source runner immediately, verify `instrukt events status` on destination alone, clarify any duplicate channel message.
