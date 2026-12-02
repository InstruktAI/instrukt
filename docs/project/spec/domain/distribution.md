---
description: Distribution owns tagged release publication and its assets, with binary installation and the cockpit skill outside the binary.
---
# Distribution — Spec

## What it is

<!-- planned-change:edge-release-channel -->
The distribution context owns how instrukt gets onto a computer and into the
agents that use it: the release a version tag publishes, the installer that
puts the binary on a computer and upgrades it, and the cockpit skill that
installs with one sentence into every agent CLI on the computer and is the
one way in. Nothing in it is part of the `instrukt` binary or one of its
modules. It adds no daemon, no plugin, no hook and no agent configuration
beyond the skill the `skills` command installs.
<!-- change:edge-release-channel -->
The distribution context owns how instrukt gets onto a computer and into the
agents that use it: release publication across the `stable` (immutable SemVer)
and `edge` (rolling green-`main`) channels, the installer that puts the binary
on a computer and updates it, and the cockpit skill that installs with one
sentence into every agent CLI on the computer and is the one way in. Nothing in
it is part of the `instrukt` binary or one of its modules. It adds no daemon,
no plugin, no hook and no agent configuration beyond the skill the `skills`
command installs.
<!-- /planned-change:edge-release-channel -->

## Ubiquitous language

<!-- planned-change:edge-release-channel -->
**Release**
: The published GitHub release of a tag `v<version>`: an archive per target,
  `SHA256SUMS` and `install.sh`. Never changed once published.

**Target**
: A platform a release is built for, named by its Rust target triple.

**Release installer**
: `install.sh`: downloads, verifies and installs one release's binary into
  the install directory.
<!-- change:edge-release-channel -->
**Channel**
: One of two binary distribution streams: `stable` (the default; immutable
  SemVer releases at tag `v<version>`) or `edge` (the rolling CI-built prerelease
  at tag `edge`, refreshed on green `main` commits). There is no third `nightly`
  channel.

**Green `main` commit**
: A commit of this repository's `main` on which every check that
  `project/instrukt/policy/testing` runs for the supported targets has passed.
  Testing decides which checks those are, when each runs, and which of them
  `main` requires before accepting a commit. The latest run of each check on
  that commit decides. A commit that one of those checks never ran on is not
  green, even if `main` accepted it.

**Release**
: The published GitHub release of one channel: an immutable `stable` release
  at tag `v<version>`, or the rolling `edge` prerelease at tag `edge`. Each
  carries per-target archives, `SHA256SUMS` and `install.sh`.

**Build**
: One revision's archives for every supported target. A `stable` release holds
  one build; the rolling `edge` release holds its current build and the build
  before it.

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
<!-- /planned-change:edge-release-channel -->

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

<!-- planned-change:edge-release-channel -->
- **Owns:** the release workflow and its assets; the installer's platform
  selection, verification, install directory and upgrade; the cockpit
  skill.
- **Does not own:** any command of the binary, including `instrukt status`
  (publication) and `instrukt -h`; the configuration the cockpit writes
  (configuration); adoption (repository); the wake-up registration
  `instrukt install` (runner); the global agent files sync renders
  (publication); where each agent CLI reads skills and when it loads them
  (the agent CLIs and the `skills` command).
- **Published contracts:** the release asset names and the `SHA256SUMS`
  format; `install.sh` with `--version <tag>`, `INSTRUKT_VERSION`,
  `INSTRUKT_INSTALL_DIR`; the skill name `instrukt` at
  `skills/instrukt/SKILL.md`; the skill install command.
- **Allowed dependencies:** publication's `instrukt status` report and the
  CLI's `-h`, which the cockpit names; configuration's, repository's
  and runner's commands, which the cockpit runs; GitHub Releases; the Agent
  Skills format and the `skills` command.
- **Implementation roots:** `.github/workflows/release.yml`,
  `scripts/check-release-version.sh`, `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/install.sh`, `skills/instrukt/`.
<!-- change:edge-release-channel -->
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
  installer compares with the identity the release names; publication's
  `instrukt status` report and the CLI's `-h`, which the cockpit names;
  configuration's, repository's and runner's commands, which the cockpit runs;
  the `ci` and `macos` workflows, which a release calls on its tagged revision
  and whose completed runs on a `main` commit decide whether `edge` is
  refreshed from it; GitHub Releases; GitHub Actions' workflow runs; the Agent
  Skills format and the `skills` command.
- **Implementation roots:** `.github/workflows/build-release.yml`,
  `.github/workflows/release.yml`, `.github/workflows/edge-release.yml`,
  `scripts/check-release-version.sh`, `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/prepare-edge-release.sh`,
  `scripts/publish-edge-release.sh`, `scripts/edge-release-state.sh`,
  `scripts/release-targets.sh`, `scripts/workspace-version.sh`,
  `scripts/install.sh`, `skills/instrukt/`.
<!-- /planned-change:edge-release-channel -->

## Canonical fields

### Aggregates

#### Release

<!-- planned-change:edge-release-channel -->
- **Root entity:** the tag `v<version>`.
- **Contains:** the archives of every supported target, `SHA256SUMS`,
  `install.sh`.
- **Invariants:** `<version>` equals the workspace version and the cockpit
  skill's `metadata.version` at the tagged commit; every archive has its line in
  `SHA256SUMS`; a published release is never changed.
- **Identifier:** the tag.
- **Lifecycle:** built and published by the release workflow on the tag's
  push; superseded, never edited, by the next release.
<!-- change:edge-release-channel -->
- **Root entity:** the release tag: `v<version>` for a `stable` release, `edge`
  for the `edge` release.
- **Contains:** for each build it holds, an archive per supported target, each
  holding `instrukt` and `README.md` in one folder named for the archive;
  `SHA256SUMS`; `install.sh`.
- **Invariants:**
  - Every build comes from a revision on which every check
    `project/instrukt/policy/testing` runs for every supported target passed,
    through the shared build workflow: for a `stable` release the checks
    `project/instrukt/policy/testing` runs on a tagged revision, and for `edge`
    a green `main` commit. No archive of any target comes from a revision whose checks for
    that target did not pass. While any supported target's archive is missing,
    nothing is published. `SHA256SUMS` has exactly one line for each archive of
    the release's current build. Only the publication step after the build
    writes to the repository.
  - A `stable` release's `<version>` equals the workspace version and the
    cockpit skill's `metadata.version` at the tagged commit. It becomes visible,
    and GitHub's latest release, only with all its assets, and is never changed
    once published.
  - The `edge` release is a prerelease and never GitHub's latest release. Only a
    green `main` commit refreshes it. The refresh starts when the second of the
    commit's two checks, the Linux checks of its push and the macOS suite,
    completes successfully, and confirms that the latest run of each on that
    commit succeeded. Distribution adds no schedule and runs no check of its
    own: `edge` is refreshed as often as `main` gets a green commit. Refreshes
    run one at a time in the order they arrive and never displace one another.
    A completed run that did not succeed, or did not come from this repository's
    `main`, never waits among them.
  - The `edge` tag only moves forward along `main`: a revision behind the tagged
    commit publishes nothing, and the tagged commit itself only completes a
    refresh that stopped before `SHA256SUMS` named it. The tag moves by a
    compare-and-swap from the commit the refresh read; a refused swap ends the
    refresh before any asset a reader uses has changed.
  - A refresh uploads its build's archives, moves the tag, replaces
    `install.sh`, then replaces `SHA256SUMS`, which makes the new build current.
    During that replacement `SHA256SUMS` is briefly absent and an install
    refuses. Once `SHA256SUMS` names the new build, archives of every build
    other than it and the build the replaced `SHA256SUMS` named are removed. A
    refresh that finds `SHA256SUMS` already naming its build changes nothing.
- **Identifier:** the release tag.
- **Lifecycle:** a `stable` release is built and published on the push of its
  tag and superseded by the next one. The `edge` release is created by the
  first green `main` commit, visible only once complete, and refreshed in place
  by each newer green `main` commit.
<!-- /planned-change:edge-release-channel -->

The release binary carries publication's company-base source as compiled
build data (`project/instrukt/spec/domain/publication`), together with
configuration's prepared new-home overview source
(`project/instrukt/spec/domain/configuration`). Building a release
takes that source from the same committed checkout as the binary; installing
its archive requires no accompanying documentation checkout, home
publication, asset download or additional installation step. Distribution
packages that binary through the ordinary release and checksum path.
Each source owner retains its inventory and consumer interface.

#### Installed binary

<!-- planned-change:edge-release-channel -->
- **Root entity:** `instrukt` in the install directory.
- **Contains:** the binary of one release's target.
- **Invariants:** written only after its archive matched `SHA256SUMS` and
  the unpacked binary reported the release's version; replaced by rename,
  never in place.
- **Identifier:** the install directory.
- **Lifecycle:** written by the installer; replaced by a later run; removed
  by the developer.
<!-- change:edge-release-channel -->
- **Root entity:** `instrukt` in the install directory.
- **Contains:** the binary of one build for the computer's target.
- **Invariants:** written only after its archive matched `SHA256SUMS` and the
  unpacked binary reported the identity the release names (its version for
  `stable`, its edge build identity for `edge`); replaced by rename, never in
  place; left as it is when it already reports that identity. The verification
  steps and what the installer writes are
  `project/instrukt/spec/feature/distribution/release-installer`'s.
- **Identifier:** the install directory.
- **Lifecycle:** written by the installer; replaced by a later run; removed by
  the developer.
<!-- /planned-change:edge-release-channel -->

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

<!-- planned:edge-release-channel -->
- **CLI binary (`instrukt-cli`) → distribution — Published language:**
  `instrukt --version`, reporting the binary's version or, on an `edge` build,
  its edge build identity, which the installer compares with the identity the
  release names.
<!-- /planned:edge-release-channel -->
- **publication → distribution — Published language:** `instrukt status`
  (and the CLI's `-h`) is the state the cockpit reads.
- **configuration, repository, runner → distribution — Published language:**
  `instrukt config`, `instrukt init` and `instrukt install` are the commands
  the cockpit runs; it writes no instrukt file itself.
- **Agent Skills and `skills` → distribution — Conformist:** the cockpit
  follows the Agent Skills format, and is installed by the `skills` command
  as published.
<!-- planned-change:edge-release-channel -->
- **GitHub Releases → distribution — Conformist:** the release and the
  installer use GitHub's release asset URLs as they are.
<!-- change:edge-release-channel -->
- **GitHub Releases → distribution — Conformist:** both channels' releases and
  the installer use GitHub's release asset URLs, prerelease status and latest
  release as they are.
- **GitHub Actions → distribution — Conformist:** the `edge` refresh starts from
  GitHub's completed-run event of the `ci` and `macos` workflows and reads their
  runs' conclusions on a commit as GitHub reports them.
<!-- /planned-change:edge-release-channel -->

## Known caveats

None beyond those recorded in the feature specs.
