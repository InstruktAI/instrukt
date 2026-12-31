---
description: Distribution owns tagged release publication and its assets, with binary installation and the cockpit skill outside the binary.
---
# Distribution — Spec

## What it is

The distribution context owns how instrukt gets onto a computer and into the
agents that use it: release publication across the `stable` (immutable SemVer)
and `edge` (rolling green-`main`) channels, the installer that puts the binary
on a computer and updates it, the cockpit skill that installs with one
sentence into every agent CLI on the computer and is the one way in, and the
hosting scripts that set up a company's guest and check the guests of a host
box. Nothing in it is part of the `instrukt` binary or one of its modules. It
adds no daemon, no plugin, no hook and no agent configuration beyond the skill
the `skills` command installs.

## Ubiquitous language

**Channel**
: One of two published streams. `stable` is the default and carries immutable
  SemVer releases. The rolling prerelease at tag `edge` refreshes nightly and
  whenever an operator dispatches its refresh by hand on `main`.
  A host build under `project/instrukt/spec/domain/runner` adds no channel
  or published asset.

**Green `main` commit**
: A commit whose latest Linux verification has succeeded under
  `project/instrukt/policy/testing`. A required check without evidence leaves
  the commit unverified.

**Release**
: The published GitHub release of one channel: an immutable `stable` release
  at tag `v<version>`, or the rolling `edge` prerelease at tag `edge`. Each
  carries per-target archives, `SHA256SUMS` and `install.sh`.

<!-- planned-change:numbered-release-per-platform -->
**Build**
: One revision's archive for a target. A `stable` release holds one
  revision's build of every supported target. The rolling `edge` release holds,
  for each target, its current build and the build before it, and its targets
  can stand at different revisions.
<!-- change:numbered-release-per-platform -->
**Build**
: One revision's archive for a target. A `stable` release holds one
  revision's builds: its Linux builds publish as soon as Linux checks pass on
  that commit, and its macOS build joins that same release once macOS checks
  pass on that same commit. The rolling `edge` release holds, for each target,
  its current build and the build before it, and its targets can stand at
  different revisions.
<!-- /planned-change:numbered-release-per-platform -->

**Edge build identity**
: `<version>+edge.<sha12>`: the workspace version and the first 12 lowercase
  hexadecimal characters of the green `main` commit. An `edge` build's archives
  are named `instrukt-v<version>-edge.<sha12>-<target>.tar.gz`, so the
  `SHA256SUMS` lines naming them carry the identity, and its binary reports
  `instrukt <version>+edge.<sha12>`.

**Target**
: A platform a release is built for, named by its Rust target triple.

**Release installer**
: `install.sh`: downloads, verifies and installs one `stable` release or the
  current `edge` build into the install directory.

**Install directory**
: Where the installer writes `instrukt`: `$INSTRUKT_INSTALL_DIR`, else
  `$XDG_BIN_HOME`, else `~/.local/bin`.

**Cockpit**
: The instrukt skill, `skills/instrukt/SKILL.md`, versioned with the
  release: it reads `instrukt status`, then sets up or changes instrukt
  through an interview the agent guides.

**Skill install**
: `npx skills add InstruktAI/instrukt@v<version> --skill instrukt -g -y`:
  the `skills` command (`skills.sh`) installing the cockpit of one release
  into every agent CLI on the computer.

**Hosting scripts**
: The scripts and profiles in `hosting/`, run from a checkout on a host box:
  they set up one company's guest, prove its isolation and check the guests
  the fleet manifest lists.

**Fleet manifest**
: The operator's own list of the company guests they host, in the shape
  `hosting/fleet.schema.json` gives it.

## Ownership boundary

- **Owns:** the `stable` and `edge` release workflows, the build and packaging
  workflow they share, and their published assets; the order and retention of
  `edge` refreshes; the installer's channel and version selection, platform
  selection, verification, install directory and upgrade; the cockpit skill;
  the hosting scripts, the guest profiles and the fleet manifest's shape.
- **Does not own:** any command of the binary or what it embeds at compile
  time, including `instrukt --version` (the CLI composition root),
  `instrukt status` (publication) and `instrukt -h`; the configuration the
  cockpit writes and per-machine channel configuration (configuration); the
  checks that make a commit green and when they run (`ci` and `macos`, under
  `project/instrukt/policy/testing`); scheduled self-update and the wake-up
  registration `instrukt install` (runner); adoption (repository); the global
  agent files sync renders (publication); where each agent CLI reads skills and
  when it loads them (the agent CLIs and the `skills` command).
- **Published contracts:**
  - the `stable` release's assets `instrukt-v<version>-<target>.tar.gz`,
    `SHA256SUMS` and `install.sh`;
  - the `edge` release's assets: its builds' archives named by their edge build
    identity, `SHA256SUMS` and `install.sh`;
  - the `SHA256SUMS` format;
  - `install.sh` with `--channel <stable|edge>` or `INSTRUKT_CHANNEL`
    (`stable` when neither is given, the flag winning over the variable),
    `--version <tag>` or `INSTRUKT_VERSION` (a `stable` release), and
    `INSTRUKT_INSTALL_DIR`; any other channel, and channel `edge` together with
    a version, is refused before anything is downloaded;
  - the skill name `instrukt` at `skills/instrukt/SKILL.md`; the skill install
    command.
- **Allowed dependencies:** the binary's `instrukt --version` output, which the
  installer compares with the identity the release names, the verified release
  binary's narrow macOS self-installation bootstrap (`install-self`) that
  applies the stable code-identity contract before atomic replacement,
  publication's `instrukt status` report and the CLI's `-h`, the configuration,
  repository
  and runner commands the cockpit runs, GitHub Actions scheduling, manual
  dispatch and workflow results (`ci` and `macos`), GitHub Releases, the
  Agent Skills format and the `skills` command.
<!-- planned-change:numbered-release-per-platform -->
- **Implementation roots:** `.github/workflows/build-release.yml`,
  `.github/workflows/release.yml`, `.github/workflows/edge-release.yml`,
  `scripts/release-linux-arm64-baseline.env`,
  `scripts/build-linux-arm64-gnu.sh`,
  `scripts/verify-linux-arm64-gnu-archive.sh`,
  `scripts/check-release-version.sh`, `scripts/plan-release.sh`,
  `scripts/route-release.sh`, `scripts/prepare-release-candidate.sh`,
  `scripts/release-commit.sh`, `scripts/release-handoff.py`,
  `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/prepare-edge-release.sh`,
  `scripts/publish-edge-release.sh`, `scripts/edge-release-state.sh`,
  `scripts/checkout-edge-commit.sh`, `scripts/release-targets.sh`,
  `scripts/workspace-version.sh`,
  `scripts/install.sh`, `skills/instrukt/`, `hosting/`.
<!-- change:numbered-release-per-platform -->
- **Implementation roots:** `.github/workflows/build-release.yml`,
  `.github/workflows/release.yml`, `.github/workflows/release-linux.yml`,
  `.github/workflows/release-macos.yml`, `.github/workflows/edge-release.yml`,
  `scripts/release-linux-arm64-baseline.env`,
  `scripts/build-linux-arm64-gnu.sh`,
  `scripts/verify-linux-arm64-gnu-archive.sh`,
  `scripts/plan-release.sh`, `scripts/release-handoff.py`,
  `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/prepare-edge-release.sh`,
  `scripts/publish-edge-release.sh`, `scripts/edge-release-state.sh`,
  `scripts/checkout-edge-commit.sh`, `scripts/release-targets.sh`,
  `scripts/workspace-version.sh`,
  `scripts/install.sh`, `skills/instrukt/`, `hosting/`.
<!-- /planned-change:numbered-release-per-platform -->

## Canonical fields

### Aggregates

#### Release

- **Root entity:** the release tag: `v<version>` for a `stable` release, `edge`
  for the `edge` release.
- **Contains:** the archive of each build it holds, with `instrukt` and
  `README.md` in one folder named for the archive; `SHA256SUMS`; `install.sh`.
- **Invariants:**
<!-- planned-change:numbered-release-per-platform -->
  - Every build comes from a revision on which every check
    `project/instrukt/policy/testing` runs for its target passed, through the
    shared build workflow. For a `stable` release those are the full Linux
    (without pull-request proof reuse) and macOS checks run on the exact `main`
    commit being released, whose `Cargo.toml`, `Cargo.lock`, and
    `skills/instrukt/SKILL.md` already carry that version (version steps reach
    `main` through the standing integrator before publication, with no detached
    release tag and no `main` ruleset bypass). For `edge` a Linux target needs
    a green `main` commit, and the macOS target needs the full hosted macOS
    suite on that commit as well. Only the publication step after a build
    writes the release tag and GitHub release.
  - A `stable` release is all or nothing: while a check of any supported target
    has not passed or its archive is missing, nothing is published.
  - An `edge` target moves on its own evidence. While its checks or build have
    not passed, it stays at its last published build, and the other targets
    move without it.
  - `SHA256SUMS` has exactly one line for each supported target, naming the
    archive of its current build. Until every supported target has a verified
    build, no `edge` release is published.
  - A `stable` release is decided on `main` through `InstruktAI/workflows`'s
    `judged-release` workflow (automatically or via an explicit paired version
    and summary; dry runs publish nothing). Workspace and cockpit skill
    versions must agree on the judged commit, and `<version>` equals the
    workspace version and the cockpit skill's `metadata.version` at the tagged
    release commit. Workspace versions on `main` never move backwards: when an
    unpublished automatic (`judged`) version on `main` is overtaken by later
    commits before publication, the workflow re-judges `baseline..HEAD` fresh
    and uses `main`'s unpublished version as a monotonic floor if the fresh
    judgment is lower, whereas an overtaken explicit (`stated`) request is
    preserved and promoted on `HEAD` and an explicit request below `main`'s
    unpublished version is refused. It becomes visible with its judged release
    notes (attaching `release-notes.md` when truncated for GitHub's release
    body limit), and becomes GitHub's latest release, only with all its assets,
    and is never changed once published.
<!-- change:numbered-release-per-platform -->
  - Every build comes from a revision on which every check
    `project/instrukt/policy/testing` runs for its target passed, through the
    shared build workflow. For a `stable` release, the full Linux checks
    (without pull-request proof reuse) gate building and publishing both Linux
    targets on the exact judged `main` commit, and the full hosted macOS suite
    on that same tagged `main` commit gates building and attaching the macOS
    target. The pipeline never writes `main` and never waits on the standing
    integrator: the decided version is compiled into each release binary via
    the validated CI release build input (`project/instrukt/policy/deployment-authority`),
    and the release tag `v<version>` points directly to the exact judged `main`
    commit. For `edge` a Linux target needs a green `main` commit, and the
    macOS target needs the full hosted macOS suite on that commit as well; the
    `edge` numeric core is the greater of the workspace seed version and the
    highest `v<version>` release tag reachable from the selected commit. Only
    the publication step after a build writes the release tag and GitHub
    release.
  - A `stable` release publishes its Linux builds as soon as the Linux checks
    and both Linux builds pass on the judged commit, without waiting for macOS.
    Once the full hosted macOS suite and macOS build pass on that same tagged
    commit (in the same run or an automatic subsequent catch-up run), the macOS
    archive joins that release through an append-only update that preserves
    every already-published Linux archive and digest unchanged. A published
    target build is never replaced under the same version; if a run fails after
    uploading a target archive and before updating `SHA256SUMS`, recovery
    completes `SHA256SUMS` from the already-uploaded archive without replacing
    it.
  - An `edge` target moves on its own evidence. While its checks or build have
    not passed, it stays at its last published build, and the other targets
    move without it.
  - On `stable`, `SHA256SUMS` has exactly one line per published target of that
    release (both Linux targets at initial publication, plus `aarch64-apple-darwin`
    once macOS joins, updated through `SHA256SUMS.next` so an interrupted
    replacement loses no published target's line). On `edge`, `SHA256SUMS` has
    exactly one line for each supported target, naming the archive of its
    current build; until every supported target has a verified build, no `edge`
    release is published.
  - A `stable` release is decided on `main` through `InstruktAI/workflows`'s
    `judged-release` workflow (automatically or via an explicit paired version
    and summary; dry runs publish nothing, using the workspace version in
    `Cargo.toml` only as the initial seed before the first stable release).
    Linux publication serializes independently of macOS catch-up so a queued or
    failing macOS run never blocks a later Linux release. A `stable` release
    becomes visible with its judged release notes (attaching `release-notes.md`
    when truncated for GitHub's release body limit) and becomes GitHub's latest
    release as soon as its verified Linux asset set is ready; joining macOS
    never changes release notes, `latest`, the tag, or published Linux builds.
    A run in which any check, build, or publication failed or never got a runner
    ends as a failed run even when Linux published.
  - **Nightly `stable` macOS catch-up cost** (`sdlc/policy/outside-call-cost`).
    When nothing is pending (idle), `plan-macos` makes `P = floor(N / 100) + 1`
    GitHub Releases list requests (`per_page=100`, 1 request while `< 100`
    releases exist; a full 100-item page triggers one terminating page read), 1
    `git ls-remote`, and 1 `git fetch` of `origin/main`, with 0 `SHA256SUMS`
    downloads and 0 macOS suite or build runs. Per pending release, the run
    executes 1 hosted macOS suite, 1 macOS release build, and 1 append-only
    join (`P` list requests, 1 `SHA256SUMS` download, 1 archive upload, 2
    checksum uploads, and 1 `SHA256SUMS.next` deletion), plus 1 planning
    `SHA256SUMS` download only when `macos_updated_at > sums_updated_at`.
    Growth is bounded per run by `RELEASE_MAX_MACOS_PER_RUN` (default `5`,
    newest-first, `max-parallel: 2`) with no age cutoff, so any published
    `stable` release still lacking macOS joins automatically once its macOS
    checks later pass; if an immutable release commit keeps failing macOS
    checks, it continues to occupy one of those per-run slots each night
    (keeping the run red) until macOS passes or an operator intervenes.
<!-- /planned-change:numbered-release-per-platform -->
  - The `edge` prerelease never becomes GitHub's latest release. A refresh,
    nightly or dispatched on `main`, selects at most one candidate; a
    dispatch from any other ref starts no refresh. Starting at the observed
    canonical `main` tip, it takes the newest first-parent commit whose
    latest `ci` push run for this repository's `main` completed successfully. A newer
    failed, unfinished or unchecked tip cannot hide an eligible predecessor.
    Missing evidence never counts as success. An unreadable selection fails
    closed. There is no work behind the tag or for an already current build.
  - Refreshes run serially. `SHA256SUMS` names each target's current build, and
    a refresh works only on the targets that are not at the selected revision
    yet. A macOS target left behind catches up in a later refresh, also when
    the tag and the Linux targets are already at the selected revision.
  - Linux builds and publishes as soon as a revision is selected, on the `ci`
    result the selection has just read. The full hosted macOS suite under
    `project/instrukt/policy/testing` runs beside it on the same revision,
    including revisions that change only tests or documentation.
  - After the suite passes and the Linux publication has ended, the refresh
    confirms the latest Linux result, `main` ancestry and tag order, builds the
    macOS target and publishes it. Checks, workspace version, archives and
    publication refer to the selected commit even if `main` advances. A failed
    check ends that platform's part of the refresh without trying another
    revision in that run.
  - A refresh in which any check, build or publication failed, or never got a
    runner, ends as a failed run, also when other targets were published.
  - **Nightly selection cost** (`sdlc/policy/outside-call-cost`). Between
    scheduled runs, pushes add zero selection calls. Each preparation
    observes main and the edge tag once. If main is already published for every
    target, verifying the tag against the manifest costs one release listing
    read per page of 100 releases, one asset listing and one manifest download,
    with zero Actions reads or builds. A matching tag alone cannot skip
    recovery.
  - Otherwise charge one Actions request per page of up to 100 main push
    runs inspected, one exact latest-run check for the selected SHA and
    one more after macOS succeeds. No job-list reads. A one-page successful
    selection costs three Actions requests. An unchanged ineligible range
    still costs its pages each night. Confirmation repeats the two Git
    observations and checks the manifest again on tag equality. Reads
    grow with pages inspected, never once per commit, target or host.
    At most one suite, one build of the Linux targets and one build of the
    macOS target run per nightly selection. While macOS stays behind, each
    refresh runs its suite again. Incomplete or over-budget evidence stops
    selection.
  - The `edge` tag marks the newest revision any target was published from; it
    does not say where a particular target stands. It only moves forward along
    `main`: a revision behind the tagged commit publishes nothing, and at the
    tagged commit itself only the targets `SHA256SUMS` names at another build
    move. The tag moves by a compare-and-swap from the commit the refresh read;
    a refused swap ends the publication before any asset a reader uses has
    changed.
  - A publication uploads the archives of the targets it moves, moves the tag,
    replaces `install.sh`, then replaces `SHA256SUMS`, which makes the new
    builds current. The line and the archives of a target it does not move stay
    as they were published. `install.sh` comes from the newest published
    revision, so it installs every archive `SHA256SUMS` names, including those
    of older revisions.
  - During the replacement `SHA256SUMS` is briefly absent and an install
    refuses. A copy, `SHA256SUMS.next`, is on the release for that time, so a
    publication that stopped there loses no target's line and the next one
    completes it from the copy.
  - Once `SHA256SUMS` names the new builds, the archives of each moved target
    other than its new one and the one it replaced are removed. A publication
    that finds every target it may move already at its build changes nothing,
    so a rebuilt archive never replaces a published one.
- **Identifier:** the release tag.
<!-- planned-change:numbered-release-per-platform -->
- **Lifecycle:** a scheduled or dispatched `stable` release run on `main`
  decides whether a release is warranted; when `main` already carries the
  decided version (first release, promoted version commit, or a lower
  re-judgment floored at `main`'s unpublished version) it verifies, builds,
  tags that `main` commit, and publishes one immutable `stable` release; when
  the version steps forward it prepares a single version-only commit on
  `origin/release/stable` for standing integrator promotion to `main` so the
  resulting `main` push completes verification and publication on that exact
  `main` commit; and if publication was interrupted after pushing the tag with
  a complete draft release on an ancestor of `HEAD`, a subsequent run completes
  that draft at the tagged commit without moving the tag. The first complete
  `edge` build, nightly or dispatched, creates `edge` and subsequent eligible
  builds refresh it in place.
<!-- change:numbered-release-per-platform -->
- **Lifecycle:** a scheduled or dispatched `stable` release run on `main` first
  completes any interrupted tagged draft whose complete Linux asset set is
  ready on `origin/main` ancestry without moving its tag; otherwise it invokes
  `judged-release` once, and on an affirmative live decision runs full Linux
  checks, builds both Linux targets with the decided version compiled in, tags
  that exact `main` commit, and publishes the release as `latest`. Independently
  of whether a new Linux release published in the same run, the workflow then
  discovers published `stable` releases on `origin/main` ancestry that still
  lack a verified `aarch64-apple-darwin` build and runs the full hosted macOS
  suite, macOS release build, and append-only join for each pending tag without
  manual intervention. The first complete `edge` build, nightly or dispatched,
  creates `edge` and subsequent eligible builds refresh it in place.
<!-- /planned-change:numbered-release-per-platform -->

The release binary carries publication's company-base source and
release-carried platform documentation (`docs/system/`, every ordinary
`docs/domain/<x>/` except `company-base`, and their matching compressed unit
trees) as compiled build data (`project/instrukt/spec/domain/publication`),
together with configuration's prepared new-home overview source
(`project/instrukt/spec/domain/configuration`). Building a release takes those
sources from the same committed checkout as the binary; installing its archive
and converging with `instrukt install` requires no accompanying documentation
checkout, asset download or separate clone. Distribution packages that binary
through the ordinary release and checksum path. Each source owner retains its
inventory and consumer interface.

#### Installed binary from a release

This aggregate describes the release installer's writes. Automatic
replacement belongs to `project/instrukt/spec/domain/runner`.

- **Root entity:** `instrukt` in the install directory.
- **Contains:** the binary of one build for the computer's target.
- **Invariants:** written only after its archive matched `SHA256SUMS` and the
  unpacked binary reported the identity the release names (its version for
  `stable`, its edge build identity for `edge`), and on macOS after signing
  and strict signature verification under the machine-local signing authority
  (`project/instrukt/spec/feature/distribution/release-installer`); replaced by
  rename, never in place; left as it is when it already reports that identity
  (and on macOS already carries that stable signing identity). The verification
  steps and what the installer writes are
  `project/instrukt/spec/feature/distribution/release-installer`'s.
- **Identifier:** the install directory.
- **Lifecycle:** written by the installer; replaced by a later run; removed by
  the developer.

### Domain events emitted

None.

### Domain events consumed

None.

## Event subjects and origins

This context emits no events.

## Use cases

- **release-installer** — `project/instrukt/spec/feature/distribution/release-installer` — publish release assets; install, upgrade or pin the instrukt binary with one verified command.
- **agent-skill** — `project/instrukt/spec/feature/distribution/agent-skill` — install instrukt into every agent CLI with one sentence, and set it up or change it through the cockpit.
- **company-guests** — `project/instrukt/spec/feature/distribution/company-guests` — set up a company's isolated guest, prove its isolation, and learn when a hosted guest stops working.
- **company-guest-applications** — `project/instrukt/spec/feature/distribution/company-guest-applications` — deploy, validate, supervise under a dedicated unprivileged user, upgrade, roll back, rotate and recover encrypted credentials for, monitor, and retire a versioned external application inside an isolated company guest.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — the install flow
  and the external surfaces it uses.

## Context map position

- **CLI binary (`instrukt-cli`) → distribution — Published language:**
  `instrukt --version`, reporting the binary's version or, on an `edge` build,
  its edge build identity, which the installer compares with the identity the
  release names.
- **publication → distribution — Published language:** `instrukt status`
  (and the CLI's `-h`) is the state the cockpit reads.
- **configuration, repository, runner → distribution — Published language:**
  `instrukt config`, `instrukt init` and `instrukt install` are the commands
  the cockpit runs; it writes no instrukt file itself. The hosting scripts mark
  a guest through `instrukt config`, and the fleet check records its alerts
  through `instrukt events alert`
  (`project/instrukt/spec/feature/runner/anomaly-notification`) and reads a
  guest's backup standing from `instrukt status`.
- **Agent Skills and `skills` → distribution — Conformist:** the cockpit
  follows the Agent Skills format, and is installed by the `skills` command
  as published.
- **GitHub Releases → distribution — Conformist:** both channels' releases and
  the installer use GitHub's release asset URLs, prerelease status and latest
  release as they are.
- **GitHub Actions → distribution — Conformist:** schedules and manual
  dispatches on `main` start both the `stable` release workflow (composing
  `InstruktAI/workflows`'s `judged-release` workflow) and the `edge` refresh.
  Actions supplies the `ci` and `macos` workflow results and artifact handoff.

## Known caveats

None beyond those recorded in the feature specs.
