---
description: Tagged release assets, version validation and publication, with verified binary installation and upgrades.
---
# Release Installer — Spec

## What it is

<!-- planned-change:self-update-from-checkout -->
Instrukt distributes binaries through two release channels — `stable` (SemVer
releases, the default) and `edge` (a rolling CI-built binary set refreshed
whenever `main` passes CI) — with no third `nightly` channel. Each publication
builds and packages every supported target, then publishes the complete
verified asset set as a GitHub release.
<!-- change:self-update-from-checkout -->
Instrukt distributes binaries through two release channels — `stable` (SemVer
releases, the default) and `edge` (a rolling CI-built binary set refreshed
nightly from the latest green `main` commit) — with no third `nightly`
channel. Each publication builds and packages every supported target, then
publishes the complete verified asset set as a GitHub release.
<!-- /planned-change:self-update-from-checkout -->

A developer, an operator, or an agent acting for one gets the `instrukt` binary
onto a computer with one command, and updates it the same way, from `stable`
(the default), `edge`, or an explicit `stable` release version. The installer
is a POSIX shell script published with every release. It installs the binary
built for the computer it runs on without requiring a Rust toolchain or a local
git checkout, refuses a download that does not match the release's checksums or
cannot run, and writes only the binary. It is the one way `instrukt` is
installed, by a person and by the instrukt skill
(`project/instrukt/spec/feature/distribution/agent-skill`).

## Canonical fields

### The release

`InstruktAI/instrukt` publishes verified release asset sets to GitHub Releases
across two channels — `stable` (default) and `edge`.

Every release — `stable` or rolling `edge` — publishes a complete asset set for
all three supported targets (`aarch64-apple-darwin`,
`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`):

| Asset | Content |
| --- | --- |
| per-target `.tar.gz` archive | per supported target, a folder holding the `instrukt` binary and `README.md` (`instrukt-v<version>-<target>.tar.gz` for `stable`; rolling `edge` archives packaged the same way) |
| `SHA256SUMS` | one line per archive of the release's current build, `<sha256 hex>  <archive name>`, in the format `sha256sum -c` reads |
| `install.sh` | the POSIX release installer from the published commit |

- **`stable` channel (default):** a push of a tag `v<version>` builds and
  publishes the GitHub release of that tag. Publication is refused, and nothing
  is published, unless `<version>` equals the workspace version and the
  `metadata.version` of the instrukt skill (`skills/instrukt/SKILL.md`) at the
  tagged commit. A published `stable` release is never changed; a fix is a new
  version, and the latest `stable` release is always the repository's default
  (`latest`) release.
<!-- planned-change:self-update-from-checkout -->
- **`edge` channel (rolling):** whenever `main` passes CI, the pipeline builds
  all three supported targets and publishes or refreshes the rolling `edge`
  release as one complete verified asset set carrying a verifiable build
  identity that distinguishes consecutive green `main` revisions even when the
  workspace SemVer version has not changed. If CI checks fail or any target
  archive is missing, nothing is published and the previous rolling `edge` set
  stays intact. Refreshing `edge` never displaces `stable` as the default
  (`latest`) release.
<!-- change:self-update-from-checkout -->
- **`edge` channel (rolling, nightly):** on a nightly schedule (and manual
  dispatch), when `main` has passed Linux CI and the nightly macOS suite passes
  on that commit, the pipeline builds all three supported targets and publishes
  or refreshes the rolling `edge` release as one complete verified asset set
  carrying a verifiable build identity that distinguishes consecutive green
  `main` revisions even when the workspace SemVer version has not changed. If
  CI checks or the macOS suite fail, or any target archive is missing, nothing
  is published and the previous rolling `edge` set stays intact. Refreshing
  `edge` never displaces `stable` as the default (`latest`) release.
<!-- /planned-change:self-update-from-checkout -->

### Where it gets binaries

- By default (when neither channel nor version is given), or when the `stable`
  channel is selected, the installer resolves the latest `stable` release from
  `https://github.com/InstruktAI/instrukt/releases/latest` (which never
  resolves to `edge`) and downloads its assets from
  `https://github.com/InstruktAI/instrukt/releases/download/<tag>/`.
- When the `edge` channel is selected, the installer resolves and downloads the
  current rolling `edge` release's assets over HTTPS from GitHub Releases.
- `--version <tag>` (or `INSTRUKT_VERSION=<tag>`) pins an explicit `stable`
  SemVer release; a tag without the leading `v` is accepted and the `v` added.
- It downloads over HTTPS with `curl`, or `wget` when `curl` is absent. It
  needs `tar` and one of `sha256sum` or `shasum -a 256`; a missing tool is
  named and nothing is downloaded.

### Platforms

Linux x86-64 releases statically link musl and carry no ELF interpreter or
shared-library dependencies, retaining the `x86_64-unknown-linux-gnu` archive
label so installed versions can discover and verify their updates. Linux ARM64
releases dynamically link GNU/glibc against a Debian 12-compatible (glibc 2.36)
baseline under the `aarch64-unknown-linux-gnu` archive label; release packaging
rejects unexpected symbol-version floor increases and verifies the packaged
executable in a Debian 12 runtime environment before publication.

| `uname -s` / `uname -m` | Target |
| --- | --- |
| `Darwin` / `arm64` | `aarch64-apple-darwin` |
| `Linux` / `x86_64` | `x86_64-unknown-linux-gnu` |
| `Linux` / `aarch64` or `arm64` | `aarch64-unknown-linux-gnu` |

Any other computer is refused, naming what it reported and the supported
targets. Nothing is downloaded or written.

### Verification

1. Download the target's archive and `SHA256SUMS` of the selected release
   (`stable`, rolling `edge`, or pinned version) into a new private temporary
   directory.
2. The archive's digest must equal its line in `SHA256SUMS`; a missing line or
   a different digest refuses the install.
3. Inspect the archive before unpacking and unpack it in the temporary
   directory; it must hold only the expected folder with an `instrukt` file
   and `README.md`, with no links.
4. Run the unpacked binary to verify it executes on this computer; for a
   `stable` or pinned release, it must report that release's version, and
   for a rolling `edge` build, the verified build identity must match the
   downloaded rolling `edge` build. A binary that cannot run on this
   computer (a C library it does not have, for example) or fails the
   version or build-identity check refuses the install.

Every refusal names the step and the asset, exits non-zero, removes the
temporary directory and leaves any installed binary as it was. The checksum
file and the archives come from the same release, so verification proves an
intact download of what that release published, not who published it.

### Where it installs

- The install directory is `$INSTRUKT_INSTALL_DIR` when set, otherwise
  `$XDG_BIN_HOME` when set, otherwise `~/.local/bin` (the XDG Base Directory
  specification's place for user executables). It is created when absent.
- The binary is written as `<dir>/instrukt`, by copying into a temporary name
  in that directory and renaming it over the old one, so a command running
  the old binary meanwhile never sees a partial file.
- The installer writes nothing else: no shell profile, no `~/.instrukt`, no
  agent configuration, no scheduler registration, and no local git working
  tree. It requires neither a Rust toolchain nor a local git checkout on the
  target computer, and never asks for elevated rights.
- When the directory is not on the caller's `PATH`, the installer says so and
  prints the line that would add it; it changes no file to do that.
- For a `stable` or pinned SemVer release, it ends by naming the installed
  version and path, and the next steps: `instrukt -h`, and the command that
  installs the instrukt skill of the same release into the computer's agent
  CLIs (`npx skills add InstruktAI/instrukt@v<version> --skill instrukt -g -y`).
  For a rolling `edge` build, it names the installed build and path and
  `instrukt -h` without emitting a non-existent SemVer tag reference.

### Upgrade

Upgrading is running the installer again, then `instrukt install`, which
backs up and migrates what the earlier release left in the home; until then
every other command refuses it, naming `instrukt install`, except the
diagnostic reads module-installation names
(`project/instrukt/spec/feature/runner/module-installation`). With no channel
or version the installer installs the latest `stable` release; selecting
`edge` installs the current rolling `edge` build; with `--version` it installs
that explicit `stable` release, older or newer. When the binary in the install
directory already matches the target `stable` version or current rolling
`edge` build, the installer says so and changes nothing; when a newer green
`main` revision has refreshed `edge`, re-running for `edge` replaces the older
binary atomically. A failed upgrade leaves the previous binary in place.

## Use cases

### UC-RI1: A developer installs instrukt with one command

```gherkin
Given a developer on a supported computer without instrukt
When they run instrukt's release installer
Then the latest release built for their computer is downloaded and checked against the release's checksums
And `instrukt` is installed in their user bin directory and reports that release's version
And no other file on the computer has changed
And they are told the path, how to put it on their PATH when it is not, and that `instrukt -h` lists the commands
```

### UC-RI2: A developer upgrades instrukt or pins a version

```gherkin
Given a developer has an older instrukt installed by the installer
When they run the installer again
Then the latest release replaces it and reports its version
When they run it again
Then they are told they already have that version and nothing changes
When they run it naming an earlier release
Then that release replaces it
```

### UC-RI3: A download that does not match the release is refused

```gherkin
Given a developer has instrukt installed
And the archive they download does not match its line in the release's checksums
When they run the installer
Then it refuses, naming the archive whose checksum failed
And their installed instrukt is unchanged
```

### UC-RI4: A computer the release is not built for is refused

```gherkin
Given a developer on a computer none of the release's targets supports
When they run the installer
Then it refuses, naming what their computer reported and the supported platforms
And nothing is downloaded or written
```

### UC-RI5: A developer installs and updates from the rolling edge channel

```gherkin
Given a developer on a supported computer without a Rust toolchain or local git checkout
And a rolling edge build is published for their computer
When they run instrukt's release installer selecting the edge channel
Then the current rolling edge build for their computer is downloaded and verified against its checksums and runnable check
And `instrukt` is installed in their user bin directory and matches that rolling edge build
When they run the installer for the edge channel again while the same edge build is current
Then they are told they already have that build and nothing changes
Given a newer rolling edge build is published for their computer
When they run the installer for the edge channel again
Then the newer rolling edge build replaces the installed binary
```

### UC-RI6: Default installation stays on stable when a rolling edge build is published

```gherkin
Given a developer on a supported computer
And both a stable SemVer release and a rolling edge build are published
When they run instrukt's release installer without selecting edge
Then the latest stable SemVer release is installed and the rolling edge build is not pulled
```

## Known caveats

- Checksums prove integrity against the release, not authorship: trust rests
  on the GitHub release served over HTTPS.

- The installer does not remove instrukt; deleting the binary does.

## See Also

- [project/instrukt/spec/domain/distribution](../../domain/distribution.md)

- [project/instrukt/spec/feature/distribution/agent-skill](agent-skill.md)

- [project/instrukt/design/architecture/overview](../../../design/architecture/overview.md)
