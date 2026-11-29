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

**Release**
: A published GitHub release for one channel: either an immutable `stable`
  release at tag `v<version>` (never changed once published) or the rolling
  `edge` prerelease at tag `edge` (refreshed monotonically on green `main`).
  Each carries per-target archives, current-build `SHA256SUMS` and `install.sh`.

**Edge build identity**
: `<version>+edge.<sha12>` — the workspace SemVer `<version>` paired with the
  12-character lowercase hexadecimal prefix `<sha12>` of the green `main` commit
  SHA. Anchored externally in `edge`'s `SHA256SUMS` archive filenames
  (`instrukt-v<version>-edge.<sha12>-<target>.tar.gz`) and reported by the
  binary's `instrukt --version` as `instrukt <version>+edge.<sha12>`, distinguishing
  consecutive `main` revisions at the same workspace version and distinguishing
  `edge` from `stable`.

**Target**
: A platform a release is built for, named by its Rust target triple.

**Release installer**
: `install.sh`: downloads, verifies and installs one `stable` release, pinned
  `stable` version, or rolling `edge` build into the install directory.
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
- **Owns:** the `stable` release workflow, the rolling `edge` release workflow,
  their shared 3-target build and packaging workflow, and their published assets;
  monotonic rolling `edge` refresh and bounded archive retention; the installer's
  channel and version selection, platform selection, verification, install
  directory and upgrade; the cockpit skill.
- **Does not own:** any command or compile-time version embedding of the binary,
  including `instrukt --version` (CLI composition root), `instrukt status`
  (publication) and `instrukt -h`; per-machine channel configuration
  (configuration); scheduled self-update polling, service convergence and
  wake-up registration `instrukt install` (runner); adoption (repository); the
  global agent files sync renders (publication); where each agent CLI reads
  skills and when it loads them (the agent CLIs and the `skills` command).
- **Published contracts:**
  - `stable` release assets on tag `v<version>`:
    `instrukt-v<version>-<target>.tar.gz`, `SHA256SUMS` and `install.sh`, with
    GitHub's `/releases/latest` endpoint pointing exclusively to `stable`
    releases.
  - rolling `edge` release assets on prerelease tag `edge` (`prerelease: true`,
    `make_latest: "false"`): `instrukt-v<version>-edge.<sha12>-<target>.tar.gz`,
    `SHA256SUMS` (listing only the current build's three target archives and
    anchoring expected `<version>+edge.<sha12>`) and `install.sh`.
  - `install.sh` interface: `--channel <stable|edge>` / `INSTRUKT_CHANNEL`
    (strict closed allowlist `stable` or `edge`, defaulting to `stable`; CLI
    flag overrides environment variable), `--version <tag>` / `INSTRUKT_VERSION`
    (explicit `stable` SemVer release pin; refused fail-closed when combined
    with channel `edge`), and `INSTRUKT_INSTALL_DIR`.
  - the skill name `instrukt` at `skills/instrukt/SKILL.md` and the `stable`
    skill install command (emitted on `stable` and pinned installs; omitted on
    `edge` installs).
- **Allowed dependencies:** the CLI binary's `--version` output (`instrukt <version>`
  for `stable`, `instrukt <version>+edge.<sha12>` for `edge`), which `install.sh`
  verifies against release-anchored build identity and compares for idempotent
  re-installs; publication's `instrukt status` report and the CLI's `-h`, which
  the cockpit names; configuration's, repository's and runner's commands, which
  the cockpit runs; GitHub Releases; the Agent Skills format and the `skills`
  command.
- **Implementation roots:** `.github/workflows/build-release.yml`,
  `.github/workflows/release.yml`, `.github/workflows/edge-release.yml`,
  `scripts/check-release-version.sh`, `scripts/package-release.sh`,
  `scripts/publish-release.sh`, `scripts/publish-edge-release.sh`,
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
- **Root entity:** the release tag — `v<version>` for an immutable `stable`
  release, or `edge` for the rolling `edge` prerelease.
- **Contains:** the per-target `.tar.gz` archives of every supported target
  (each packaging `instrukt` and `README.md` under one root folder matching the
  archive stem), `SHA256SUMS` covering exactly the current build's three target
  archives, and `install.sh`. The rolling `edge` release also retains the
  immediately preceding published build's target archives (`N-1`) beside the
  current build (`N`) for torn-read elimination.
- **Invariants:**
  - **Shared:** every release is built only from a revision whose full CI checks
    passed, through the single shared 3-target build workflow, and fails closed
    without publishing when any supported target archive is missing; every
    current-build archive has exactly one `<sha256>  <archive>` line in
    `SHA256SUMS`; `contents: write` is scoped exclusively to the post-build
    publication job.
  - **`stable` channel (`v<version>`):** `<version>` equals the workspace
    version and the cockpit skill's `metadata.version` at the tagged commit;
    created as a draft with all assets uploaded before flipping `--draft=false
    --latest`; never changed once published.
  - **`edge` channel (`edge`):** triggered only by successful `push`-to-`main`
    runs of the `ci` workflow via `workflow_run` (never pull requests, forks, or
    failed/cancelled CI runs); serialized in a dedicated non-cancelling
    concurrency group (`cancel-in-progress: false`); advances monotonically along
    `main` ancestry (skipping any commit older than or equal to the current
    `refs/tags/edge` commit) and updates `refs/tags/edge` with a compare-and-swap
    lease (`--force-with-lease`); always marked `--prerelease --latest=false` so
    `/releases/latest` stays exclusively on `stable`; refreshes in strict order
    — upload uniquely-named new archives (`instrukt-v<version>-edge.<sha12>-<target>.tar.gz`)
    first, then `install.sh`, then `SHA256SUMS` as the atomic build pointer, then
    CAS tag movement and release metadata edit, then prune archives outside the
    current build (`N`) and immediately preceding published build (`N-1`),
    bounding release assets to at most two builds' archives plus `SHA256SUMS`
    and `install.sh`.
- **Identifier:** the release tag (`v<version>` for `stable`; `edge` for rolling
  `edge`).
- **Lifecycle:** `stable` is built and published on `v*` tag push and superseded
  by the next SemVer release; `edge` is bootstrapped as a draft prerelease on
  first green `main` publication and refreshed in place on each newer green
  `main` revision.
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
- **Contains:** the binary of one `stable` release or one rolling `edge` build
  for the host's supported target.
- **Invariants:** written only after channel/version selectors pass strict
  allowlist and compatibility checks (refusing unknown channels and refusing
  `edge` combined with `--version`/`INSTRUKT_VERSION`), the archive matched its
  unique `SHA256SUMS` digest, pre-unpack archive inspection confirmed the exact
  expected root folder with `instrukt` and `README.md` and no links, and the
  unpacked binary executed and reported the exact release-anchored identity
  (`instrukt <version>` for `stable`, `instrukt <version>+edge.<sha12>` anchored
  by `edge`'s `SHA256SUMS` archive name for `edge`); replaced by same-directory
  rename, never in place; unchanged when the existing `<dir>/instrukt` already
  reports the target version or `edge` build identity; no sidecar state, Rust
  toolchain, or git checkout is required or written.
- **Identifier:** the install directory.
- **Lifecycle:** written by the installer; replaced atomically by a later run on
  channel refresh, version change, or upgrade; removed by the developer.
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
  `instrukt --version` reports `instrukt <version>` on `stable` and ordinary
  builds and `instrukt <version>+edge.<sha12>` on `edge` builds; `install.sh`
  verifies the unpacked binary against the release-anchored identity and uses
  the same output for idempotent re-install checks.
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
- **GitHub Releases → distribution — Conformist:** both immutable `stable`
  SemVer releases (owning `/releases/latest`) and the rolling `edge` prerelease
  (`prerelease: true`, `make_latest: "false"`) use GitHub's release asset URLs
  as they are.
<!-- /planned-change:edge-release-channel -->

## Known caveats

None beyond those recorded in the feature specs.
