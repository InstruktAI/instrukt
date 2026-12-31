---
description: Tagged release assets, version validation and publication, with verified binary installation and upgrades.
---
# Release Installer — Spec

## What it is

Instrukt distributes binaries through two release channels. The default,
`stable`, carries SemVer releases. The rolling `edge` channel follows the
verified builds selected by `project/instrukt/spec/domain/distribution`.
<!-- planned-change:numbered-release-per-platform -->
Each GitHub release carries a verified archive for every supported target. A
`stable` release takes them all from one commit; on `edge` each target's archive
comes from the newest commit published for that target.
<!-- change:numbered-release-per-platform -->
A `stable` release takes all of its target archives from one judged `main`
commit, publishing its Linux builds as soon as Linux checks pass and adding
its macOS build to that same release once macOS checks pass on that same
commit; on `edge` each target's archive comes from the newest commit published
for that target.
<!-- /planned-change:numbered-release-per-platform -->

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

<!-- planned-change:numbered-release-per-platform -->
Every release — `stable` or rolling `edge` — publishes a complete asset set for
all three supported targets (`aarch64-apple-darwin`,
`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`):

| Asset | Content |
| --- | --- |
| per-target `.tar.gz` archive | per supported target, a folder holding the `instrukt` binary and `README.md` (`instrukt-v<version>-<target>.tar.gz` for `stable`; rolling `edge` archives packaged the same way) |
| `SHA256SUMS` | one line per supported target, for the archive of its current build, `<sha256 hex>  <archive name>`, in the format `sha256sum -c` reads |
| `install.sh` | the POSIX release installer from the published commit; on `edge`, from the newest one |

- **`stable` channel (default):** the release workflow on `main` composes
  `InstruktAI/workflows`'s `judged-release` workflow to decide whether changes
  since the last completed stable release warrant a release and at which SemVer
  version (starting from the declared workspace version on the first release,
  or accepting an explicit paired version and summary, or running as a dry run
  without publishing). Agreement between the workspace version in `Cargo.toml`
  and `metadata.version` in `skills/instrukt/SKILL.md` is a release
  precondition. When a live release is due and `main` already carries the
  decided version (first release or a promoted version-preparation commit),
  full Linux (without pull-request proof reuse) and macOS checks run on that
  exact `main` commit, all three targets build directly from it, its tag is
  pushed on that exact `main` commit, and the GitHub release is published with
  the judged release notes (attaching `release-notes.md` when the full commit
  list exceeds GitHub's release body limit) as the repository's default
  (`latest`) release. When a live release steps the version past `main`, the
  workflow commits only `Cargo.toml`, `Cargo.lock`, and
  `skills/instrukt/SKILL.md` with structured release metadata onto
  `origin/release/stable` for the standing integrator to review and fast-forward
  onto `main`, and the resulting `push` to `main` continues in `stated` mode to
  verify, build, tag, and publish that exact `main` commit (no detached release
  tag and no `main` ruleset bypass). If a promoted version on `main` remains
  unpublished when later commits land: a remote tag for that version pointing to
  an ancestor of `HEAD` with a complete draft release finishes publication at
  that tagged commit without moving the tag; an overtaken explicit (`stated`)
  request is preserved and promoted at `HEAD`, while an explicit request below
  `main`'s unpublished version is refused; and an overtaken automatic (`judged`)
  version is re-judged fresh across `baseline..HEAD` so later changes never ship
  under an older decision or summary — releasing nothing on `none`, stepping
  forward again when the fresh judgment exceeds `main`'s version, or using
  `main`'s unpublished version as a monotonic floor with the fresh judged notes
  when the fresh judgment is equal or lower. Publication is refused, and nothing
  is published, unless the target commit is an ancestor of `origin/main` and
  `<version>` equals the workspace version and the `metadata.version` of
  `skills/instrukt/SKILL.md` at that commit. A published `stable` release is
  never changed; a fix is a new version.
<!-- change:numbered-release-per-platform -->
Supported targets are `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, and
`aarch64-unknown-linux-gnu`. Rolling `edge` publishes all three targets
together before first creation; `stable` publishes both Linux targets first and
attaches `aarch64-apple-darwin` to that same release once macOS verification
passes on that same commit:

| Asset | Content |
| --- | --- |
| per-target `.tar.gz` archive | per published target, a folder holding the `instrukt` binary and `README.md` (`instrukt-v<version>-<target>.tar.gz` for `stable`; rolling `edge` archives packaged the same way) |
| `SHA256SUMS` | one line per published target on the release, for the archive of its current build, `<sha256 hex>  <archive name>`, in the format `sha256sum -c` reads |
| `install.sh` | the POSIX release installer from the published commit; on `edge`, from the newest one |

- **`stable` channel (default):** the release workflow on `main` composes
  `InstruktAI/workflows`'s `judged-release` workflow to decide whether changes
  since the last completed stable release warrant a release and at which SemVer
  version (starting from the declared workspace version on the first release,
  or accepting an explicit paired version and summary, or running as a dry run
  without publishing). The pipeline completes every decided version step inside
  the pipeline without writing `main` or waiting on the standing integrator:
  full Linux checks (without pull-request proof reuse) run on that exact judged
  `main` commit, both Linux targets build from it with the decided version
  compiled in, the immutable tag `v<version>` is pushed directly on that `main`
  commit, and the GitHub release is published with both Linux builds,
  `SHA256SUMS`, `install.sh`, and the judged release notes (attaching
  `release-notes.md` when the full commit list exceeds GitHub's release body
  limit) as the repository's default (`latest`) release. Independently of Linux
  publication, any published `stable` release on `origin/main` ancestry that
  still lacks its `aarch64-apple-darwin` build runs the full hosted macOS suite
  and macOS release build on its exact tagged commit and joins that same
  release via an append-only update (uploading the macOS archive once without
  replacing any published build and updating `SHA256SUMS` via
  `SHA256SUMS.next`), both in the publishing run and automatically on
  subsequent scheduled runs if macOS failed or lacked a runner. If Linux
  publication was interrupted after pushing `v<version>` with a complete Linux
  draft release on an ancestor of `origin/main`, a subsequent run finishes
  publishing that draft at the tagged commit without moving the tag. Publication
  is refused, and nothing is published, unless the target commit is an ancestor
  of `origin/main`. A published target build is never replaced under the same
  version; a fix is a new version.
<!-- /planned-change:numbered-release-per-platform -->
- **Rolling `edge` channel.** The installer offers the last verified build of
  the computer's target from the nightly refresh
  (`project/instrukt/spec/domain/distribution`).
  Each published build has a distinct verifiable identity even when the
  workspace version stays the same. A failed check or missing archive leaves
  the target it belongs to at its previous build, while other targets move on.
  The default release stays on `stable`.

### Where it gets binaries

<!-- planned-change:numbered-release-per-platform -->
- By default (when neither channel nor version is given), or when the `stable`
  channel is selected, the installer resolves the latest `stable` release from
  `https://github.com/InstruktAI/instrukt/releases/latest` (which never
  resolves to `edge`) and downloads its assets from
  `https://github.com/InstruktAI/instrukt/releases/download/<tag>/`.
<!-- change:numbered-release-per-platform -->
- By default (when neither channel nor version is given), or when the `stable`
  channel is selected without a version pin, the installer first resolves
  `https://github.com/InstruktAI/instrukt/releases/latest` (which never
  resolves to `edge`) and reads its `SHA256SUMS`. When that release carries an
  archive for the computer's target, the installer downloads and verifies that
  release directly. When `releases/latest` has no build for the computer's
  target yet (for example, macOS while the newest release has only Linux
  builds), the installer queries published non-draft, non-prerelease `stable`
  releases from GitHub Releases and selects the highest SemVer release that
  carries both `SHA256SUMS` and an uploaded archive for the computer's target.
  If no `stable` release carries a build for the computer's target yet, the
  installer refuses cleanly without downloading an archive or altering any
  installed binary.
- When `--version <tag>` (or `INSTRUKT_VERSION=<tag>`) pins an explicit
  `stable` release that has no build for the computer's target yet, the
  installer refuses cleanly naming that release and target without falling back
  to another version, leaving any installed binary untouched.
<!-- /planned-change:numbered-release-per-platform -->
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
- The installer writes nothing else: no shell profile, no `~/.instrukt`
  configuration, secrets file, database, or published docs (on macOS only, live
  installation maintains the dedicated machine-local code-signing store
  `~/.instrukt/signing/`), no agent configuration, no scheduler registration,
  and no local git working tree. It requires neither a Rust toolchain nor a
  local git checkout on the target computer, and never asks for elevated rights.
- When the directory is not on the caller's `PATH`, the installer says so and
  prints the line that would add it; it changes no file to do that.
- For a `stable` or pinned SemVer release, it ends by naming the installed
  version and path, and the next steps: `instrukt -h`, and the command that
  installs the instrukt skill of the same release into the computer's agent
  CLIs (`npx skills add InstruktAI/instrukt@v<version> --skill instrukt -g -y`).
  For a rolling `edge` build, it names the installed build and path and
  `instrukt -h` without emitting a non-existent SemVer tag reference.

### macOS stable code identity

On macOS, every live release installation — whether performed by `install.sh`
or by automatic self-update (`project/instrukt/spec/feature/runner/self-update`)
— signs the verified candidate binary before atomic replacement so macOS grants
(Full Disk Access, firewall, keychain) survive rebuilds and updates
(`sdlc/procedure/macos-stable-code-signing`):

- **Signing authority and store:** One machine-local self-signed Code Signing
  certificate (`InstruktAI Local Code Signing`) and private key stored in a
  dedicated keychain (`~/.instrukt/signing/code-signing.keychain-db`) opened
  for a bounded run window by a machine-generated `0600` unlock secret
  (`~/.instrukt/signing/unlock-secret`) stored outside that keychain, with a
  creation-time encrypted PKCS#12 backup (`authority-backup.p12` and
  `authority-backup.passphrase`, both `0600`, proven readable at creation) and
  cross-process serialization (`signing.lock`). The signing store is strictly
  machine-local and excluded from home backup and cross-machine restore.
- **Stable identifier:** Every signed `instrukt` executable carries the
  explicit lifetime reverse-DNS signing identifier `ai.instrukt.cli` and
  hardened runtime (`--options runtime --timestamp=none`), selected by the
  authority's exact certificate fingerprint.
- **Unattended readiness and no silent recreation:** Authority creation happens
  only when the dedicated store holds no authority and no duplicate certificate
  with the authority name exists in the user's keychain search list. If the
  dedicated keychain is absent from the user's keychain search list, it is
  appended without removing or reordering existing entries or changing the
  default keychain. Every keychain, OpenSSL, and `codesign` invocation carries
  its own bounded deadline; signing never waits for a person. A locked store is
  unlocked with its stored secret; a missing or rejected secret, duplicate
  certificate, expired certificate, missing private key, unauthorized ACL,
  search-list error, or timeout fails closed and preserves both the signing
  store and the previously active binary.
- **Verify before replace:** On macOS, the verified candidate is staged on the
  destination filesystem, confirmed to be a regular Mach-O executable, signed
  with the dedicated keychain and fingerprint, strictly verified with
  `codesign --verify --strict`, `codesign -dvvv` (exact `Identifier`, exact
  `Authority`, non-adhoc, non-empty `CDHash`), and `codesign -d -r-` (exact
  leaf certificate fingerprint), and re-verified runnable (`--version`) before
  atomic rename. On `install.sh`, the verified downloaded release binary
  performs this stage-sign-verify-replace step itself through its narrow
  release-only self-installation bootstrap before ordinary configuration or home
  admission; development builds and isolated test destinations never touch the
  live signing store.
- **Outcome reporting:** Successful macOS installation reports the signing
  authority fingerprint, identifier (`ai.instrukt.cli`), and whether the
  authority was created or reused (noting when a newly created authority
  replaced a previously signed binary with a different authority so grants must
  be renewed).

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
`edge` build (and on macOS already carries a valid strict signature with
identifier `ai.instrukt.cli` and authority `InstruktAI Local Code Signing`),
the installer says so and changes nothing; when a newer green `main` revision
has refreshed `edge` (or an existing matching macOS binary lacks that stable
signature), re-running replaces the older binary atomically. A failed upgrade
leaves the previous binary in place.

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

### UC-RI7: An operator installs or updates instrukt on macOS with a stable code identity

```gherkin
Given an operator's macOS computer installs or updates a live instrukt release binary unattended
When the first verified binary is installed and later replaced by a different verified build
Then both installed binaries carry a strict valid signature with identifier `ai.instrukt.cli` and the same machine-local signing authority fingerprint
And each installation reports the signing authority fingerprint and whether it was created or reused
But when signing or signature verification fails
Then the previously active binary remains untouched and the failure is reported
```

<!-- planned:numbered-release-per-platform -->
### UC-RI8: A macOS developer installs when the newest stable release has only Linux builds

```gherkin
Given a developer on a supported macOS computer
And the newest published stable release carries only Linux builds while an earlier published stable release carries a verified macOS build
When they run instrukt's release installer without pinning a version
Then the newest stable release carrying a macOS build is downloaded, verified against its checksums, and installed
And the reported version and skill command name that installed release
When they run the installer explicitly pinning the Linux-only release version
Then it refuses, naming that release and macOS target, and leaves their installed binary unchanged
```
<!-- /planned:numbered-release-per-platform -->

## Known caveats

- Checksums prove integrity against the release, not authorship: trust rests
  on the GitHub release served over HTTPS.

- The installer does not remove instrukt; deleting the binary does.

## See Also

- [project/instrukt/spec/domain/distribution](../../domain/distribution.md)

- [project/instrukt/spec/feature/distribution/agent-skill](agent-skill.md)

- [project/instrukt/design/architecture/overview](../../../design/architecture/overview.md)
