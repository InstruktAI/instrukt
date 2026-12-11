---
description: Instrukt applies the SDLC testing policy with isolated real-binary CLI tests and spec-bound behavior.
---
# Testing — Policy

## Rules

### Project scope

This repository applies `sdlc/policy/testing` and adapts the generic Rust
discipline in `sdlc/policy/rust/testing` to instrukt's CLI and repository
boundaries.

- Put fast value decisions and deterministic in-memory interactions in the owning Rust module. Use `crates/<owner>/tests/` for focused integration through a crate's public interface, including tests needing an isolated store, loopback service or subprocess. Keep these out of the fast commit checks. Shared process state and test fixtures must be isolated under parallel execution.
- Bind each use case at the smallest real caller surface that shows every promised outcome. At a crate's public surface use its spec-mirrored test file. When the outcome depends on the real command, runner, restart or their assembly, use the CLI crate's `crates/instrukt-cli/tests/integration.rs` target and `crates/instrukt-cli/tests/cases/<feature>.rs`. Only that package's tests can locate the built binary. Use isolated tool locations for every such test. Live configuration, agent entrypoints and settings are never test destinations.
- Logging is isolated through the library's production `INSTRUKT_LOG_DIR`
  variable, set to a per-test directory and shared by subprocesses, hooks,
  background runners and log readers. The logger creates it when writing;
  inspection leaves it absent. Log isolation changes neither `HOME` nor XDG
  bases (`sdlc/policy/testing`).
- Real-binary tests use no in-process mocks. For GitHub, the only legitimate fake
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

The T3 release-contract suite is a bounded external-system check under
`project/instrukt/spec/feature/runtime/t3-contract` (pinned at
`crates/instrukt-runtime-t3/t3.version`). Its dedicated CI jobs run
the real headless release and verify the existing T3 fake on the exercised
surfaces, with provider-dependent exclusions reported explicitly. CLI-facing
checks use the real binaries; adapter-only checks use existing public interfaces
without implementation visibility changes. The `t3-contract` feature selects
this suite; missing prerequisites fail a selected run. The pre-commit hook and the
default test commands run without a T3 release or provider.
Each feature use case is realized by exactly one named test checking its
complete situation and outcomes (`sdlc/policy/testing`, rule 8). The binding
allowances in `instrukt-coverage-baseline.json` only shrink. A distinct internal failure belongs at its owner without that ID.


<!-- planned-change:test-harness-hygiene -->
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
  shared test support under `tests/support/`, which is compiled into unit
  tests, and the workflow flavor under `docs/domain/sdlc/workflow/`, which the
  `instrukt-todos` unit tests run against, and the release-authored source
  assets consumed by `instrukt-core` under
  `project/instrukt/spec/domain/publication` and
  `project/instrukt/spec/domain/configuration`. The Rust check patterns and
  `scripts/rust-crates.py` reader map include those source assets; the CI
  classification includes them as Rust inputs too. No commit runs the functional
  tests. These are project tooling, not quality hooks installed by instrukt in
  adopting repositories.
<!-- change:test-harness-hygiene -->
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
<!-- /planned-change:test-harness-hygiene -->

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
- GitHub CI runs every check in `.pre-commit-config.yaml` over every file
  without running colocated unit tests more than once per selected platform
  or repeating OS-independent checks across platforms:
  - On every pull request, Linux runs the OS-independent checks once,
    doctests and the full workspace test suite (built once and sharded across
    parallel runners). `main` requires these pull-request checks: a failing
    Linux test blocks a pull request, not a commit. No macOS job runs on a
    pull request or on a `main` push.
  - After a `main` commit's Linux checks pass, and on every tagged release,
    macOS runs workspace clippy across all targets, the full workspace test
    suite and doctests. For `main` the `edge` refresh starts it
    (`project/instrukt/spec/domain/distribution`), on that commit, only while
    the commit is still the head of `main`: a commit that a newer push has
    superseded runs no macOS job, and its newer successor carries the
    suite; a commit superseded while its suite runs still refreshes `edge`
    when it passes. No schedule runs it. A failure that shows only on macOS is
    detected by that job: a red run on a `main` commit ends that commit's
    `edge` refresh before any build and is a failed `edge-release` run, and
    a red run on a tagged revision blocks that release's publication.
    Neither blocks a pull request. A run that was cancelled before its job
    ran, for want of a hosted runner, says nothing about the commit: the
    failed `edge-release` run is run again.
  - A pull request runs, of the Linux checks above, only those its changed
    files reach, as `scripts/ci-changes.sh` classifies them; a `main` push or
    tagged release runs all of them. A shipped document or configuration file a
    workspace test reads is a Rust input, and a change to it runs the Rust
    checks alongside the document checks. A change confined to documents and
    configuration that no Rust check or test reads, root `instrukt.yaml`
    among them, reaches no Rust input:
    Linux builds the CLI binary and runs the document, configuration,
    use-case coverage, instruction-file, compressed-unit (`instrukt docs units`),
    and runtime entrypoint budget (`instrukt docs budget`) checks with it,
    without the workspace test suite, doctests, the dependency audit,
    the pinned contracts, or the commit checks whose inputs did not change.
    On a `pull_request` run whose head branch is a pre-fold todo work branch
    (`<slug>/work`, where `<slug>` matches the todo-slug grammar), CI passes
    `--target <slug>` to both `instrukt docs units` and `instrukt docs budget`
    so pending documentation owned by that todo is evaluated as delivered;
    `main` pushes, tagged releases, `integrate` candidates, and non-todo
    branches always run both checks against the current contract.
    Among the commit checks, fmt, clippy and the unit tests run when a Rust
    input changes, shellcheck when a script or a hook file changes, the
    size and suppression ratchet when a Rust, Python or shell file, a hook
    file or the ratchet baseline changes, and the Python lint and type check
    when a Python file or their configuration changes. A change the ratchet
    reads starts the Linux build job, which runs it. A contract check runs when a crate on its path, the workspace
    manifest or lock, or a pinned tool changes. A moved file counts as both
    the path it left and the path it reached. A path no rule names, a change
    whose files cannot be read, a classification that does not succeed, and
    a change to the pipeline, `scripts/ci-changes.sh`, or `scripts/test-tools.env`
    run every check. Every check `main` requires reports on every pull request,
    skipping its steps rather than itself. CI runs for a branch only through
    its pull request.
- A version tag produces `stable` release binaries for macOS arm64 and Linux
  x86_64/arm64, and a green `main` commit, one whose Linux checks have passed
  and on which the macOS suite then passed, refreshes the `edge` release
  binaries for the same targets (`project/instrukt/spec/domain/distribution`).
  No release binary is built from a revision that did not pass those checks.
- Code is synchronous by default; a crate that needs concurrent network I/O
  keeps it behind its own interface. Clippy runs with `-D warnings`, denying
  `dbg_macro` and `print_stdout` outside the command output writer.


Subfunctions (pending-doc folding, graph status, tick status and eval
fingerprint computation) are exercised by the stakeholder use cases that
reach them; they introduce no separate use cases. Session reuse, availability
selection and direct-main integration are exercised within the dispatch and
integration goals.

### Inherited home and isolated application roots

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

Running OS-independent checks once on Linux and compiling the Linux test
archive once for parallel shards keeps pull-request feedback fast. Linux is
the platform no author runs locally, so pull requests are gated there. The
commit checks run the colocated unit tests on the author's own computer,
which is macOS, so a macOS job on every pull request mostly repeats them and
makes landing depend on a hosted macOS runner being available. Running the
full macOS suite once for each head of `main` that passed the Linux checks,
inside its `edge` refresh, and on every tagged release keeps cross-platform
verification: a failure that shows only on macOS is found at the commit that
carries it, before that commit becomes the `edge` build, and never reaches a
release. Starting it only while the commit is the head of `main` spends hosted
macOS time once for a burst of merges rather than once for each, and building
a commit that passed it even after newer pushes keeps `edge` moving through a
sustained burst and from stalling until a nightly run.
Running, of those checks, only the ones a pull request's files reach spares a
change to documents no test reads the workspace test suite and every
check its files do not reach. A document a test reads is that test's input:
sparing its change the suite would let a pull request pass that then turns
`main` red. An unnamed, unreadable or unclassified change runs everything, so a
gap in the classification costs time, never a missed check.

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
