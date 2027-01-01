---
source_sha256: c22cac5a372045484f418353ad37cd986b3b74adac62f2272280acb8281fd396
model: gpt-6.3-astra
---
- goal = turn handed company material (file, zip archive, or folder; operator session, onboarding, or company chat) into reviewed company knowledge snippets and `sources/<64-hex>.yaml` entries after validity-and-currency walk-through with session human, committing no raw material, with informational closing report of what became `public`.
- preconditions = company repository checkout available (serving home in chat, company repo in operator session); human in session handed material and is available for walk-through.

## Steps

- scope = knowledge intake; transaction document belongs with business record, enters walk-through only when also supplying company knowledge.
1. MUST inventory and hash every handed file on the fly without copying raw material into company repository:
- MUST unpack zip archive into scratch directory outside company repository and inspect each member individually.
- MUST compute SHA-256 content identity (`shasum -a 256` | `sha256sum`) over exact bytes and check `sources/<64-hex>.yaml` (`general/spec/source-records`); when `sources/` absent or earlier run not yet integrated in checkout, treat committed knowledge under `docs/project/` as truth and compare against it.
- MUST name every unreadable file and any chat file marked not delivered in member envelope (with stated cause) to human; NEVER silently skip or record as accepted.
- already recorded (same hash) -> NEVER extract again; MUST tell human per file what was decided and when, ask only confirm or reverse; keep previously ignored parts ignored on unchanged source; identical bytes under further filename -> plan to append name to existing entry's `names` list.
- changed version of earlier source (new hash) -> MUST locate earlier entry, compare new file ONLY against snippets predecessor produced and its recorded `left_out` notes, prepare proposed additions/revisions; preserve every human edit/update since (NEVER revert to older source text); keep previously left-out parts out unless human asks to revisit; plan new `sources/<64-hex>.yaml` naming `supersedes: sha256:<previous-64-hex>`.
- credentials in material (alone or inside archive) -> MUST reject, produce no snippets, record `rejected` for holding credentials with NO credential text anywhere in entry, tell human which file without repeating credential, direct needed credentials to company secret storage (`instrukt secrets set`, company-scoped; check `instrukt secrets set -h`).
2. MUST before writing group new/changed material for one short human walk-through by original's contribution (`general/principle/artifact-preservation`); give recommendation reasons, proposed snippet IDs per source and omissions.
- conversational groups only = consolidate (current facts suffice) | consolidate and preserve (facts and work both matter) | keep for reference (original needed -> record when to consult and where to find instead of transcribing) | leave out (no useful addition to knowledge) | owner decision (unclear validity, audience, retention or independent value -> state question and stakes).
- MUST check validity and currency with human, agree what to preserve, confirm location once per source or propose home for new upload (`none` = no original retained); keep uncertain decisions open; apply corrections.
- NEVER infer deletion authority from exclusion, ask snippet-by-snippet approval or show/ask about snippet visibility.
- discarded file -> no snippets, `rejected` entry with human's reason.
- ignored part -> appears in no snippet, `part-ignored` entry with `left_out` notes.
- outdated extracted content -> dropped.
- updated/corrected content -> written to human's account.
- NEVER write any snippet or `sources/` entry until walk-through finishes.
3. MUST in company chat session with non-admin speaker (`admin=false`) stop before creating worktree, branch, or commit: remove temporary scratch directory and route post-walk-through proposed snippets and source-record metadata (`identity`, `names`, `size`, `disposition`, `location`, `left_out`) to company's feedback channel (or workspace admins) only within intended audience under `company/procedure/assistance` Step 3 so verified admin approves before anything is committed; in operator session or verified admin chat turn (`admin=true`), author snippets, citations, visibility, and source records in separate git worktree on new branch from default branch so serving home stays clean (`general/policy/commits`):
- MUST for retained original follow `company/policy/file-storage` before relying on location; preservation pending -> keep affected source open and tell owner what is needed; connect decision to result via existing reason, location and produced IDs.
- MUST author accepted/revised snippets under `docs/project/` and update `docs/project/index.yaml` as warranted (`general/spec/snippet-authoring-schema`, `general/policy/snippet-value-contract`).
- MUST apply `general/procedure/index-curation` when changing how readers find a procedure.
- MUST cite retained edition or state no original kept; audience cannot see source location -> keep location in authorized source record alone; public guidance may link only to approved public edition.
- MUST set and curate each snippet's `visibility` (`local`, `internal` default, `public`) per `general/policy/artifact-scope` without involving human; while company's public line not yet established in company knowledge, keep every snippet from ingestion non-public.
- MUST write each `sources/<64-hex>.yaml` entry (`general/spec/source-records`: `identity`, `names`, `size`, `handled_at`, `disposition`, `reason`, optional `left_out`, `produced`, `location`, optional `supersedes`) reflecting post-walk-through outcome incl. rejected and part-ignored; NEVER copy/stage handed raw material or unpacked archive files in repo; remove temporary scratch directory once done.
- MUST run `instrukt docs render` in authoring worktree, stage updated `docs/`, rendered `AGENTS.md`, and `sources/*.yaml`, commit with clear message, verify with `instrukt docs render --check`, push branch; retain authoring worktree through review/integration, clean up once integrated or closed.
4. MUST follow ordinary independent knowledge review on pushed proposal (confirms visibility) and deliver closing report:
- operator session -> read proposal PR via repository host (MCP | `gh`) until review confirms snippets, deliver closing report in session.
- company chat session -> read proposal via declared repository-host MCP if available, or on Git-remote-only company run `git fetch` and check proposal head contained in remote canonical branch (integration follows only approving review); deliver closing report via `instrukt company reply`; verdict not arrived within turn -> deliver on conversation's next turn.
- closing report = each snippet from that run now `public` by canonical ID with one-line reason, or `none`; strictly informational, asks nothing, gates nothing, requires no reply.

## Outputs

- reviewed company knowledge snippets under `docs/project/` citing sources, matching `sources/<64-hex>.yaml` committed beside them with no raw material stored, and one informational closing report listing run's `public` snippets.

## Recovery

- multi-turn walk-through in chat -> work from delivering turn's extraction; member re-sends file if re-reading needed; SHA-256 hash recognizes recorded files.
- concurrent runs touch same hash -> repo review/integration surfaces `sources/<64-hex>.yaml` collision; later run's walk-through resolves.
- review requests changes -> revise in retained authoring worktree, rerun `instrukt docs render` and `instrukt docs render --check`, push, deliver closing report once review confirms.
