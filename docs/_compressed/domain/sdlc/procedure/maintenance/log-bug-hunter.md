---
source_sha256: 18a5f4635e7b9dcf92d9801f8575210649c4da2eb9177a596eb8f06f74403425
model: gpt-6.3-astra
---
- owner = authorized recurring `task` todo (`sdlc/spec/todo-kind-task`), dispatched by runner when due in target project; `task-plan` names procedure, slug identifies task, task record supplies slug/schedule/project. Bug lifecycle owns diagnosis/implementation.
- prerequisites = project log name, task schedule, project log reader, `instrukt todo list`, `instrukt todo artifacts read`, `instrukt docs index`, `git`; procedure owns checkpoint schema.
- MUST each firing replace checkpoint at `{project_root}/.instrukt/workspace/{slug}/checkpoint.json`, reference it in task `log` under `run-task`; separate outcome stamp records success/error. Known-issue suppressions live independently of checkpoint.

### 1. Establish the scan window for this project
- MUST read prior checkpoint; absent -> first-run defaults; unreadable/schema-invalid present -> stop, report failure, record problem in transcript and preserve saved checkpoint unchanged.
- MUST retry exact `incomplete_scan` start/end if present; otherwise end = current UTC, start = `completed_until` or one task schedule interval before end without cursor. Collect project records via available capability in `[start, end)`; success empty is clean, failed collection incomplete; completed end becomes next start.

### 2. Establish which records are eligible to become signals
- MUST promptly follow `general/procedure/exposure-response` on credible exposure regardless of eligibility and before filing/amending unsafe disclosure; if no safe filing exclude from public filing, retain handoff in authorized private conversation; task outputs only safe disposition (`system/policy/public-surface-privacy`).
- MUST restrict candidates to `ERROR`, `CRITICAL`, exceptions and tracebacks (`sdlc/policy/observability`); adjacent warnings only context. Never file, count or report `WARNING` regardless of recurrence. Group related eligible records into distinct signals by observed messages/context; no codebase diagnosis.
- MUST establish failed operation's owner. External upstream 5xx/rate limit/timeout/reset alone excluded unless records show local handling broke supported contract (e.g. missing required retry/recovery); cite contract. Unknown ownership/local outcome -> exclude as inconclusive; ERROR level/failed delivery alone insufficient (`sdlc/policy/todo-creation-discipline`, `general/policy/human-contract`).
- MUST positively falsify both congestion and computer restart before advancing: correlate timing and surrounding records with restart evidence, pressure/backlog and subsequent recovery. Either explains -> exclude; either cannot be ruled out -> record causal-evidence gap and exclude as inconclusive. Missing evidence never disproves a cause; never file to obtain it.

### 3. Deduplicate each eligible signal
- MUST consult retained project known-issue suppressions by stated scope/reason; suppress triaged match, continue unrelated signals. Update/remove changed triage via owning work contract; unreadable set -> incomplete classification, no permission to file.
- MUST read `instrukt todo list`; slugs name work, absent exact match proves nothing. Select candidates by token overlap with message, implicated module/file, named subsystem/agent; read only selected artifacts via `instrukt todo artifacts read <slug> <name>` before declaring untracked. Never read whole active set; record matching active todo/bug slug instead of duplicate.
- MUST use path already carried by signal: on project main `git log --since=<last occurrence> -- <path>`; change since last firing -> likely repaired regardless of todo, carry to next run, file only on subsequent recurrence. On each active branch `git log <branch> --since=<first occurrence> -- <path>` plus `instrukt docs index --target <slug>` for pending contract on path; match -> in-flight owner, record slug, no sibling.
- NEVER read delivered/closed/removed work; code/history decide repair (`general/principle/grounding`). Failed active-work/history lookup -> retain affected signals outstanding, report failure, resume dedup next run; unavailable history never promotes filing.
- MUST re-evaluate `outstanding_signals` against current logs/work/history; retain only pending retries/next-window checks. Completed window without post-repair recurrence removes signal. New evidence of tracked unresolved failure updates outstanding state; route amendments per `sdlc/policy/todo-creation-discipline`, never duplicate bug.

### 4. File every remaining error signal
- MUST via `general/procedure/bug-reporting` report one mechanism, subject = observed attempted operation, state supported consequence distinguishing outcome from its reporting (`sdlc/policy/todo-creation-discipline`). Only established relationships across operations; temporal/session proximity recorded as correlation, never causal sequence (`general/principle/grounding`). Establish deliberate/operator action before attributing downstream outcome to upstream failure.
- MUST state expected outcome with contradicting current contract located via `instrukt docs index` and how operation breaks it. Preserve unknown operation/outcome explicitly; never infer from signature. No current contract for expectation -> neither file nor checkpoint; transcript retains observation. Reporting defect -> describe discrepancy without asserting underlying failure.
- MUST submit publishable observed error summary and non-disclosing resolvable occurrence reference through todos module as kind `bug`, keeping raw log excerpts with customer/PII/external-ID/host/local-path details out of public filings (`system/policy/public-surface-privacy`); filing grants task no coding authority. Confirm creation from result, record returned slug; failed filing -> retain signal/error/evidence outstanding, continue remaining signals, re-evaluate before retry.

### 5. Prepare the complete replacement checkpoint
- complete scan = successful collection, causal classification, deduplication; every eligible signal filed, excluded, matched to existing/in-flight work or carried only for Step 3 recurrence check. Empty successful collection qualifies.
- MUST on completion set `completed_until` to window end, `incomplete_scan` to `null`, retain only necessary recurrence checks. Collection/lookup/classification/filing failure -> report incomplete, keep prior cursor, record attempted start/end and affected signals with retry evidence; outstanding filing keeps scan incomplete.
- MUST replace whole checkpoint including all fields, explicit nulls and empty array where applicable. Persist only cursor, incomplete window and unresolved retry/recurrence evidence; remove resolved signals, completed dispositions in transcripts (`sdlc/policy/todo-creation-discipline`).
- `completed_until` = exclusive end of last completely processed window, UTC RFC 3339 timestamp | `null`; first run null.
- `incomplete_scan` = fixed retry window object with UTC RFC 3339 `start` and `end` timestamps | `null`; first run null.
- `outstanding_signals` = array of unresolved retry/post-repair recurrence objects; first run empty. Each has `summary` (string, observed operation/failure), `last_seen_at` (UTC RFC 3339 latest evidenced occurrence), `evidence` (string, safe evidence reference and publishable observation, established contract when available), `retry_reason` (string, failed lookup/filing or pending recurrence check).
- NEVER repair scripts, edit code or bypass permissions on tool failure; record failure and close run failed.
