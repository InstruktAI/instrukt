---
description: The company bounded context — a company's people talk to its agent in the channels they already use; connectors, the conversations they carry, who is answered, the answers posted back, and the speaker of each turn.
---

# Company — Spec

## What it is

The company context lets a company's people talk to the company's agent where
they already talk. It owns the
connectors that carry addressed messages in and explicit replies and direct
outreach out, canonical speaker email framing in conversation envelopes,
reachable target discovery (`instrukt company targets`), direct outreach
(`instrukt company message`), curated working status (`instrukt company status`),
the conversations those messages belong to (each bound to one agent session in
the company's home), the decision of who is answered, and fail-closed active-turn
speaker resolution and live turn reconciliation over the runtime adapter's
`read_state`. Per-company OS and filesystem isolation is provided at the host-box
virtualization layer by running one isolated Linux guest per company
(`project/instrukt/design/architecture/company-hosting`), each running an ordinary
single-company `instrukt` installation. It keeps its authoritative binding,
delivery, and post-effect posting-receipt state in the conversation tables of
the state database and its ephemeral curated turn status under
`state/company-turn-status/`, executing outbound replies and direct outreach
directly through the connector without a pre-effect local outbox
(`sdlc/policy/state-storage`). It does
not own the company home and its settings (configuration), the runtime adapter
boundary (runtime), keyed start orchestration and `instrukt run` process
hosting (runner), or the state database's file and migrations (work).

<!-- planned-change:company-trusted-pr-auto-integration -->
It also records each knowledge proposal: a commit a conversation session
makes in its company's repository, in a turn whose speaker the connector
recorded as an administrator of the company. From those records and the
repository it answers whether a head is an admitted proposal, so an
administrator's change to the company's knowledge is carried to review and
integration with no person moving it, while every other change waits for a
person.
<!-- change:company-trusted-pr-auto-integration -->
It also records each knowledge proposal: a commit a conversation session
makes in its company's repository, in a turn whose speaker the connector
recorded as an administrator of the company. From those records, the
repository, and the caller's admission source it answers whether a head is an
admitted proposal, so both an administrator's conversation-session change and
a trusted human GitHub author's knowledge-only pull request
(`project/instrukt/spec/feature/runner/pull-request-review`) are carried to
integration with no person merging them, while every other change waits for a
person.
<!-- /planned-change:company-trusted-pr-auto-integration -->

## Canonical fields

### Cold-dialogue membership and hosted stores

Company publishes a read-only cold-dialogue membership snapshot through a
runner-declared interface implemented here and wired by the CLI. It identifies
the exact company home and native session/input identities bound to addressed
human requests, including retained conversation generations, with a membership
revision. It distinguishes confirmed membership, confirmed non-membership and
unavailable evidence. A retired generation does not lose its membership merely
because the current binding moved. The answer carries no surrounding channel
history or authority to interpret runtime message provenance.

The host catalog publishes locally accessible hosted company identities and
their confined Instrukt home locations on the current host, opened read-only
(`Opening::Quiet`) through the same composition boundary. It uses the
company-home contract, not filesystem searches for arbitrary database files.
Independently hosted Linux guests
(`project/instrukt/design/architecture/company-hosting`) hold their own
`state/history.db` inside each guest and are searched locally inside that guest;
the host catalog does not traverse remote runtime peer links to read unmounted
guests. Runner
owns the history files within that location and the read-only attributed host
search under `project/instrukt/spec/feature/runner/history`; the catalog grants
no host-side upgrade, migration or mutation, and both the membership snapshot
and hosted-home reads refuse behind stores or older company documents rather
than converting them.

Company membership selects which bound runtime dialogue history can admit;
it neither selects a retention inventory nor redefines native project
discovery. Company consumers obtain these facts through this published
snapshot, rather than opening conversation tables. This boundary follows
`sdlc/policy/domain-ownership`.

### Aggregates

#### Conversation binding

- **Root entity:** One conversation's or company-scoped connector's binding to
  its agent session.
- **Contains:** Company, connector name and conversation binding key (the
  connector's conversation identity under `session_scope: conversation`, or the
  shared company binding under `session_scope: company`); the connector's
  assigned role and session scope; the session's runtime identity; any pending
  one-time rollover flag; accepted messages awaiting delivery or completion
  with their senders and live turn correlation; post-effect connector posting
  receipts; and optional curated working status for the
  active addressed turn.
- **Invariants:**
  - Under `session_scope: conversation`, one conversation has one session and
    one session serves one conversation; under `session_scope: company`, one
    shared standing session serves all admitted conversations of
    `(company, connector)` serially, tagging each incoming turn with its
    conversation identity, place context, thread and speaker.
  - Explicit frontstage is the sole outbound contract: raw model output and
    runtime transcripts are never scraped or posted; only explicit replies sent
    directly via `instrukt company reply`, direct outreach sent directly via
    `instrukt company message`, and curated working status set via
    `instrukt company status` reach members. `instrukt company reply` stays
    dedicated to conversations the session's binding already admits and never
    starts a conversation; `instrukt company message` sends ordinary agent
    posts directly through the connector to verified reachable targets within
    the calling session's own `(company, connector)` without creating phantom
    `connected_conversations` bindings or persisting local outbox rows.
  - Both opening launches and follow-up sends persist their deterministic input
    command identity before runtime execution so every turn, Turn 1 included,
    correlates identically against live runtime observations without clearing
    active-turn correlation when an explicit reply is posted mid-turn.
  - Active-turn speaker resolution is fail-closed with three outcomes over
    `runtime`'s `read_state` (active turn identity plus neutral closed opening
    input) and a lock-free WAL snapshot of the state database
    (`project/instrukt/spec/feature/company/conversations`,
    `project/instrukt/spec/feature/runner/mcp-access`):
    1. *Verified active addressed turn:* present, active session (`running` or
       `needs-input`) whose live turn input identity matches an in-flight
       addressed message on this active binding returns that message's recorded
       member speaker, surviving restarts and remaining intact after explicit
       replies.
    2. *Fail-closed refusal:* any observation or store error, any non-present
       or non-active state (`input-ready`, `failed`, or `gone`), absent active
       turn or input identity, unavailable opening input, mismatched addressed
       turn, unknown input whose opening text carries a company member envelope,
       or any retired conversation generation (`runtime_generations`) refuses
       with a company-owned `SpeakerError` rather than falling back to a service
       login.
    3. *Confirmed direct operator / technical-owner turn:* confirmed active
       turn (`running` or `needs-input`) on the active generation whose input
       identity matches no company-delivered message and whose available opening
       text carries no company member envelope yields no addressed member
       speaker (never inheriting any prior member's identity, admin privilege,
       or credentials, and refused by `instrukt company status`).
  - Live turn completion and failure reconcile against `runtime`'s bounded
    recent turn history using neutral input identity so an overtaken turn is
    not lost between polls, keeping pre-start preparing/queued turns in flight
    until their own run reaches terminal completion or failure, using the
    post-effect posting receipts recorded in `state/instrukt.db` by direct
    `instrukt company reply` calls.
  - Bounded failed-turn retries and terminal completion without an explicit
    reply atomically settle the message with one standard member-facing error
    reply, retain the real failure cause on company's status surface, and
    raise one per-message operator anomaly through
    `project/instrukt/spec/feature/runner/anomaly-notification`
    (`project/instrukt/spec/feature/company/conversations`).
  - `instrukt company status` is admitted under the `company-reply` capability
    action (`project/instrukt/spec/feature/configuration/roles-and-capabilities`),
    requires Outcome 1 (refusing Outcome 2 and Outcome 3), defaults to and
    restricts to the bound conversation under `session_scope: conversation`,
    and under `session_scope: company` requires an admitted `--conversation`
    matching the currently active addressed turn's conversation.
  - Pre-upgrade bindings flagged for explicit-frontstage rollover adopt a fresh
    generation carrying the freshly rendered explicit-frontstage opening brief —
    either on demand when unanswered or newly arrived work is present via
    runner's present-idle rollover contract once no turn is actively running, or
    on terminal-presence (`Absent`/`Archived`) succession — clearing the
    rollover flag atomically once the successor generation is adopted and
    leaving the prior thread as history
    (`project/instrukt/spec/feature/work/state-database`).
- **Identifier:** Company, connector name and conversation identity (or shared
  company binding).
- **Lifecycle:** The first addressed message from an admitted sender starts the
  session by key; later ones wake it. The binding outlives a settled thread and
  ends with nothing instrukt does. Its contract is
  `project/instrukt/spec/feature/company/conversations`.

#### Connector

- **Root entity:** One company's named connector declaration of a registered
  kind.
- **Contains:** Its declared name, its registered kind (defaulting to the name
  when omitted), its role (default `company-agent`), its admission policy
  (`members` or `admins_only`), its session scope (`conversation` or `company`),
  its kind-specific settings, and its connection state.
- **Invariants:** A connector carries messages for the one company home that
  declares it; one company home may declare multiple named connectors of the
  same kind with isolated identities and provider rate limits. Explicit
  frontstage is unconditional across all connectors. What it supplies for each
  addressed message, and what it does with an answer or curated working status,
  is the connector contract of
  `project/instrukt/spec/feature/company/conversations`; which messages count
  as addressed, who counts as the company's own and how an answer is rendered
  are its kind's own contract.
- **Identifier:** Company and declared connector name.
- **Lifecycle:** Declared in the company home under `connectors.<name>`; hosted
  while `instrukt run` runs; ends when the declaration is removed.

#### Company host

- **Root entity:** One company's hosting environment under
  `project/instrukt/design/architecture/company-hosting`: a dedicated isolated
  Linux guest on a host box (running its own single-company `instrukt`, local
  NATS, runtime, agent programs, and native Docker) or a single-host company
  home on a shared machine.
- **Invariants:** Company hosting stays independent of any specific runtime's
  internal storage format; an isolated company guest keeps its irreplaceable
  `~/.instrukt/`, runtime data, and provider logins self-contained inside that
  guest so moving the company to another host box preserves them without
  splitting shared host databases.
- **Identifier:** Company name.
- **Lifecycle:** Provisioned as one isolated Linux guest on a host box and
  migrated between host boxes under
  `project/instrukt/design/architecture/company-hosting`.

#### Knowledge proposal

- **Root entity:** One commit a company's conversation session made in that
  company's repository, in a turn whose speaker the connector recorded as an
  administrator of the company, or whose speaker could not be established.
- **Contains:** The commit; the branch it was made on; the connector, the
  conversation and the session; the speaker, by the provider identity and the
  name the connector supplied, and whether the turn was in a direct message;
  when it was recorded. An unestablished entry holds the cause in place of the
  speaker.
- **Invariants:**
  - A proposal is recorded only by this context's recording, once the commit
    is made, from the speaker of the session's turn in progress, through the
    speaker lookup every speaker decision of this context uses. No commit
    message, procedure text or anything the agent writes makes a commit a
    proposal.
  - An administrator is admitted in a direct message and in a channel alike.
  - A commit in a turn whose speaker is no administrator, or in a session
    bound to no conversation of the company, is not recorded and is no
    proposal; the proposal store is not opened for it.
  - When the speaker lookup answers with an error because the runtime or the
    state database does not answer, it is asked again for up to five seconds;
    an error that remains records the commit as unestablished, with the error
    as its cause. An unestablished entry admits nothing.
  - When the proposal store cannot be opened or written, the recording writes
    its cause to the commit's standard error and records nothing; the commit
    is unrecorded and waits for a person. A failure of this local store is a
    defect of the part, not an outage.
<!-- planned-change:company-trusted-pr-auto-integration -->
  - A head is an admitted proposal only when every commit it adds to the
    company's canonical branch is a proposal, and the paths it changes are
    only the company's knowledge as publication classifies it (Knowledge
    source classification, below) and the root `AGENTS.md` rendered from
    it. One commit or one path
    outside that leaves the whole head waiting for a person.
<!-- change:company-trusted-pr-auto-integration -->
  - Every admitted proposal adds at least one commit to the company's
    remote-tracking canonical branch and changes only the company's knowledge
    as publication classifies it (Knowledge source classification, below) and
    the root `AGENTS.md` rendered from it. One path outside that leaves the
    whole head waiting for a person.
  - Admission depends on the caller's declared proposal source:
    - **Recorded local proposal** (used for automatic pull-request opening and
      for pull requests opened by a configured App bot): every commit the head
      adds to the remote-tracking canonical branch must be a recorded knowledge
      proposal; one unrecorded or unestablished commit leaves the head waiting
      for a person, and an unreadable or unmigrated legacy proposal store fails
      closed.
    - **Trusted human pull request** (used only for open, non-draft,
      in-repository pull requests authored by a trusted human GitHub author as
      runner establishes under
      `project/instrukt/spec/feature/runner/pull-request-review`): the head is
      admitted on its non-empty diff against the remote-tracking canonical
      branch and the strict company-knowledge path guard without requiring
      local `post-commit` proposal records.
<!-- /planned-change:company-trusted-pr-auto-integration -->
- **Identifier:** Company and commit.
- **Lifecycle:** Recorded by this context's recording operation, which the
  repository's `post-commit` hook run invokes
  (`project/instrukt/spec/domain/repository`). Retired by a later recording
  once its commit is contained in the remote-tracking canonical branch, or no
  local branch, remote-tracking branch or worktree's `HEAD` holds it. A commit
  not yet pushed therefore stays current for as long as a branch or worktree
  carries it.
### Knowledge source classification

<!-- planned-change:company-trusted-pr-auto-integration -->
The proposal admission core consumes publication's ordinary company source
classification and separately retains its explicit rendered root entrypoint
case. The source-format input covers company-owned project taxonomy sources,
project index and optional schema; it admits neither base release-data edits
nor arbitrary generated/configuration/runtime paths. Existing company identity,
recorded speaker/admin, proposal evidence and whole-head invariants apply.
<!-- change:company-trusted-pr-auto-integration -->
The proposal admission core consumes publication's ordinary company source
classification and separately retains its explicit rendered root entrypoint
case. The source-format input covers company-owned project taxonomy sources,
project index and optional schema; it admits neither base release-data edits
nor arbitrary generated/configuration/runtime paths. Company identity,
source-appropriate authorship (recorded speaker/admin for local proposals or
runner-established trusted human GitHub author for direct pull requests), and
whole-head path invariants apply.
<!-- /planned-change:company-trusted-pr-auto-integration -->

## Ubiquitous language

**Connector**
: One company home's named channel connection, declared under
  `connectors.<name>`. It uses a registered connector kind to carry addressed
  messages in and answers out, and implements the connector interface this
  context defines.

**Connector kind**
: A registered channel provider (such as `slack`), selected by a connector's
  `kind` field or by its map key under `connectors:` when `kind` is omitted.
  Each kind declares the provider settings its entry takes.

**Conversation**
: A person talking to a company's agent in one place of a connected channel,
  bound to exactly one agent session in the company's home.

**Addressed message**
: A message its connector's contract counts as meant for the agent; it starts
  one turn.

**Speaker**
: The company member whose addressed message started a conversation session's
  current turn.

**Curated turn status**
: An optional short, agent-authored progress line set via
  `instrukt company status` for the currently active addressed turn, replacing
  the default working indicator until overwritten or the turn ends.

**Company host**
: One company's hosting environment — an isolated Linux guest on a host box
  running its own single-company `instrukt` installation
  (`project/instrukt/design/architecture/company-hosting`), or a company home on
  a shared host.

**Knowledge proposal**
: A commit a company's conversation session made in its company's
  repository, in a turn whose speaker the connector recorded as an
  administrator of the company.

**Admitted proposal**
<!-- planned-change:company-trusted-pr-auto-integration -->
: A head every commit of which, added to the company's canonical branch, is a
  knowledge proposal, and whose changed paths are only the company's
  knowledge as its owners define it and the root `AGENTS.md` rendered from
  it. Only an admitted proposal is carried to review and integration with no
  person moving it.
<!-- change:company-trusted-pr-auto-integration -->
: A head that adds at least one commit to the company's remote-tracking
  canonical branch, whose changed paths are only the company's knowledge as
  publication classifies it and the root `AGENTS.md` rendered from it, and
  that satisfies its admission source — either every added commit is a
  recorded knowledge proposal (required for automatic pull-request opening
  and bot-authored pull requests) or the head belongs to an open, non-draft,
  in-repository pull request from a trusted human GitHub author
  (`project/instrukt/spec/feature/runner/pull-request-review`). Only an
  admitted proposal enters automated proposal handoff to integration.
<!-- /planned-change:company-trusted-pr-auto-integration -->

## Ownership boundary

- **Owns:** connectors and their hosting; the provider-neutral connector
  interface (including context email enrichment, reachable target discovery,
  and outreach target resolution); conversation bindings, canonical speaker
  email envelope framing, per-message turn delivery and live turn-completion
  reconciliation over `runtime`'s `read_state`, who is answered, the fixed
  reply to someone who is not, bounded failed-turn retry exhaustion, explicit
  direct explicit replies (`instrukt company reply`), reachable target
  discovery (`instrukt company targets`), direct outreach
  (`instrukt company message`), direct connector posting (including terminal
  error replies), curated working status (`instrukt company status`),
  fail-closed active-turn speaker resolution and its `SpeakerError` type,
  the meaning and
  writes of the conversation tables of
  `project/instrukt/spec/feature/work/state-database`, and curated turn status
  files (`state/company-turn-status/`).
- **Does not own:** company homes, members, secrets and the `connectors:` map's
  validation, owned by configuration; the vendor-neutral runtime adapter
  boundary and concrete runtime adapters, owned by runtime
  (`project/instrukt/spec/domain/runtime`); keyed start and present-idle
  rollover orchestration, `instrukt run` process hosting, and assignment
  resolution, owned by runner; which MCP declarations a caller sees and the
  login a call carries, owned by runner
  (`project/instrukt/spec/feature/runner/mcp-access`); the state database's
  file, migrations and writer rules, owned by work.
- **Published contracts:**
  - The connector interface (`instrukt-connector`): every connector implements
    it, and the conversation core reaches a channel only through it. Alongside
    message intake, admission, context capture (carrying optional canonical
    `email` on both admitted senders and accompanying earlier messages),
    posting, private direct messages, and status, the interface defines
    provider-neutral target discovery (`list_targets`, returning reachable
    channels with opaque `id`, display `name`, optional parent `group` for
    hierarchical messaging platforms, canonical `#`-prefixed `--to` `address`,
    and privacy flag, plus full workspace members with `id`, `name`, optional
    canonical `email`, and `is_admin`) and target resolution (`resolve_target`,
    translating a parsed `TargetSpec` — canonical `Email`, `#`-prefixed
    `Channel` path including hierarchical names, or opaque `Conversation`
    fallback — into a verified reachable `ResolvedTarget` whose opaque
    `conversation` is accepted by `Connector::answer`, or a typed `TargetError`
    distinguishing `NotFound`, `Ambiguous`, and `Provider` failures). Provider
    details stay strictly inside each connector crate (`sdlc/principle/design-fundamentals`, DIP).
  - Each connector kind's declaration: the fields its `connectors.<kind>` entry
    takes, published as data, against which configuration validates a company
    home (`project/instrukt/spec/domain/configuration`), together with the kind's
    setup at its provider, which `instrukt config schema` shows
    (`project/instrukt/spec/feature/configuration/configuration-editing`).
  - The hosting the runner declares and this context implements: opening and
    supervising the connections, running the company relay pass over connector
    intake and live `read_state` polling of in-flight addressed turns (posting
    terminal error replies directly through the connector when retries exhaust
    or a turn finishes idle without replying), reporting whether retained work
    is outstanding, the relay's state, and the conversations section of
    `instrukt events status`.
  - The conversation assignment lookup, which the runner's assignment
    resolution takes beside work's own, returning the connector's recorded role
    and company home. It recognises a conversation's session from the
    runner's binding of the conversation's key, which the runner records with
    the session's fixed native thread before the session starts, so a
    conversation session is recognised from its first command.
  - The direct explicit reply operation (`instrukt company reply`), which
    verifies an active company conversation binding via lock-free WAL read,
    checks that the target conversation is admitted on that
    `(company, connector)`, resolves active-turn correlation via `runtime`'s
    live `read_state` (failing closed on live observation error, and
    restricting addressed-turn linkage under `session_scope: company` to the
    active addressed turn's own conversation), opens that binding's declared
    `(company, connector)`, splits verbatim text to the connector's declared
    message limit, posts ordered pieces directly through `Connector::answer`
    outside any database lock (returning provider errors directly without
    persisting pre-effect outbox rows), and strictly after all pieces succeed
    commits a short local post-effect settlement write to `state/instrukt.db`
    recording the posting receipts and settling the addressed turn while
    keeping active-turn speaker correlation intact.
  - The curated turn status operation (`instrukt company status`), admitted
    under `company-reply`, which verifies an active addressed turn (Outcome 1)
    and target conversation binding (under `session_scope: company`, matching
    the active addressed turn's conversation), and atomically writes the
    validated progress line to `state/company-turn-status/<binding-digest>.json`
    without acquiring any database or writer lock.
  - The reachable target discovery operation (`instrukt company targets`),
    admitted under `company-reply`, which verifies an active company
    conversation binding via lock-free WAL snapshot, opens that binding's
    declared `(company, connector)` with company-scoped secrets through the
    registered connector kind, calls `Connector::list_targets`, and outputs
    reachable channels (with canonical `#`-prefixed `--to` addresses, optional
    group labels, and opaque IDs) and full workspace members (with canonical
    email addresses) without writing local state or acquiring `state/writer.lock`.
  - The direct outreach operation (`instrukt company message`), admitted under
    `company-reply`, which verifies an active company conversation binding via
    lock-free WAL snapshot, opens that binding's declared `(company, connector)`,
    parses and verifies `--to` via `Connector::resolve_target` (failing closed
    naming the unresolved target with nothing posted), splits verbatim text to
    the connector's declared message limit, and posts ordered pieces directly
    through `Connector::answer` without acquiring `state/writer.lock`, without
    persisting local outbox rows, without settling the calling session's active
    addressed turn, and without creating phantom `connected_conversations`
    bindings.
  - The fail-closed speaker lookup: a function of this context returning a
    company-owned `SpeakerError` (mapped by each consumer seam, such as MCP
    access), called by the CLI for `instrukt mcp`, admin-DM `instrukt config`,
    `post-commit` knowledge proposals, and `instrukt company status`, reading
    `state/instrukt.db` lock-free via WAL snapshot and correlating against
    `runtime`'s live `read_state`.
  Other contexts obtain conversation facts only through these; none reads the
  conversation tables or reply/status stores directly.
- **Allowed dependencies:** runtime supplies the vendor-neutral
  `RuntimeAdapter` trait (live `read_state` with structured active/recent turn
  correlation and neutral opening-input data, plus idempotent start and send
  primitives) through `instrukt-runtime`, without importing any concrete
  adapter crate; runner supplies keyed start and present-idle rollover
  orchestration, identity envelopes, and the state database handle the
  conversation core writes through; configuration supplies company homes with
  their settings, members and resolved secrets, and the declared connectors;
  work supplies the state database's file, writer lock and migrations. These
  relationships are specified in the context map position below.
- **Implementation roots:** `instrukt-company` (the conversation core, direct
  outbound replies and outreach, curated status, and connector host),
  `instrukt-connector` (the connector interface and the declaration data),
  `instrukt-connector-slack` (the Slack connector). Their place among the
  crates is `project/instrukt/design/architecture/overview`.

Knowledge proposals extend this boundary:

- **Owns:** which commits are knowledge proposals, and the unestablished
  entries; the admission rule; the recording, with its retry bound, its
  failure behaviour and its retirement; the proposal store with its bound and
  its condition.
- **Does not own:** what the company's knowledge is (configuration and
  publication, as cited in the invariants); the hook run at a commit
  (repository); reporting to the operator, opening a proposal's pull request
  and handing an approved one to the integrator
  (`project/instrukt/spec/domain/runner`); the review and its evidence
  (runner and work); the candidate (workflow and its integrator).
- **Published contracts:**
  - The proposal recording operation, which the `post-commit` hook run
    invokes through an interface core declares and the CLI wires. It never
    refuses or fails the commit. A recording writes the commit's atomic JSON
    file under `<company>/.instrukt/proposals/<commit_sha>.json` first, then
    computes which standing commit files the retirement rule retires and
    unlinks them lock-free.
  - The proposal lookups, declared by runner, implemented by this context and
    wired by the CLI, as the conversation assignment lookup is:
<!-- planned-change:company-trusted-pr-auto-integration -->
    - whether a head is an admitted proposal;
<!-- change:company-trusted-pr-auto-integration -->
    - whether a head is an admitted proposal for the caller's declared
      admission source (recorded local proposal or runner-established trusted
      human GitHub pull request);
<!-- /planned-change:company-trusted-pr-auto-integration -->
    - the unestablished entries whose commit a remote-tracking branch holds,
      with their causes;
    - the store's condition: usable, unreadable, legacy database present
      (directing to `instrukt install`), or unwritable;
    - upgrade-boundary discovery and migration of a legacy
      `knowledge-proposals.db` into per-commit JSON files.
    Read lookups inspect `.instrukt/proposals/*.json` lock-free and never
    migrate or write the store; an unmigrated legacy `knowledge-proposals.db`
    or corrupt JSON file fails closed.
- **State:**

  | Store | Nature | Owner | Loss cost | Medium and write isolation | Scope, bound and retirement |
  | --- | --- | --- | --- | --- | --- |
  | `state/company-turn-status/<binding-digest>.json` | Authoritative latest curated working status for one active addressed turn (`session`, `input_id`, `company`, `connector`, `conversation`, validated non-empty bounded single-line `text`, and `updated_at`), where `<binding-digest>` is the lowercase hexadecimal SHA-256 of `<company>\0<connector>\0<binding_conversation>`. | This context; single writer is `instrukt company status`. | Low: working indicator degrades to the default calm line. | Bounded single-record atomic JSON file written whole with owner-only permissions, symlink refusal, and zero database or writer lock. Background company relay reads lock-free without mutating or unlinking the file, ignores entries whose `(session, input_id)` do not match the active turn, and warns and falls back to the default calm line on malformed or unknown-schema JSON. | Per home (`INSTRUKT_HOME`), excluded from home backup (`project/instrukt/spec/feature/runner/home-backup`). Bounded to at most one small file per conversation binding, overwritten in place by later status updates. |
  | Conversation tables in `state/instrukt.db` and connector read-back store (`state/connector-read-back.sqlite`) | Authoritative conversation bindings, addressed-message speaker and live turn correlation, post-effect connector posting receipts, and read-back windows (`project/instrukt/spec/feature/work/state-database`). | This context (meaning and writes); work owns `state/instrukt.db`'s file, `state/writer.lock`, and migrations. | Lost bindings, in-flight turn tracking, and posting receipts; must be preserved. | Shared SQLite WAL state database written by the background company relay and by short post-effect settlement in `instrukt company reply` under `state/writer.lock` strictly outside external network I/O (with read-back state in its own SQLite store). Read-only and non-settling synchronous callers (`instrukt mcp`, admin-DM `instrukt config`, `post-commit` proposals, `instrukt company status`, `instrukt company targets`, `instrukt company message`) read lock-free via WAL snapshot and never acquire `state/writer.lock`. | Per home (`INSTRUKT_HOME`), covered by home backup (`project/instrukt/spec/feature/runner/home-backup`). |
  | `.instrukt/proposals/<commit_sha>.json` in the company's home, kept out of the repository by the home's ignore lines | Authoritative: who asked for each recorded commit, learned only while the turn is in progress. | This context; written only by its recording operation (and legacy upgrade migration). | Lost intent, failing closed: an administrator's pending proposal is no longer admitted and waits for a person. | Lock-free per-commit atomic JSON files written whole beside their previous version and renamed into place with owner-only permissions (`0600` files in `0700` directory) and symlink refusal — zero SQLite database, lock file, or schema migration. Concurrent committing sessions produce distinct commit SHAs and never contend on a shared file or lock. | The company's home, self-contained and isolated from host `state/instrukt.db` so it moves cleanly with the company guest's backup (`project/instrukt/design/architecture/company-hosting`). Bounded by the recorded commits a local branch, remote-tracking branch or worktree's `HEAD` still holds and the remote-tracking canonical branch does not contain, retired by unlinking under the Lifecycle rule above. Any legacy `.instrukt/knowledge-proposals.db` from an earlier release is migrated to flat JSON files and removed at the backup-first upgrade boundary (`instrukt install`, `project/instrukt/spec/feature/runner/module-installation`); an unreadable file or unmigrated legacy database fails closed and is left as found, since nothing rebuilds it. |

- **Allowed dependencies:** runtime supplies live `read_state` with structured
  active/recent turn correlation and neutral closed opening-input data for
  speaker lookup; the repository's own git answers refs and containment.

## Event subjects and origins

The company context emits no events.

## Use cases

- **Conversations** — [project/instrukt/spec/feature/company/conversations](../feature/company/conversations.md)
  — ask a company's agent where the team talks, be answered there by the one session that knows the conversation.
- **Slack connector** — [project/instrukt/spec/feature/company/slack-connector](../feature/company/slack-connector.md)
  — connect a company's Slack workspace without a public address; only a tag reaches the agent.
- **MCP access** — [project/instrukt/spec/feature/runner/mcp-access](../feature/runner/mcp-access.md)
  — a call carries the login of the person being answered; this context supplies who that person is.

## Governing designs and decisions

- [project/instrukt/design/architecture/company-hosting](../../design/architecture/company-hosting.md) — uniform host-box to per-company Linux guest isolation and migration topology.
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md) — why each company is isolated in its own full Linux guest rather than host-orchestrated thin Docker containers.

## Context map position

- **Runtime** — customer / supplier: runtime supplies live `read_state` with
  structured active/recent turn correlation and neutral closed opening-input
  data for fail-closed active-speaker resolution and live turn tracking, plus
  idempotent start and send primitives (`project/instrukt/spec/domain/runtime`).
- **Runner** — customer / supplier, both ways: runner supplies keyed start and
  present-idle rollover orchestration, identity envelopes and the state
  database handle; this context supplies the hosting and the conversation
  assignment lookup that runner declares, the fail-closed speaker lookup that
  MCP access uses, and the direct messages to one person that MCP sign-in sends
  through a connector.
- **Configuration** — customer / supplier: configuration supplies company
  homes, their members, resolved secrets and declared connectors. Published
  language: this context's connector declarations, which configuration
  validates against.
- **Work** — customer / supplier: work supplies the state database's file,
  writer lock and migrations.
- **Repository** — customer / supplier: this context supplies the proposal
  recording operation the `post-commit` hook run invokes.
- **Runner** (knowledge proposals) — customer / supplier: runner declares the
  proposal lookups and this context implements them; what reaches the
  operator and what is carried to review and integration are the runner's.
- **Channel providers** — anti-corruption layer: each connector translates its
  provider's messages into conversation turns and answers back, at the
  connector interface.

## Known caveats

- Slack is the one connector. Other channels and help desks are outside instrukt.
