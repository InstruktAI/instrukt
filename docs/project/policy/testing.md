---
description: Instrukt applies the SDLC testing policy with isolated real-binary CLI tests and spec-bound behavior.
---
# Testing — Policy

## Required reads

- [project/instrukt/policy/test-design](test-design.md)

## Rules

### Project scope

This repository applies `sdlc/policy/testing` and adapts the generic Rust
discipline in `sdlc/policy/rust/testing` to instrukt's CLI and repository
boundaries. Which test to write and where it belongs is
`project/instrukt/policy/test-design`.

- Tests that need a store, socket, repository or subprocess stay out of the fast
  commit checks. Shared process state and test fixtures are isolated under
  parallel execution.

- Bind each use case at the smallest real caller surface that shows every promised outcome. At a crate's public surface use its spec-mirrored test file. When the outcome depends on the real command, runner, restart or their assembly, use the CLI crate's `crates/instrukt-cli/tests/integration.rs` target and `crates/instrukt-cli/tests/cases/<feature>.rs`. Only that package's tests can locate the built binary. Use isolated tool locations for every such test. Live configuration, agent entrypoints and settings are never test destinations.
- Logging is isolated through the library's production `INSTRUKT_LOG_DIR`
  variable, set to a per-test directory and shared by subprocesses, hooks,
  background runners and log readers. The logger creates it when writing;
  inspection leaves it absent. Log isolation changes neither `HOME` nor XDG
  bases (`sdlc/policy/testing`).
- A test that starts the real binary replaces nothing inside it. It runs real git
  on its own small repository, because the program calls git for its answers and a
  stand-in would have to behave like git. A test of a decision inside a crate
  starts no git and receives the answer as a value
  (`project/instrukt/policy/test-design`). For GitHub, the only legitimate fake
  is a local HTTP server standing in for GitHub's API at the network line;
  the client remains real (`sdlc/concept/functional-test-boundary`). The GitHub
  API address is configurable (`github.api_url`, global layer) so tests and
  self-hosted GitHub can point it elsewhere.
- Acceptance tests bind feature-spec use cases authored before the build by someone other
  than the builder. Rust bindings use `// spec: <spec_id> <UC-id>`.
  `instrukt specs coverage --check` enforces the binding ratchet. Review establishes whether the test actually proves its claimed scenario.
- `insta` records CLI text output and the output boundaries listed under Exceptions. `proptest`
  exercises invariants such as patch idempotence. The binding ratchet measures scenario coverage separately from source-code coverage.

### Checks and release

Two checks run outside software against its pinned release. Each is kept for
what it proves of instrukt, and no other test does this
(`project/instrukt/policy/test-design`):

| Check | What it proves of instrukt | Contract |
| --- | --- | --- |
| `pinned T3 contract` | The adapter understands what the release answers, and the T3 stand-in that the other tests run against answers the same. T3 also accepts the links `instrukt sync` makes, and `instrukt history` keeps what T3 wrote. | `project/instrukt/spec/feature/runtime/t3-contract`, pinned at `crates/instrukt-runtime-t3/t3.version` |
| `pinned Graphify contract` | `instrukt install` really installs the pin and recognises it, and the shipped adapter gets a graph it can read out of it. | `project/instrukt/spec/feature/blueprint/graph-engine`, pinned at `crates/instrukt-blueprint/graphify.version` |

Each has one CI job, which runs when a change reaches something that check alone
can judge: the pin, the code that meets the real program, and the check with
its support. `scripts/ci-changes.sh` lists those files with the reason for each.
A mistake that the ordinary tests show as well, with their stand-ins, selects
neither job. When a change gives such a check something new of instrukt's to
judge, it adds the files that decide it to that list.

The T3 check reports its provider-dependent exclusions explicitly. CLI-facing
checks use the real binaries; adapter-only checks use existing public interfaces
without implementation visibility changes. The `t3-contract` and
`graphify-contract` features select the two checks; missing prerequisites fail a
selected run. The clippy run of CI compiles both with every change to a crate,
so a change that selects neither job cannot leave them broken. The pre-commit
hook and the default test commands run without a T3 release, a provider or
Graphify.
Each feature use case is realized by exactly one named test checking its
complete situation and outcomes (`sdlc/policy/testing`, rule 8). The binding
allowances in `instrukt-coverage-baseline.json` only shrink. A distinct internal failure belongs at its owner without that ID.


- This repository's pre-commit check runs what the content of the commit
  needs, without services. `.pre-commit-config.yaml` assigns each check the
  pattern of the files it applies to, and a check runs when the commit adds,
  changes, renames or deletes a file its pattern matches: the document
  validation for documents, shellcheck for shell scripts and hook files, the
  lint and the type check for Python scripts, the configuration validation
  for `instrukt.yaml`, the size and suppression ratchet for Rust, Python and
  shell files and its baseline
  (`project/instrukt/policy/size-and-suppression-ratchet`), and fmt, clippy
  and the colocated unit tests for
  everything a crate is built from and everything its unit tests read: its
  sources and manifests, the files compiled into the program, the unit tests'
  snapshots, and the inputs that live outside the crates' folders: the
  workflow flavor under `docs/domain/sdlc/workflow/`, which the
  `instrukt-todos` unit tests run against, and the release-authored source
  assets consumed by `instrukt-core` under
  `project/instrukt/spec/domain/publication` and
  `project/instrukt/spec/domain/configuration`. Shared cross-crate test
  support lives as a workspace-internal dev-only crate under `crates/`, so
  Cargo metadata discovers its dependents directly. The Rust check patterns and
  `scripts/rust-crates.py` reader map include the outside source assets; the CI
  classification includes them as Rust inputs too. No commit runs the functional
  tests. These are project tooling, not quality hooks installed by instrukt in
  adopting repositories.

- A commit's checks take under ten seconds once what the commit changed is
  built. The budget counts running the validators, the linter and the unit
  tests; it does not count the compiler rebuilding changed crates. That
  rebuild is limited to the crates the commit touches and the crates that
  depend on them, and a commit that touches nothing a crate is built from or
  tested against builds nothing.
- A check's tool that is not installed yet is installed when it is first
  needed: by `make hooks`, which installs the tools `.pre-commit-config.yaml`
  pins when it enables the hook, or by the first commit or every-file run
  that needs it. That installation and the tool's first run after it are not
  counted in the ten seconds. No commit is refused because a tool is missing.
- A commit that merges one branch leaves out clippy and the unit tests when
  every file that check applies to is one parent's own version. Both parents
  had the check, and CI runs it on the merge. A resolution or edit that gives
  such a file content neither parent holds runs it, as every other commit does.
- Linux checks the inputs a pull request changes. Each required check
  reports on every pull request except a todo's own, including when its steps
  have no work. The result distinguishes a deliberate skip, reused
  verification and a check that ran. A selected check needs successful
  completion evidence. Linux runs platform-independent checks once and builds
  the selected test binaries once for parallel shards. Every selected partition
  must pass.
- A todo's own pull request, from `<slug>/work` in this repository, runs the
  fast checks: commit checks, clippy, doctests and unit tests of the selected
  packages, coverage, configuration, documents and the dependency audit. The
  test shards, the pinned Graphify and T3 contracts and CodeQL run on the
  integration candidate, once for the commit they protect. The required checks
  that did less or did not run carry names that are not required, so GitHub
  refuses that commit on `main` until a pull request from another branch has
  checked it.
- A push to `main` still produces a `ci` result for that commit. It reuses
  successful pull-request verification only for the same commit, repository,
  integration base and check scope. Without that evidence it runs the checks
  itself. A live stable release run disables pull-request proof reuse and runs
  all Linux checks on the exact judged `main` commit before building and
  publishing both Linux targets; the full hosted macOS suite runs on that same
  tagged commit before building and attaching the macOS target to that release
  (in the same run or an automatic later catch-up run).
- `scripts/ci-changes.sh` selects checks from the union of changed inputs,
  counting both paths of a move and the old path of a deletion. A change to
  the pipeline, its selector or its tool pins runs everything. Unreadable
  changes, unknown paths, unresolved ownership and failed classification
  also run everything. CI discards partial output from a failed classifier.
- Linux selects each changed Rust crate and each crate that reads a changed
  input with their transitive dependents, including test dependents. Checks
  cover clippy across targets, package tests and applicable doctests. Scripts,
  fixtures, shipped configuration and documents read by tests count even
  when the binary omits them. Workspace inputs reach the whole workspace.
- The platform documents compiled into the program are the exception. A change
  that reaches Rust only through them leaves every crate's sources as they
  were. It runs the CLI test files whose outcome depends on those documents,
  which `scripts/ci-packages.sh` lists, beside the document checks, and starts
  no archive or shard. A document that a test or another crate also reads
  selects as any Rust input does. A new test that depends on the content of the
  carried documents is added to that list.
- On Linux, commit checks run over all files for the checks reached, with
  shell, Python, formatting and the size and suppression ratchet selected
  by their inputs. Dependency and pinned contract checks follow their own
  inputs. A change confined to documents or configuration that Rust does
  not read, including root `instrukt.yaml`, runs validation with the built
  CLI, including document, configuration, coverage, entrypoint, compressed
  unit and budget checks, without a test archive or shards.
  For a pull request from a pre-fold todo branch `<slug>/work` with a valid
  todo slug, units and budget evaluate that todo as delivered. All other
  runs evaluate the current contract.
- For each revision the nightly `edge` refresh selects while the macOS target is
  at another build, run the full hosted macOS suite, including clippy and
  doctests, before building that target. A skipped, failed or cancelled suite
  supplies no verification and leaves the macOS target at its last verified
  build. The Linux targets build on the revision's `ci` result alone. The next
  refresh tries macOS again, with selection and eligibility checked afresh
  under `project/instrukt/spec/domain/distribution`; rerun `edge-release` by
  hand when macOS should catch up sooner.
  Pull requests and individual pushes to `main` stay independent of hosted
  macOS capacity.
- CodeQL analyses integration pull requests and pushes to `main` that change
  what its languages read, and all of `main` weekly, through
  `.github/workflows/codeql.yml`, composing
  `InstruktAI/workflows/.github/workflows/codeql.yml@v1`. GitHub's default
  CodeQL setup stays off: while it is on, GitHub refuses that workflow's
  results.
- Local edge self-update builds the exact canonical `main` revision after
  Linux CI succeeds. It runs no workspace tests or doctests. Hosted CI
  owns full macOS verification. Installation still checks the executable
  and assesses the upgraded host (`project/instrukt/policy/deployment-authority`).
- Code is synchronous by default; a crate that needs concurrent network I/O
  keeps it behind its own interface. Clippy runs with `-D warnings`, denying
  `dbg_macro` and `print_stdout` outside the command output writer.


Subfunctions (pending-doc folding, graph status, tick status and eval
fingerprint computation) are exercised by the stakeholder use cases that
reach them; they introduce no separate use cases. Session reuse, availability
selection and direct-main integration are exercised within the dispatch and
integration goals.

### Dev and test build memory budget

- Root `Cargo.toml` keeps `sdlc/policy/rust/core` build-output settings
  (`[profile.dev] debug = "line-tables-only"`, `incremental = false`,
  `[profile.dev.package."*"] debug = 0`) and leaves `[profile.dev.package."*"]`
  at default `opt-level = 0` so heavy non-hot SDK dependencies and future
  connector SDKs avoid LLVM `-O2` compile-time memory spikes. Only the small
  CPU-hot runtime primitives exercised heavily by CLI integration test
  subprocesses (SQLite, compression, cryptography/hashing, serialization,
  Markdown, and regex) carry explicit `[profile.dev.package]` `opt-level = 2`
  overrides.
- `.cargo/config.toml` sets only `[build] jobs = 1`. This targets roughly
  2 GiB peak RSS per worktree during cold dev and test builds. Actual memory
  use varies by crate and host. It omits `rustc-wrapper` and `target-dir` so host
  `sccache` configuration in `~/.cargo/config.toml` or `RUSTC_WRAPPER` merges
  cleanly (`sdlc/policy/rust/core`) without breaking hosts that do not install
  `sccache`.
- Dedicated CI and release workflows restore Cargo's CPU-based parallelism
  with `CARGO_BUILD_JOBS=default`. For an interactive build in a single
  checkout, set the same variable or pass `-j <n>` to override the default.
  `scripts/build-linux-arm64-gnu.sh` forwards `CARGO_BUILD_JOBS` into its
  release build container when set.

### Inherited home and isolated application roots

`scripts/check-rust.sh` runs both library and binary unit tests through
`scripts/with-runtime-homes.py`. Before starting a check, the launcher
clears the child’s repository variables named by
`git rev-parse --local-env-vars`. If it cannot obtain that list, the check
fails before the child starts.

In every workspace test with access to `instrukt-test-support`, use
`TestRepo` for new standalone disposable Git repositories. This applies
to colocated unit tests and integration tests alike. The fixture isolates
Git configuration and supplies a synthetic commit identity.

For CLI harness projects, use `TestEnv::git_repo` so the checkout has the
harness’s Git environment and its T3 runtime project. Tests in
`instrukt-core` use core’s own isolated test Git helpers
(`crate::git::run_test_isolated` in colocated tests and `tests/common::git`
in integration tests) rather than raw `crate::git::run` to keep core
independent of the test-support crate without inheriting host Git
configuration.

For an existing fixture such as a bare remote, company home repository or
linked worktree, use the owning harness’s Git operations or
`instrukt_test_support::repo::git` (or `instrukt-core`’s isolated test Git
helpers inside `instrukt-core`) so disposable fixture operations stay
isolated from host Git configuration.

CI workspace test runners (`scripts/ci-ubuntu-shard.sh`,
`scripts/ci-packages.sh` for `doctest` and `nextest-run`, and
`scripts/ci-macos.sh`) run tests with `GIT_CONFIG_NOSYSTEM=1`,
`GIT_CONFIG_SYSTEM` unset, and `GIT_CONFIG_GLOBAL` pointed at a temporary
signing-hostile, identity-less configuration (`commit.gpgsign=true`,
`tag.gpgsign=true`, `gpg.program=/nonexistent/gpg`, no
`user.name`/`user.email`), removed on exit while keeping `HOME` inherited
unchanged — so any unisolated disposable test repository fails pre-merge on
hosted runners rather than only on signing-enabled hosts.

Checks inherit `HOME`, broad XDG bases and `TMPDIR` unchanged for signing,
SSH and caches. `INSTRUKT_LOG_DIR` selects the isolated app log directory
under `project/instrukt/spec/feature/configuration/logging`. They isolate
Instrukt, T3 and the six native runtime roots named by
`project/instrukt/spec/feature/publication/agent-entrypoints`. The shared check
launcher owns temporary roots and scheduler-command rejection stubs; CLI
fixtures retain their existing recording scheduler stubs and write fence.
Systemd uses an explicit `SYSTEMD_UNIT_PATH`, launchd uses
`INSTRUKT_LAUNCH_AGENTS_DIR`, and file-only cron uses `INSTRUKT_CRONTAB_FILE`.
Native-account cron checks unset the latter only behind a recording stub.
Cursor/Grok/Antigravity default-only outputs are not filesystem-delivery
fixtures against a real home. Existing pure/source evidence covers their
planning/format; relocated Claude/fx file checks do not prove context receipt.

`.pre-commit-config.yaml`'s document validation check runs `instrukt docs
validate --no-todo-lookup` (`project/instrukt/spec/feature/docs/snippet-validation`),
checking pending-slug form, marker structure, workflow roles and all other
structural rules without services.

## Rationale

Git can follow the committing repository’s hook environment even when a
test runs in a temporary directory. Clearing it at the check boundary
protects the checkout on the first run of a new test. Tests using
`TestRepo` retain its isolation when run outside the hook.

The live T3 boundary supplies independent evidence for the adapter and its fake;
a fake agreeing with itself cannot detect upstream drift. Isolating the release
suite keeps ordinary checks independent of release availability and credentials.
One test per use-case situation keeps its acceptance evidence predictable and
reviewable without splitting the required outcomes among several bindings.
Running the document validation hook with `--no-todo-lookup` keeps commit checks
service-free: the isolated Instrukt root holds neither a work database nor
GitHub App configuration, while live todo-slug existence lookup stays on
configured interactive runs and `instrukt sync`.

The real CLI, filesystem and git boundaries are the behavior developers adopt.
Isolating them in temporary homes protects the machine while preserving those
boundaries. The write fence stops what instrukt itself attempts against a real
location, as the file system stands when it attempts it, so a test never fails
because another program changed that location. It is not a sandbox: the
programs instrukt starts and the test's own fixtures stay inside the temporary
home by construction. A path that another process retargets between
instrukt's check and its write, and a hard link inside the temporary home to
a file in a real location, are outside what the fence stops. A refusal reaches
the test through a record the test owns: instrukt appends to it before it does
anything else about the refusal, and removes the record when it cannot append,
so a missing record fails the test as a written one does. Two refusals leave
no trace in the record: one by a process stopped between refusing a write and
recording it, and one whose record can be neither appended to nor removed. In
both the write that was attempted did not land. Independently authored use cases supply the expected outcomes;
owner-level tests exercise internal decisions and interactions. Starting the runner for each variation adds cost while a test of a helper alone can miss a broken handoff.

A missing tool is installed, not asked for: installing it is idempotent, and
a refusal would only make a developer run the command the check could have
run itself.

The integration candidate can reach main unchanged. Running Linux checks
again would answer the same question twice. Reusing verification and selecting packages
by their readers keeps unrelated edits off the test runners. A document
compiled into a test matters as much as the test source.

GitHub's default CodeQL setup analyses every push to `main` regardless of what
changed, repeating a full Rust analysis even for documentation-only merges.
Path-filtered runs through the shared workflow analyse changes that reach an
analysed language while the weekly schedule catches newly published queries
against unchanged code.

Hosted macOS capacity limits publication of the macOS target only. It can be
missing for longer than a night, and a Linux host has nothing to gain from
waiting for it. Checking the whole selected
revision covers changes across intervening pushes even when an earlier
run never started. A macOS-only fault can wait until that check to surface
in CI. A development host can take a green Linux revision before hosted
macOS verification finishes. A host-specific build failure leaves the
active binary in place and surfaces through update standing.

Large SDK crates and workspace targets can each use 1–2 GiB while compiling.
Running one build job per worktree reduces the overlap between those peaks
when several worktrees build at once. Limiting optimization to dependencies
used heavily by CLI tests reduces compilation work while keeping the tests
fast. Dedicated CI runners can use more parallelism because each runner
handles one build at a time.

## Scope

All test authorship and test execution in the instrukt repository. This ruling
does not set the testing policy of repositories that adopt instrukt.

## Enforcement

Pre-commit and CI run the checks above; review checks what they cannot:
isolation, network-boundary fakes and scenario provenance.

## Exceptions

- The test harness's safety self-tests, which prove that the write fence refuses an instrukt write outside the temporary home before it lands (directly or through a symbolic link), bind no use case. They live beside the harness in `crates/instrukt-cli/tests/`. The exception covers only tests of the fence itself; any other harness behaviour is checked through the use cases that run under it.
- In pure colocated unit tests, equality between a whole returned identifier, path or node id and the expected value is a value assertion, not a `TQ-07` string-content assertion. Substring, prefix, suffix or pattern assertions on such values remain `TQ-07` findings, and rendered text and messages stay governed by `TQ-07` and the CLI snapshot rule.
- In CLI-crate integration tests, an `insta` snapshot may record the GitHub state the local GitHub fake holds after a command (issues, comments, project board fields and items), because that state is the outcome a developer sees on GitHub. It never records the requests themselves, never replaces assertions on CLI output, and never snapshots instrukt's internal state.
- In CLI-crate integration tests, an `insta` snapshot may record a file a command writes for a developer to read, such as the evaluation report, because that file is the command's output. The test makes the file deterministic (a controlled clock and fixed inputs), and the snapshot never records instrukt's internal state.
- At the actual runtime delivery boundary, an `insta` snapshot may record the input a conversation delivered to the runtime fake, because that input is what the company's agent reads. The test makes it deterministic (fixed message times and names, the delivery's boundary token replaced by a placeholder). The snapshot never records the requests to a provider, the messages a provider fake holds or instrukt's internal state.
- At the actual Slack posting boundary, an `insta` snapshot may record the messages the Slack fake received in a conversation, because those posts are what a person sees. The test makes them deterministic; the snapshot never records the requests themselves or instrukt's internal state.
