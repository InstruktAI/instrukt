---
description: Diff-triggered live verification checks for instrukt born solely from confirmed real occurrences with auditable evidence, governed by sdlc/policy/live-verification.
---

# Reliability Checklist — Policy

## Required reads

- [project/instrukt/spec/verification-substrate](../spec/verification-substrate.md)

## Rules

Project fill for the `project/<project>/policy/reliability-checklist` extension
point declared by `sdlc/procedure/lifecycle/work/verify`. Semantic diff-trigger
evaluation and Promote -> Automate -> Prune maintenance follow
`sdlc/policy/live-verification`.


<!-- planned-change:reduce-ci-and-integration-cycles -->

| Semantic Diff Trigger | Mandatory Live Check | Originating Real Occurrence |
| --- | --- | --- |
| Diff changes `instrukt.db` writer locking, `Session` lock lifetimes, or GitHub reflection flushing (`crates/instrukt-todos/src/work/`) | Against an isolated temp `INSTRUKT_HOME` with a delayed local loopback GitHub reflection stub holding a runner tick's reflection flush (`instrukt tick`) in flight, invoke a local state write (`instrukt todo create` or `instrukt todo artifacts write` via the built candidate binary) and verify via a concurrent read (`instrukt todo show <slug> --json` or `instrukt todo list`, which takes neither lock per `project/instrukt/spec/feature/work/state-database`) that the local SQLite write commits, returns immediately without touching GitHub or waiting for `reflection.lock`, and becomes visible immediately while the runner tick's reflection request remains stalled | [Issue #106](https://github.com/InstruktAI/instrukt/issues/106) (GitHub reflection held `writer.lock` across remote network I/O and starved concurrent local runner state writes to timeout) |
| Diff modifies `scripts/ci-changes.sh`, or adds or changes a Rust test read (`CARGO_MANIFEST_DIR`, `include_str!`, `include_bytes!`) in `crates/` or `tests/` of a repository file outside `crates/` | Run `scripts/ci-changes.sh --classify` on the repository paths the workspace tests read or compile, and its `pull_request` mode on a real git diff of representative paths, and verify every such path selects `rust=true` while the documentation and configuration paths for which `project/instrukt/policy/testing` runs no Rust check, such as root `instrukt.yaml`, keep `rust=false` | [Issue #191](https://github.com/InstruktAI/instrukt/issues/191) (docs-only PR #163 passed pull_request CI without the workspace tests, which read shipped `docs/domain/sdlc/*.md` and `docs/general/*.md`; main push run `45214982312` then failed) |
| Diff changes read-only SQLite store inspection (`crates/instrukt-core/src/state_db.rs`: `open_readonly`, `Store::read`, `Store::stored_schema`, or `state_db::inspect_file`), including `SQLITE_READONLY_ROLLBACK` mapping, empty-DB handling, or WAL read-only flags | Against isolated temp `INSTRUKT_HOME` slots (`scripts/with-runtime-homes.py`) using the built candidate `./target/debug/instrukt` binary, exercise read-only inspection (`instrukt events status --json` and `instrukt status`) against: (1) an active concurrent writer initializing/committing `state/instrukt.db` under `PRAGMA journal_mode = WAL` — verify inspection succeeds without spurious rollback errors and takes no `writer.lock`; (2) a `SIGKILL`-crashed writer leaving a genuine non-zero hot `instrukt.db-journal` — verify inspection fails promptly (well below `BUSY_TIMEOUT`) with ``the state database at <path> holds the rollback journal of an interrupted write; run `instrukt install` to recover it``, leaving `instrukt.db` and `instrukt.db-journal` bytes untouched and taking no `writer.lock`; and (3) a 0-byte `instrukt.db` — verify inspection succeeds cleanly as empty state without modifying the 0-byte file or creating `writer.lock` | [Issue #449](https://github.com/InstruktAI/instrukt/issues/449) (on PR #447, `test ubuntu (4/8)` runs [46115435280/140888497142](https://github.com/InstruktAI/instrukt/actions/runs/46115435280/job/140888497142) and [46115435280/140891678149](https://github.com/InstruktAI/instrukt/actions/runs/46115435280/job/140891678149) failed twice consecutively in `conversations::an_operator_onboards_a_company_while_the_runner_runs` with `rollback recovery is pending; inspect after the writing operation completes` while `instrukt run` initialized a fresh `state/instrukt.db` under `PRAGMA journal_mode = WAL`; fixed in PR #451) |
| Diff adds or changes a degraded or fallback outcome on an outside-dependency path in company conversations (connector attachment fetch, speech-to-text, or another outside call) where the turn still proceeds with a reduced result instead of failing (`crates/instrukt-company/src/conversations/`, `crates/instrukt-connector*/`) | In an isolated slot with the built candidate `./target/debug/instrukt` running `instrukt run`, drive each degraded branch through the real member surface and verify with `instrukt-ai-logs instrukt` that every affected item produces exactly one record naming company, connector, conversation, message and item with a cause that distinguishes the branches, and that no audio, transcript, raw response body, file URL or credential appears in the log | [Issue #689](https://github.com/InstruktAI/instrukt/issues/689) (a Slack voice message fell back to "could not be transcribed" while the operator log held no record of why; every inability route returned a well-formed fallback, so functional checks passed and only the real log surface showed the gap; fixed by todo `fix-slack-voice-stt-failure-silent-log`) |

<!-- change:reduce-ci-and-integration-cycles -->

| Semantic Diff Trigger | Mandatory Live Check | Originating Real Occurrence |
| --- | --- | --- |
| Diff changes `instrukt.db` writer locking, `Session` lock lifetimes, or GitHub reflection flushing (`crates/instrukt-todos/src/work/`) | Against an isolated temp `INSTRUKT_HOME` with a delayed local loopback GitHub reflection stub holding a runner tick's reflection flush (`instrukt tick`) in flight, invoke a local state write (`instrukt todo create` or `instrukt todo artifacts write` via the built candidate binary) and verify via a concurrent read (`instrukt todo show <slug> --json` or `instrukt todo list`, which takes neither lock per `project/instrukt/spec/feature/work/state-database`) that the local SQLite write commits, returns immediately without touching GitHub or waiting for `reflection.lock`, and becomes visible immediately while the runner tick's reflection request remains stalled | [Issue #106](https://github.com/InstruktAI/instrukt/issues/106) (GitHub reflection held `writer.lock` across remote network I/O and starved concurrent local runner state writes to timeout) |
| Diff modifies `scripts/ci-changes.sh`, or adds or changes a Rust test read (`CARGO_MANIFEST_DIR`, `include_str!`, `include_bytes!`) in `crates/` or `tests/` of a repository file outside `crates/` | Run `scripts/ci-changes.sh --classify` on the repository paths the workspace tests read or compile, and its `pull_request` mode on a real git diff of representative paths, and verify every such path selects `suite=true`, or `embedded_docs=true` when its content reaches tests only through the platform documents the program carries, while the documentation and configuration paths for which `project/instrukt/policy/testing` runs no Rust check, such as root `instrukt.yaml`, select neither | [Issue #191](https://github.com/InstruktAI/instrukt/issues/191) (docs-only PR #163 passed pull_request CI without the workspace tests, which read shipped `docs/domain/sdlc/*.md` and `docs/general/*.md`; main push run `45214982312` then failed) |
| Diff changes read-only SQLite store inspection (`crates/instrukt-core/src/state_db.rs`: `open_readonly`, `Store::read`, `Store::stored_schema`, or `state_db::inspect_file`), including `SQLITE_READONLY_ROLLBACK` mapping, empty-DB handling, or WAL read-only flags | Against isolated temp `INSTRUKT_HOME` slots (`scripts/with-runtime-homes.py`) using the built candidate `./target/debug/instrukt` binary, exercise read-only inspection (`instrukt events status --json` and `instrukt status`) against: (1) an active concurrent writer initializing/committing `state/instrukt.db` under `PRAGMA journal_mode = WAL` — verify inspection succeeds without spurious rollback errors and takes no `writer.lock`; (2) a `SIGKILL`-crashed writer leaving a genuine non-zero hot `instrukt.db-journal` — verify inspection fails promptly (well below `BUSY_TIMEOUT`) with ``the state database at <path> holds the rollback journal of an interrupted write; run `instrukt install` to recover it``, leaving `instrukt.db` and `instrukt.db-journal` bytes untouched and taking no `writer.lock`; and (3) a 0-byte `instrukt.db` — verify inspection succeeds cleanly as empty state without modifying the 0-byte file or creating `writer.lock` | [Issue #449](https://github.com/InstruktAI/instrukt/issues/449) (on PR #447, `test ubuntu (4/8)` runs [46115435280/140888497142](https://github.com/InstruktAI/instrukt/actions/runs/46115435280/job/140888497142) and [46115435280/140891678149](https://github.com/InstruktAI/instrukt/actions/runs/46115435280/job/140891678149) failed twice consecutively in `conversations::an_operator_onboards_a_company_while_the_runner_runs` with `rollback recovery is pending; inspect after the writing operation completes` while `instrukt run` initialized a fresh `state/instrukt.db` under `PRAGMA journal_mode = WAL`; fixed in PR #451) |
| Diff adds or changes a degraded or fallback outcome on an outside-dependency path in company conversations (connector attachment fetch, speech-to-text, or another outside call) where the turn still proceeds with a reduced result instead of failing (`crates/instrukt-company/src/conversations/`, `crates/instrukt-connector*/`) | In an isolated slot with the built candidate `./target/debug/instrukt` running `instrukt run`, drive each degraded branch through the real member surface and verify with `instrukt-ai-logs instrukt` that every affected item produces exactly one record naming company, connector, conversation, message and item with a cause that distinguishes the branches, and that no audio, transcript, raw response body, file URL or credential appears in the log | [Issue #689](https://github.com/InstruktAI/instrukt/issues/689) (a Slack voice message fell back to "could not be transcribed" while the operator log held no record of why; every inability route returned a well-formed fallback, so functional checks passed and only the real log surface showed the gap; fixed by todo `fix-slack-voice-stt-failure-silent-log`) |

<!-- /planned-change:reduce-ci-and-integration-cycles -->


## Rationale

Each entry captures a failure mode that escaped static review and unit tests in
real use and pins it to an auditable source occurrence so live verification
concentrates on proven regression surfaces.

## Scope

All Tier 1 and Tier 2 candidate verifications in the `instrukt` repository.

## Enforcement

`verifier` evaluates this checklist against the candidate diff during
`sdlc/procedure/lifecycle/work/verify`. `todo-owner` and `build-reviewer`
verify that every entry cites an inspectable real occurrence and obeys
`sdlc/policy/live-verification`.

## Exceptions

- Tier 0 changes skip live execution.

## See Also

- [project/instrukt/spec/verification-substrate](../spec/verification-substrate.md)
- [project/instrukt/spec/feature/work/state-database](../spec/feature/work/state-database.md)
- [sdlc/policy/live-verification](../../domain/sdlc/policy/live-verification.md)
