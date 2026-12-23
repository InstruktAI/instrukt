---
description: Distribution owns tagged release publication and its assets, with binary installation and the cockpit skill outside the binary.
---
# Distribution — Spec

## What it is

The distribution context owns how instrukt gets onto a computer and into the
agents that use it: release publication across the `stable` (immutable SemVer)
and `edge` (rolling green-`main`) channels, the installer that puts the binary
on a computer and updates it, and the cockpit skill that installs with one
sentence into every agent CLI on the computer and is the one way in. Nothing in
it is part of the `instrukt` binary or one of its modules. It adds no daemon,
no plugin, no hook and no agent configuration beyond the skill the `skills`
command installs.

## Ubiquitous language

**Channel**
: One of two published streams. `stable` is the default and carries immutable
  SemVer releases. The rolling prerelease at tag `edge` refreshes nightly and
  whenever an operator dispatches its refresh by hand on `main`.
  A host build under `project/instrukt/spec/domain/runner` adds no channel
  or published asset.

<!-- planned-change:per-target-edge-release -->
**Green `main` commit**
: A commit whose latest Linux verification and all applicable macOS checks
  have succeeded under `project/instrukt/policy/testing`. A required check
  without evidence leaves the commit unverified.
<!-- change:per-target-edge-release -->
**Green `main` commit**
: A commit whose latest Linux verification has succeeded under
  `project/instrukt/policy/testing`. A required check without evidence leaves
  the commit unverified.
<!-- /planned-change:per-target-edge-release -->

**Release**
: The published GitHub release of one channel: an immutable `stable` release
  at tag `v<version>`, or the rolling `edge` prerelease at tag `edge`. Each
  carries per-target archives, `SHA256SUMS` and `install.sh`.

<!-- planned-change:per-target-edge-release -->
**Build**
: One revision's archives for every supported target. A `stable` release holds
  one build; the rolling `edge` release holds its current build and the build
  before it.
<!-- change:per-target-edge-release -->
**Build**
: One revision's archive for a target. A `stable` release holds one
  revision's build of every supported target. The rolling `edge` release holds,
  for each target, its current build and the build before it, and its targets
  can stand at different revisions.
<!-- /planned-change:per-target-edge-release -->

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

## Ownership boundary

- **Owns:** the `stable` and `edge` release workflows, the build and packaging
  workflow they share, and their published assets; the order and retention of
  `edge` refreshes; the installer's channel and version selection, platform
  selection, verification, install directory and upgrade; the cockpit skill.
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
- **Implementation roots:** `.github/workflows/build-release.yml`,
  `.github/workflows/release.yml`, `.github/workflows/edge-release.yml`,
  `scripts/release-linux-arm64-baseline.env`,
  `scripts/build-linux-arm64-gnu.sh`,
  `scripts/verify-linux-arm64-gnu-archive.sh`,
  `scripts/check-release-version.sh`, `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/prepare-edge-release.sh`,
  `scripts/publish-edge-release.sh`, `scripts/edge-release-state.sh`,
  `scripts/release-targets.sh`, `scripts/workspace-version.sh`,
  `scripts/install.sh`, `skills/instrukt/`.

## Canonical fields

### Aggregates

#### Release

- **Root entity:** the release tag: `v<version>` for a `stable` release, `edge`
  for the `edge` release.
<!-- planned-change:per-target-edge-release -->
- **Contains:** for each build it holds, an archive per supported target, each
  holding `instrukt` and `README.md` in one folder named for the archive;
  `SHA256SUMS`; `install.sh`.
<!-- change:per-target-edge-release -->
- **Contains:** the archive of each build it holds, with `instrukt` and
  `README.md` in one folder named for the archive; `SHA256SUMS`; `install.sh`.
<!-- /planned-change:per-target-edge-release -->
- **Invariants:**
<!-- planned-change:per-target-edge-release -->
  - Every build comes from a revision on which every check
    `project/instrukt/policy/testing` runs for every supported target passed,
    through the shared build workflow: for a `stable` release the checks
    `project/instrukt/policy/testing` runs on a tagged revision, and for `edge`
    a green `main` commit. No archive of any target comes from a revision whose checks for
    that target did not pass. While any supported target's archive is missing,
    nothing is published. `SHA256SUMS` has exactly one line for each archive of
    the release's current build. Only the publication step after the build
    writes to the repository.
<!-- change:per-target-edge-release -->
  - Every build comes from a revision on which every check
    `project/instrukt/policy/testing` runs for its target passed, through the
    shared build workflow. For a `stable` release those are the checks run on a
    tagged revision. For `edge` a Linux target needs a green `main` commit, and
    the macOS target needs the full hosted macOS suite on that commit as well.
    Only the publication step after a build writes to the repository.
  - A `stable` release is all or nothing: while a check of any supported target
    has not passed or its archive is missing, nothing is published.
  - An `edge` target moves on its own evidence. While its checks or build have
    not passed, it stays at its last published build, and the other targets
    move without it.
  - `SHA256SUMS` has exactly one line for each supported target, naming the
    archive of its current build. Until every supported target has a verified
    build, no `edge` release is published.
<!-- /planned-change:per-target-edge-release -->
  - A `stable` release's `<version>` equals the workspace version and the
    cockpit skill's `metadata.version` at the tagged commit. It becomes visible,
    and GitHub's latest release, only with all its assets, and is never changed
    once published.
  - The `edge` prerelease never becomes GitHub's latest release. A refresh,
    nightly or dispatched on `main`, selects at most one candidate; a
    dispatch from any other ref starts no refresh. Starting at the observed
    canonical `main` tip, it takes the newest first-parent commit whose
    latest `ci` push run for this repository's `main` completed successfully. A newer
    failed, unfinished or unchecked tip cannot hide an eligible predecessor.
    Missing evidence never counts as success. An unreadable selection fails
    closed. There is no work behind the tag or for an already current build.
<!-- planned-change:per-target-edge-release -->
  - Refreshes run serially. Every selected revision requires the full hosted
    macOS suite under `project/instrukt/policy/testing` and a complete build,
    including revisions that change only tests or documentation. The current
    build is the one named by `SHA256SUMS`. An unfinished refresh at the tag
    still requires verification.
  - After the suite passes, the refresh confirms the latest Linux result,
    `main` ancestry and tag order before starting the shared build. Checks,
    workspace version, archives and publication refer to the selected commit
    even if `main` advances. A failed check ends the refresh without trying
    another revision in that run.
<!-- change:per-target-edge-release -->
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
<!-- /planned-change:per-target-edge-release -->
<!-- planned-change:per-target-edge-release -->
  - **Nightly selection cost** (`sdlc/policy/outside-call-cost`). Between
    scheduled runs, pushes add zero selection calls. Each preparation
    observes main and the edge tag once. If main is already published,
    verifying the tag against the manifest costs one release listing read
    per page of 100 releases, one asset listing and one manifest download,
    with zero Actions reads or builds. A matching tag alone cannot skip
    recovery.
<!-- change:per-target-edge-release -->
  - **Nightly selection cost** (`sdlc/policy/outside-call-cost`). Between
    scheduled runs, pushes add zero selection calls. Each preparation
    observes main and the edge tag once. If main is already published for every
    target, verifying the tag against the manifest costs one release listing
    read per page of 100 releases, one asset listing and one manifest download,
    with zero Actions reads or builds. A matching tag alone cannot skip
    recovery.
<!-- /planned-change:per-target-edge-release -->
<!-- planned-change:per-target-edge-release -->
  - Otherwise charge one Actions request per page of up to 100 main push
    runs inspected, one exact latest-run check for the selected SHA and
    one more after macOS succeeds. No job-list reads. A one-page successful
    selection costs three Actions requests. An unchanged ineligible range
    still costs its pages each night. Confirmation repeats the two Git
    observations and checks the manifest again on tag equality. Reads
    grow with pages inspected, never once per commit, target or host.
    At most one suite and one three-target build run per nightly selection.
    Incomplete or over-budget evidence stops selection.
<!-- change:per-target-edge-release -->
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
<!-- /planned-change:per-target-edge-release -->
<!-- planned-change:per-target-edge-release -->
  - The `edge` tag only moves forward along `main`: a revision behind the tagged
    commit publishes nothing, and the tagged commit itself only completes a
    refresh that stopped before `SHA256SUMS` named it. The tag moves by a
    compare-and-swap from the commit the refresh read; a refused swap ends the
    refresh before any asset a reader uses has changed.
<!-- change:per-target-edge-release -->
  - The `edge` tag marks the newest revision any target was published from; it
    does not say where a particular target stands. It only moves forward along
    `main`: a revision behind the tagged commit publishes nothing, and at the
    tagged commit itself only the targets `SHA256SUMS` names at another build
    move. The tag moves by a compare-and-swap from the commit the refresh read;
    a refused swap ends the publication before any asset a reader uses has
    changed.
<!-- /planned-change:per-target-edge-release -->
<!-- planned-change:per-target-edge-release -->
  - A refresh uploads its build's archives, moves the tag, replaces
    `install.sh`, then replaces `SHA256SUMS`, which makes the new build current.
    During that replacement `SHA256SUMS` is briefly absent and an install
    refuses. Once `SHA256SUMS` names the new build, archives of every build
    other than it and the build the replaced `SHA256SUMS` named are removed. A
    refresh that finds `SHA256SUMS` already naming its build changes nothing.
<!-- change:per-target-edge-release -->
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
<!-- /planned-change:per-target-edge-release -->
- **Identifier:** the release tag.
- **Lifecycle:** a version tag publishes one `stable` release. The first
  complete `edge` build, nightly or dispatched, creates `edge` and subsequent
  eligible builds refresh it in place.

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
  the cockpit runs; it writes no instrukt file itself.
- **Agent Skills and `skills` → distribution — Conformist:** the cockpit
  follows the Agent Skills format, and is installed by the `skills` command
  as published.
- **GitHub Releases → distribution — Conformist:** both channels' releases and
  the installer use GitHub's release asset URLs, prerelease status and latest
  release as they are.
- **GitHub Actions → distribution — Conformist:** the nightly schedule, or an
  operator's manual dispatch on `main`, starts the refresh. Actions supplies
  the `ci` push results and the result of the refresh's call to `macos`.

## Known caveats

None beyond those recorded in the feature specs.
