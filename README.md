<p align="center">
  <img src="assets/logo.png" alt="instrukt logo" width="120">
</p>

<h1 align="center">instrukt</h1>

<p align="center"><strong>Context engineering for AI agents: the documentation in your git repositories instructs them, and instrukt runs the work it describes.</strong></p>

instrukt is one Rust binary. It makes the documentation in your git repositories the way AI agents are instructed: a small set of rules is always loaded, and everything else is one line that an agent expands when a task calls for it. When you switch more on, instrukt also runs the work those documents describe. That covers software delivery with independent review, agents that react to events from outside systems, and a workspace where a company's team talks to its agents in the chat it already uses. It starts with nothing but git.

In this README, "you" are the developer or administrator who installs and runs instrukt. People who only talk to an agent in chat are called team members.

- **Judging instrukt for a business?** Read [What you get](#what-you-get), then [A company on its own computer](#a-company-on-its-own-computer) and [It keeps itself running](#it-keeps-itself-running).
- **Adopting it in a repository?** Read [Context delivery](#context-delivery), then [Install](#install).

```mermaid
flowchart TB
  docs["Documentation in your git repositories<br/>rules, procedures, specs, company knowledge"]
  subgraph bin["instrukt, one binary"]
    direction TB
    core["Context delivery<br/>always on, needs only files and git"]
    sdlc["Software delivery<br/>on per project"]
    events["Events and standing agents<br/>on once an agent runtime is configured"]
    company["Company conversations<br/>on once a company declares a chat connector"]
    core --> sdlc --> events --> company
  end
  subgraph adapters["At the edges"]
    direction TB
    rt["Agent runtime"]
    chat["Team chat"]
    gh["GitHub"]
    models["Models"]
  end
  docs --> core
  bin --> adapters
```

```sh
curl -fsSL https://github.com/InstruktAI/instrukt/releases/download/edge/install.sh | sh -s -- --channel edge
instrukt status
```

That installs the binary and shows what instrukt sees on this computer. [Install](#install) has the rest.

[![Rust 2024 · MSRV 1.94.1](https://img.shields.io/badge/rust-2024%20%7C%20MSRV%201.94.1-orange.svg)](Cargo.toml)
[![License: FSL-1.1-ALv2](https://img.shields.io/badge/license-FSL--1.1--ALv2-blue.svg)](LICENSE.md)
[![unsafe forbidden](https://img.shields.io/badge/unsafe__code-forbid-brightgreen.svg)](Cargo.toml)

---

## Why instrukt

Every team that gets serious about coding agents ends up with the same file. `AGENTS.md` starts as ten helpful lines and grows into two thousand. Every agent reads all of it on every prompt, most of it has nothing to do with the task at hand, the agent program's size limit silently cuts off the end, and nobody remembers which half is still true. Add a second agent CLI and you maintain two copies.

The process side goes the same way. The engineering workflow lives in a prompt someone pasted, review rigor is a habit, and automation turns into scripts or webhook glue that only its author understands.

A frontier model already knows how to write code. What it cannot know is what is true on your machine, in your codebase and in your business. instrukt keeps that knowledge in git, as documentation you review like code, and gives an agent the exact piece a task needs at the moment it needs it.

The design in one line: mechanisms in Rust, doctrine in git, adapters at the edges. Doctrine is the documentation agents work from. The binary does the mechanical work. The agent runtime, the chat platform, the code-graph engine and the models sit behind adapters.

---

## What you get

Each line links to the section that explains it.

| | What it does |
|---|---|
| **[Context delivery](#context-delivery)** | |
| Docs on demand | An agent starts with a few rules in full and a one-line index of everything else, and fetches a document when its task matches. |
| Compression | The always-loaded rules are stored in a dense form with byte limits enforced; the full text stays one command away. |
| Doctrine as repositories | You adopt a body of knowledge by cloning the repository that publishes it. One source feeds every agent CLI on the computer. |
| Knowledge as plugins | A domain's or a company's knowledge is also published as a skill for agents that run without instrukt. |
| **[Documentation leads the code](#documentation-leads-the-code)** | |
| Pending documentation | Intended behavior is written before the build and kept apart from the current contract until it is delivered. |
| Use cases bound to tests | Coverage is counted against the use cases in the specs, and each use case traces to the tests and code behind it. |
| **[Software delivery](#software-delivery)** | |
| A lifecycle in plain documents | Work moves from request to `main` through roles and stations described in Markdown, sized to the work. |
| Rules the software enforces | One writer at a time, independent review of the exact commit, approvals that only a person can give. |
| People in the loop | A person approves what gets built, can step into any session, and can co-review on GitHub. |
| **[Events and standing agents](#events-and-standing-agents)** | |
| Reactions to outside systems | A signed webhook or an observed change wakes a continuing agent that follows a procedure you wrote. |
| Prepared tasks | Prepared work runs once when eligible, at a set time, or on a recurring schedule, waking the conversation that prepared it. |
| **[A company on its own computer](#a-company-on-its-own-computer)** | |
| Agents in the team chat | Team members write or speak to the company's agents in Slack or Microsoft Teams. |
| Each person's own login | The agent calls the company's software as the person who asked, with that person's permissions. |
| Separation between companies | Each company has its own repository, settings, secrets, sessions and, on a shared host, its own Linux guest. |
| **[It keeps itself running](#it-keeps-itself-running)** | |
| Self-update | Each computer installs compatible releases itself and holds a breaking one until it has been handled. |
| Backup and restore | An encrypted backup leaves the computer every night, and restore is guarded. |
| Failures reach someone | A failure that no session is waiting on is sent to an administrator. |
| Evidence | Every governed action is recorded with the model and the documentation version in force. |
| **[Adapters](#adapters)** | The agent runtime, chat connector, models, code-graph engine and backup storage are replaceable. |

---

## Context delivery

A snippet is one Markdown document with an id, such as `sdlc/procedure/blast-radius-discovery`. instrukt publishes snippets from git and decides which of them an agent sees at startup.

```mermaid
flowchart LR
  A["A snippet in docs/"] -- "every commit" --> D["AGENTS.md in the repository,<br/>rendered by the pre-commit hook"]
  A -- "a commit on main" --> B["git hook runs instrukt sync"]
  B --> C["Published copy in ~/.instrukt/docs"]
  B --> H["Each agent CLI's global file"]
  D --> E["Agent starts with a few rules in full<br/>and a one-line index of the rest"]
  H --> E
  E -- "its task matches a line" --> F["instrukt docs get"]
  C --> F
  F --> G["The full document,<br/>with its required reading"]
```

### Adopt a repository

```console
$ cd my-project
$ instrukt init
```

`init` adopts a git repository without overwriting your files or making a commit:

```text
my-project/
├── AGENTS.md             # generated from docs/project/index.yaml from here on, and committed
├── instrukt.yaml         # the project's settings
├── docs/project/
│   └── index.yaml        # which snippets load in full, and which as one line
└── .instrukt/schemas/    # JSON Schemas for your editor (git-ignored)
```

It adds its own marked section to your git hooks and leaves existing hooks alone. A hand-written `AGENTS.md` is kept as an exact copy at `.instrukt/adopted/AGENTS.md`, and your agent helps you move its content into snippets.

From then on every commit regenerates `AGENTS.md`, and commits on `main` publish the repository's docs to `~/.instrukt/docs/`. Only committed `main` is published, so a draft in a working tree never reaches an agent as a rule.

### What an agent sees

`index.yaml` puts each snippet in one of three tiers:

1. **Always loaded.** Snippets under `expanded` are rendered in full. These are the rules every task needs.
2. **Listed.** Snippets under `listed` take one line: the id, what it covers and the command that fetches it.
3. **Triggered.** A procedure's line also says when to load it.

A real line from the `sdlc` domain, as `instrukt docs get --domain sdlc` prints it, wrapped for readability:

```markdown
- sdlc/procedure/macos-stable-code-signing: Give locally built macOS artifacts a code identity
  that survives rebuilds … so Full Disk Access and firewall grants outlive recompilation.
  — when: Use when macOS security or firewall prompts recur after rebuilding a locally built
  binary or app bundle … — `instrukt docs get sdlc/procedure/macos-stable-code-signing --closure`
```

The agent runs that command itself. On the day macOS starts prompting again after every rebuild, the agent matches the trigger and fetches the procedure. `--closure` returns it together with every document it declares as required reading. On any other day, the procedure costs one line.

You can read the same index: `instrukt docs index --domain sdlc --areas procedure`.

### Compression

Progressive loading keeps task-specific documents out of startup. Compressed units keep the always-loaded rules small without dropping any of them. A compressed unit is a dense plain-text counterpart of a snippet, committed under `docs/_compressed/`.

- Each `index.yaml` chooses a `compression:` scope: `off`, `baseline` (the default), `listed` or `everything`.
- Every unit records the digest of the text it was written from. `instrukt repo commit`, `instrukt sync` and `instrukt docs render` refuse a unit that is stale, missing or orphaned, and leave the last valid publication in place.
- Agents write and renew units under ordinary review. The binary checks currency, structure and size offline: `instrukt docs units` and `instrukt docs budget`.
- The full text of any snippet is always available with `instrukt docs get <id>`.

[Compressed units →](docs/project/spec/feature/publication/compressed-units.md)

### Doctrine is a repository you adopt

Documentation lives in three positions:

| Position | Holds | Reaches an agent as |
|---|---|---|
| `docs/system/` | The few rules every session needs | Each agent CLI's global instruction file |
| `docs/domain/<name>/` | A reusable body of knowledge, such as `sdlc` | One line, read in full with `instrukt docs get --domain <name>` |
| `docs/project/` | One repository's own specs, designs and rules | That repository's `AGENTS.md` |

You adopt a domain by cloning the repository that publishes it:

```console
$ git clone https://github.com/InstruktAI/erpnext-ops && cd erpnext-ops
$ instrukt init    # installs its hooks
$ instrukt sync    # registers this checkout and publishes docs/domain/erpnext/ to ~/.instrukt/docs/
```

Every project and company on the computer can then read `erpnext/…`, and `git pull` on `main` republishes updates. One repository owns each domain on a computer; a second claim is refused and names the owner.

This repository publishes `system`, `general` (how agents work with people and each other), `sdlc` (a software delivery lifecycle) and `company` (onboarding and hosting a company). Two other public domains are [`erpnext`](https://github.com/InstruktAI/erpnext-ops), for keeping a company's books in ERPNext, and [`itsup`](https://github.com/InstruktAI/itsUP), for changing container-host deployments through GitOps. You can use them, fork them or write your own.

[Docs repositories →](docs/project/spec/feature/publication/docs-repositories.md)

### One source for every agent CLI

When an agent runtime is configured, publishing the repository that owns `docs/system/` writes each configured agent CLI's global instruction file from that one source: `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, `~/.gemini/AGENTS.md`, `~/.cursor/rules/instrukt.mdc` and the others. You do not copy rules between tools.

[Agent entrypoints →](docs/project/spec/feature/publication/agent-entrypoints.md)

### Knowledge for agents that run elsewhere

An agent without a checkout and without instrukt, such as a team member's own assistant in the cloud, receives a domain's or a company's knowledge as a skill. The repository's CI renders the skill and lists it in the repository's plugin catalog, in Claude's plugin format.

[Domain plugin →](docs/project/spec/feature/publication/domain-plugin.md) · [Company plugin →](docs/project/spec/feature/publication/company-plugin.md)

### Past conversations and working notes

- `instrukt history search "why did we drop the cache"` searches what people and agents said in past sessions. History keeps text only, in a store local to each computer, and each company's history stays separate. [History →](docs/project/spec/feature/runner/history.md)
- A living workspace is a folder under `~/.instrukt/workspaces/` where research, designs and handovers continue across sessions until the agreed parts are written into the docs. [Living workspaces →](docs/project/spec/feature/workspace/living-workspaces.md)

---

## Documentation leads the code

In an instrukt project the documentation says what the system is and what it is becoming. A change to behavior is written into the docs first, and the code follows.

```mermaid
flowchart LR
  A["Intended behavior is written<br/>as pending documentation"] --> B["Builder and reviewer read the docs<br/>as they will be"]
  B --> C["Code and tests,<br/>bound to the use cases"]
  C --> D["Reviewed, verified,<br/>integrated on main"]
  D --> E["Pending documentation becomes<br/>the current contract"]
```

- **Pending documentation names its delivery.** A piece of work writes its intended changes into the docs in its own worktree, marked with the work item that will deliver them. A normal read shows the current contract. `instrukt docs get <id> --target <slug>` shows the docs as they will be once that work item delivers. At integration the pending text becomes current. [Pending documentation →](docs/project/spec/feature/docs/pending-documentation.md)
- **Coverage is counted in use cases.** Feature specs hold use cases, and tests declare which use case they cover. `instrukt specs coverage` reports use cases without a test and tests without a use case, and with `--check` it is a gate. [Use-case coverage →](docs/project/spec/feature/specs/use-case-coverage.md)
- **Two pieces of work cannot claim the same use case.** `instrukt specs reserve` checks a planned binding against what other work has already reserved. [Binding reservation →](docs/project/spec/feature/specs/binding-reservation.md)
- **A use case traces to its code.** `instrukt specs trace` goes from a use case to the tests that cover it and the code those tests reach, and from changed files back to the use cases at stake. [Use-case trace →](docs/project/spec/feature/blueprint/use-case-trace.md)
- **Instructions to agents are reviewed like code.** Every snippet is checked against its schema by `instrukt docs validate`, and a change to how agents work is a reviewed commit like any other.

This repository is built this way. Its own specs and designs are under [`docs/project/`](docs/project/).

---

## Software delivery

Switched on per project with `modules.todos`, which is the default for an adopted repository. instrukt keeps the work record, picks the model for each role, acts on GitHub under separate bot identities, records reviews and guards `main`. The agent runtime hosts the live sessions, the git worktrees and the provider logins.

A todo is one piece of work. It has a kind: `feature`, `change`, `bug` or `task`. The kind and the size of the work decide which stations it passes through.

```mermaid
flowchart LR
  I["Request"] --> P["PRD<br/>a person approves"]
  P --> E["Continuing Owner<br/>discover, thin-slice, build"]
  I -. "change or bug" .-> E
  E --> R["Independent<br/>whole-change review"]
  R --> V["Independent<br/>live verification"]
  V --> M["Integrate<br/>CI green, then main"]
  R -. "findings or rethink" .-> E
  V -. "fails" .-> E
```

| Responsibility | Roles | Feature | Change / Bug |
|---|---|---|---|
| PRD, approved by a person | todo-owner, prd-reviewer | yes | |
| Discovery, thin-slice proof, build & remediation | todo-owner (optional specialist architect / planner / builder) | yes | yes |
| Independent whole-change review | build-reviewer | yes | yes |
| Independent live verification | verifier | yes | yes |
| Integrate | integrator | yes | yes |

A `task` changes no code. It performs a prepared action, once or on a schedule: an agent writes the plan, a person approves it, and the runner wakes that preparing conversation in place when the task is due.

### From request to main

1. **You say what you want.** In any session, tell your agent what to build. It files the todo, for example `instrukt todo create rate-limit-api "…" --kind feature --approved`. The record is local and shown on GitHub as an issue.
2. **Work starts when you choose.** `instrukt todo work <slug>` starts it. With `runner.autostart` the runner picks work up itself, and preparation and building can be switched separately.
3. **One continuing engineering owner drives the work.** It runs in its own worktree on the branch `<slug>/work`, orients in repository reality (`homes`, sibling flows, active overlapping todos), proves risky seams early with a thin executable slice (consulting an adversarial peer on consequential design choices), and implements, tests, and remediates directly — calling specialist preparation or build roles only when scale or contention warrants them.
4. **An independent reviewer and verifier judge the exact commit.** Separate sessions distinct from the writer perform whole-change static review and live behavioral verification against the exact candidate SHA. Authoring and review act under separate GitHub App identities, so GitHub's rule against approving your own pull request does not block the reviewer.
5. **The integrator moves `main`.** It merges the reviewed work onto current `main` as a candidate, examines shared-invariant composition semantics across parallel deliveries, pushes that candidate, waits for CI and moves `main` to it only when the checks pass. If `main` turns red anyway, it reverts the cause first and repairs it as separate work.

The lifecycle is in [`docs/domain/sdlc/procedure/lifecycle/`](docs/domain/sdlc/procedure/lifecycle/overview.md). To change the process, you edit those documents.

### The rules the software enforces

An agent chooses the route. These three rules are code, and they hold whatever a session decides:

1. **One writer at a time.** At most one worker attempt is open per todo, so two sessions never write the same worktree at once.
2. **Independent review of the exact commit.** A commit is handed to integration only when it carries an independent reviewer's approval and a current verification result, both bound to that commit. An approval recorded by the session that wrote the code is refused. Only the integrator moves `main`, and only to a candidate whose CI is green; branch protection guards this.
3. **Some approvals belong to a person.** A person approves the PRD of a feature and the plan of a task. A project can also require a person's sign-off on work that cannot be undone by reverting a commit.

Every review and approval is bound to the version it judged. When that version changes, the record shows the approval is no longer current.

[Delivery cycle →](docs/project/spec/feature/workflow/delivery-cycle.md) · [Integration gate →](docs/project/spec/feature/workflow/integration-gate.md) · [Approvals →](docs/project/spec/feature/work/approvals.md) · [Irreversible work sign-off →](docs/project/spec/feature/workflow/irreversible-work-sign-off.md)

### Who decides what

The agent owns the technical work. The person owns intent: what should exist, for whom, and what matters. An agent does not ask a person to choose between technical mechanisms or to confirm what was already settled. It brings a person in when:

- an approval is the person's to give (a PRD, a task plan, a sign-off);
- the intent is unclear in a way that would change the outcome, in which case the agent asks in its own session;
- something failed with no session waiting on it, which is [sent to an administrator](#it-keeps-itself-running).

[The human contract →](docs/domain/general/policy/human-contract.md)

### How a person steps in

- **Open any session.** Every orchestrator, builder and reviewer is a live session in the agent runtime. You can read it and type into it.
- **Work on GitHub.** Each todo shows as an issue, a card on the project board and, while it is built, a pull request. Mention the author bot to ask a question or steer. Repository administrators and listed approvers can approve a PRD or a plan in plain words. The `on-hold` label pauses the work. [GitHub record →](docs/project/spec/feature/work/github-record.md)
- **Review together with the reviewer.** Write a review, an inline comment or a reply on a reviewed pull request. The reviewer answers where you wrote and can change its verdict until the commit reaches `main`. Once a repository owner joins, the pull request also needs that owner's approval; the reviewer's verdict stays required. [Review conversation →](docs/project/spec/feature/work/review-conversation.md)

### What else is checked

- **Pull requests are reviewed without anyone asking.** A project that opts in has every open pull request from its trusted authors reviewed, and the verdict is published as a status that branch protection can require. [Pull request review →](docs/project/spec/feature/runner/pull-request-review.md)
- **Text from outside is screened.** Before text written by someone outside the project, such as an outside contributor's pull request, reaches an agent that can use tools, `instrukt is-safe` has it judged by separate model calls that have no tools. [Untrusted text screening →](docs/project/spec/feature/screening/untrusted-text-screening.md)
- **The reach of a change is mapped first.** instrukt keeps a dependency graph of the codebase that follows `main`: a new one is generated in the background when a push or a pull moves it. `instrukt blueprint affected src/parser.rs` lists what depends on a file. [Blast radius →](docs/project/spec/feature/blueprint/blast-radius.md)
- **Commits say who made them.** `instrukt repo commit` authors a commit as the agent that made it and records its session and whether a person was involved. [Attributed commits →](docs/project/spec/feature/repository/attributed-commit.md)
- **Focused roles can do only what they are granted.** A session carries the role of its assignment. A focused role, such as a reviewer, is checked against that role's grants. [Roles and capabilities →](docs/project/spec/feature/configuration/roles-and-capabilities.md)

---

## Events and standing agents

A standing agent is a continuing session that follows one procedure and wakes when an event it subscribed to arrives. Standing agents are active once an agent runtime is configured (`runner.runtime`).

```mermaid
flowchart LR
  W["Signed webhook<br/>from an outside system"] --> I["Ingress receiver<br/>stores it unread"]
  O["A change instrukt observes itself<br/>a git ref moved, CI finished"] --> S
  I --> V["Your computer with that project or company<br/>checks the signature"]
  V --> S["Event stream"]
  S --> M["Matched against the procedures<br/>that subscribe to this event"]
  M --> A["The standing agent for that procedure<br/>is started or woken"]
  A --> P["It reads its procedure and acts"]
```

You declare the outside sources in a company's `company.yaml` or a project's `instrukt.yaml`:

```yaml
webhooks:
  billing: {verify: hmac-sha256, header: Billing-Signature, secret: ${BILLING_SECRET}, name_from: type}
  github:  {verify: github, secret: ${GITHUB_HOOK_SECRET}}
```

Each declared source gets an authenticated endpoint (signed by default, or opt-in static bearer token bound to one fixed event type over HTTPS), `/hooks/inbound/company/<name>/<source>` or `/hooks/inbound/project/<slug>/<source>`, behind your own HTTPS edge. A procedure is a Markdown file in git that names the events it answers:

```yaml
---
description: Investigate failed recurring payments, check the customer's ledger, and follow up.
role: company-agent
subscription_home: company
subscriptions:
  - billing.payment_failed
---
```

### An example: a failed payment

Suppose your billing system posts a `payment_failed` webhook to `/hooks/inbound/company/acme/billing`.

1. **The delivery is stored before the sender gets its answer.** The computer the internet reaches looks at the form of the address alone. It holds no project, company or webhook secret, and gives every address of that form the same answer. If the delivery cannot be stored the sender receives an error and can retry. Stored deliveries wait up to a week for a computer that is away.
2. **The signature is checked where the company lives.** The computer that holds the company verifies the raw request bytes with that company's own secret, and only then reads the body and publishes the event `billing.payment_failed`. A delivery that fails, or names a source the company did not declare, never becomes an event and shows in `instrukt events status` with its address and reason. Secrets rotate without downtime through `secret` and `previous_secret`.
3. **Subscribing procedures are matched.** Every published procedure whose `subscriptions` match is activated, and the activation is recorded durably.
4. **The standing agent wakes.** There is one agent per procedure and company, or one per subject, such as per customer, when the procedure asks for that. It loads its procedure, reads the event, acts through the company's tools and keeps its context for the next event.

A new reaction takes one `webhooks:` entry, one secret and one committed procedure.

instrukt uses the same mechanism for its own upkeep. [`upstream-watch`](docs/domain/sdlc/procedure/upstream-watch.md) wakes when a watched upstream git ref moves, and [`lifecycle/integrate`](docs/domain/sdlc/procedure/lifecycle/integrate.md) wakes when `main` goes red.

### Prepared and scheduled tasks

A `task` todo can run once as soon as it is approved and eligible, at a set time, or on a recurring schedule. instrukt wakes the conversation that prepared its plan and decides what is due and what to do about a missed run; the operating system only wakes it once a minute. [Task timing →](docs/project/spec/feature/runner/task-timing.md)

[Event activation →](docs/project/spec/feature/runner/event-activation.md) · [Inbound webhooks →](docs/project/spec/feature/runner/inbound-webhook-endpoint-framework.md) · [Standing agents →](docs/project/spec/feature/runner/procedure-standing-agent.md)

---

## A company on its own computer

A company is a folder on a computer: the checkout of that company's own private git repository. It holds what the company's agents know, who its members are and which software they may reach.

```console
$ instrukt init --company acme --name "Acme" --admin <github-login>
```

This creates the private repository `company-acme` in the GitHub organisation you declared for company homes, makes Acme's administrator an administrator of it, and checks it out as Acme's home:

```text
~/.instrukt/companies/acme/
├── AGENTS.md         # generated from the company's docs                   (committed)
├── docs/project/     # who Acme is, its procedures and what it has learned (committed)
├── instrukt.yaml     # the repository's project settings                   (committed)
├── company.yaml      # members, chat connectors, webhooks, MCP servers     (committed)
└── secrets.env       # the company's tokens                                (this computer only)
```

Acme's knowledge is ordinary snippets in Acme's repository. When an agent working for Acme learns something worth keeping, it proposes the change as a pull request on that repository, so the company has a reviewed history of everything it has taught its agents.

Connecting the team chat and the company's software takes a few lines in `company.yaml`:

```yaml
connectors:
  slack:
    handle: "@acme"
    purpose: General team assistant for daily work
    app_token: ${SLACK_APP_TOKEN}
    bot_token: ${SLACK_BOT_TOKEN}
mcp:
  erpnext:
    url: https://erp.example.com/api/v2/mcp
    description: Operate the company's ERPNext records
    speaker_login: sign-in
```

### One message, start to finish

Sarah installs kitchens for Acme. She sends the agent a direct message in Slack: *"I did six hours at the Harris job today."*

```mermaid
sequenceDiagram
  participant S as Sarah in Slack
  participant I as instrukt
  participant A as Acme's agent
  participant E as ERPNext
  S->>I: I did six hours at the Harris job today
  I->>A: The message, marked as Sarah's
  A->>I: instrukt docs get erpnext/procedure/record-work-hours
  I-->>A: Acme's rules for recording hours
  A->>I: instrukt mcp call erpnext
  I->>E: The call, signed in as Sarah
  E-->>I: The timesheet record
  I-->>A: The result, with tokens removed
  A->>I: instrukt company reply
  I->>S: Six hours booked on the Harris job for today
```

1. **The message arrives over a connection instrukt opened.** The Slack connector connects outward, so the computer needs no public address for chat.
2. **It is marked as Sarah's.** instrukt records who spoke and passes the message to the session bound to that conversation, which runs in Acme's folder with Acme's knowledge.
3. **The right procedure loads.** The agent's instruction file names the `erpnext` domain, and the domain's index has a line that says when to record work hours. The agent fetches that procedure and learns Acme's rules: log once, on Sarah's own employee record, against the named job.
4. **It calls ERPNext as Sarah.** When the agent lists tools or runs `instrukt mcp call erpnext …`, instrukt uses the login of the person being answered. Workspace administrators also use their own login. The first time, Sarah gets a private sign-in link, signs in with her own ERPNext account, and the waiting call finishes. After that instrukt renews her login itself.
5. **ERPNext applies her permissions.** There is no second permission system to keep in step.
6. **The agent checks before it answers.** The procedure has it look for a duplicate, submit the timesheet, read the record back and reply in one sentence.

No token or password enters the agent's context. instrukt removes them from tool output and logs.

The same path handles bookkeeping. *"The bank kept a €12 fee on the Turner payment"* loads `erpnext/procedure/customer-payment-difference`, and *"March is finished, close it"* loads `erpnext/procedure/close-accounting-period`. All three procedures are in the [`erpnext-ops`](https://github.com/InstruktAI/erpnext-ops) repository, which publishes the `erpnext` domain.

### What else a company gets

- **More than one agent in the chat.** A company can declare several named connectors, for example a general assistant and a technical one with the handle `@tech`, each with its own rules for who it answers.
- **Only deliberate replies reach the chat.** An agent answers with `instrukt company reply` and can show a short working status. Its reasoning and raw output stay in its session.
- **Voice messages.** A voice message reaches the agent as the member's words. On macOS, `instrukt install` sets up a local speech-to-text server; elsewhere you configure an endpoint. Other attached files are named to the agent but not read. [Message attachments →](docs/project/spec/feature/company/message-attachments.md)
- **Connecting a tool by asking.** A workspace administrator can ask the agent in a direct message to connect a new tool. The agent inspects the tool's MCP endpoint and adds it to that company's settings.
- **Separation between companies.** Each company has its own repository, settings, secrets, members, logins, sessions and history. A `${NAME}` reference resolves only from that company's `secrets.env`.
- **Its own Linux guest on a shared host.** A host that serves several companies runs each one in its own isolated Linux guest with no host folders mounted into it. Inside the guest runs an ordinary single-company instrukt, so a company can move to another host unchanged. The guests are set up by procedure at the virtualization layer, not by code in instrukt. [Company hosting →](docs/project/design/architecture/company-hosting.md)

[Company homes →](docs/project/spec/feature/configuration/company-homes.md) · [Conversations →](docs/project/spec/feature/company/conversations.md) · [MCP access →](docs/project/spec/feature/runner/mcp-access.md)

---

## It keeps itself running

An installed computer keeps its repositories and its own installation current without an agent: it fast-forwards checkouts, publishes docs, reclaims disk from finished worktrees, backs itself up and updates its binary. An agent or a person is involved only when that upkeep cannot proceed.

```mermaid
flowchart LR
  A["The runner wakes"] --> B["Checks GitHub Releases<br/>for this computer's channel"]
  B -- "compatible release" --> C["Downloads it, verifies the checksum,<br/>replaces the binary in one step"]
  C --> D["Restarts its services<br/>and checks its own health"]
  D -- "something failed" --> N["An administrator is notified"]
  B -- "breaking release" --> H["Holds it and keeps<br/>the current release running"]
  H --> J["Wakes an agent on that computer<br/>to handle the upgrade"]
```

- **Self-update.** Each computer follows `stable` or `edge`. On `edge`, a computer with an adopted instrukt checkout and Rust toolchain can test and build newer commits from canonical `main` without changing your checkout. If a check fails, the running binary stays in place. Published builds take over when they catch up. Run `instrukt status` to see the active version and update health. Breaking `stable` releases always wait for review. [Self-update →](docs/project/spec/feature/runner/self-update.md)
- **Backup and restore.** `~/.instrukt` holds the only copy of the work record. A nightly backup takes consistent database snapshots, encrypts them on the computer and stores them in S3-compatible storage, keeps each computer's backups apart and prunes old ones. `instrukt backup restore` checks integrity before it replaces anything. [Home backup →](docs/project/spec/feature/runner/home-backup.md)
- **Failures reach an administrator.** When a task fails with no session waiting, `main` stays red, a backup fails or goes stale, an update fails, or a team member's message could not be answered, instrukt sends a notification. Where a session holds the failure, the notification links to it. The destination is a command of yours, a channel of a company's chat connector, or the agent runtime's own notification. A question that needs a person is asked by the agent in its session. [Anomaly notification →](docs/project/spec/feature/runner/anomaly-notification.md)
- **Stuck upkeep wakes an agent.** A checkout that cannot be fast-forwarded or an installation that cannot converge becomes an event once, and the standing procedure subscribed to it is woken. [Maintenance attention →](docs/project/spec/feature/runner/maintenance-attention.md)
- **Evidence of how the agents work.** Every governed action, which is a command an agent or a person runs through instrukt to do work, is recorded with the actor, the model as far as instrukt knows it, and the version of the published docs in force. `instrukt eval query` answers named questions over that record and `instrukt eval report` builds a report. A company's evidence stays on its own computer. [Evaluation evidence →](docs/project/design/architecture/evaluation-evidence.md)
- **Several computers.** Computers that share one messaging endpoint work as a fleet, and computers on different versions and channels keep working together. [Fleet compatibility →](docs/project/spec/feature/runner/computer-fleet-compatibility.md)

`instrukt status` shows where a computer stands: its configuration, its last backup and its last update.

---

## Adapters

A procedure says "the reviewer role reviews this commit" or "handle `billing.payment_failed`". It never names the program that hosts the session, the model that answers or the chat application that delivered the message. Those are configured on the computer.

| What | Available today | Where it is chosen |
|---|---|---|
| Agent runtime | [T3 Code](https://github.com/pingdotgg/t3code), the application that hosts the agent sessions | `runner.runtime` |
| Team chat | Slack (over a connection instrukt opens outward) and Microsoft Teams (over a public HTTPS endpoint routed to instrukt) | `connectors` in `company.yaml` |
| Webhook verification | instrukt's own scheme, GitHub's, generic HMAC-SHA256, and opt-in single-event static bearer tokens over HTTPS | `webhooks` in `company.yaml` or `instrukt.yaml` |
| Models | Any provider the runtime offers, including inexpensive and open models | `~/.instrukt/agents.yaml` |
| Code-graph engine | One shipped adapter, or a command of your own | `blueprint.engine` |
| Tools for agents | MCP servers that speak Streamable HTTP at an `https` address or on this computer, declared for the computer or for one company | `mcp` |
| Backup storage | Any S3-compatible object storage | `backup` |
| Doctrine | The domains you adopt, fork or write | git |

**Models.** A role's `candidates` list pairs each account profile with a model, reasoning effort and native settings. The runner tries eligible choices in order, even when a profile appears again later. An exhausted model stays unavailable at every effort on that account. Inspect inherited choices with `instrukt config show agents`, read the literal settings and revision with `instrukt config get --agents` and `instrukt config get --agents --revision`, then replace the role's list with `instrukt config patch --agents --revision <rev> --from-file <patch>`. Existing sessions — including a task's preparing conversation across runs — keep their selection. [Agent selection →](docs/project/spec/feature/configuration/agent-selection.md)

**Runtime.** Everything in instrukt talks to the runtime through one neutral interface, and only the command-line program knows the concrete adapter. [Runtime adapter →](docs/project/spec/feature/runtime/adapter.md)

---

## Install

No stable release has been published yet. Until one is, use the `edge` channel. Its nightly refresh publishes a verified build of `main` when one is available.

```sh
curl -fsSL https://github.com/InstruktAI/instrukt/releases/download/edge/install.sh | sh -s -- --channel edge
```

The stable commands, for when a release exists:

```sh
curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh
npx skills add InstruktAI/instrukt@v<version> --skill instrukt -g -y
```

- The installer verifies `SHA256SUMS` and writes only the `instrukt` binary, to `$INSTRUKT_INSTALL_DIR`, `$XDG_BIN_HOME` or `~/.local/bin`.
- Prebuilt for Apple Silicon macOS and for 64-bit Linux on x86-64 and ARM64. [Release installer →](docs/project/spec/feature/distribution/release-installer.md)
- The second command installs the instrukt skill ([`skills/instrukt/SKILL.md`](skills/instrukt/SKILL.md)) into your agent CLIs. With it, your agent inspects the computer and asks only what it cannot find out itself.

### First steps

1. `instrukt status` shows what instrukt sees on this computer and in the current repository.
2. `instrukt init` in a repository gives you [context delivery](#context-delivery). Nothing else is required.
3. To switch on more, ask your agent: "configure the runner runtime" or "set up a company". It changes the settings, applies them with `instrukt install` and checks the result with `instrukt install --check`.

`instrukt -h` lists every command, and every command explains itself with `-h`.

### A second computer

A second computer can work through your todos next to the first, with one list for both.

1. **Choose the home computer.** It keeps the todo list, hands out the work and brings finished work to `main`. Take the one that is always on. It needs no setting.
2. **Connect the two.** Link them in the agent runtime and let both use the same messaging endpoint, the [computer fleet](docs/project/spec/domain/runner.md). Ask your agent to set this up.
3. **Set `runner.build_computer: true` on the other one** and run `instrukt install` there. It finds the home computer of each project by itself. Leave the setting off on the home computer.

From then on you create, read and change todos from either computer. `instrukt fleet computers`, on the home computer, shows which build computers take part.

- **The second computer is off.** Todos run on the home computer. A todo that was running on the second computer goes on there when it returns within 90 minutes. After that the home computer continues it from the last pushed code.
- **The home computer is off.** No new todo starts, and the list can be neither read nor changed until it is back. Such a command says so and records nothing.
- **The setting is on nowhere.** Each computer works for itself. Keep a project's todos on one of them: with todos of it on two, a build computer you add later cannot tell which list is meant and refuses.
- **The setting is on everywhere.** No computer is left to keep the lists: commands on them are refused and record nothing, and no todo is handed out. Turn it off on the home computer. Only a list that a build computer had already started itself stays usable, on that computer alone.

A company's own computer never takes part. [Build computers →](docs/project/spec/feature/runner/build-computers.md)

### Upgrading

After the first install, a computer [updates itself](#it-keeps-itself-running). [`UPGRADING.md`](UPGRADING.md) covers changes that need your attention.

---

## Go deeper

- [Architecture overview](docs/project/design/architecture/overview.md): how the binary, its modules and its flows are built
- [Context map](docs/project/spec/domain/context-map.md): the parts of instrukt and how they depend on each other
- [Homes](docs/project/design/architecture/homes.md): the one place that owns each cross-cutting concern
- [Feature specs](docs/project/spec/feature/): the exact contract of every capability
- [The `sdlc` domain](docs/domain/sdlc/): the delivery lifecycle as documents
- [The `general` domain](docs/domain/general/): how agents work with people and with each other
- [The instrukt skill](skills/instrukt/SKILL.md): what your agent follows when it sets instrukt up

Related repositories:

- [erpnext-ops](https://github.com/InstruktAI/erpnext-ops): the `erpnext` domain, for keeping a company's books in ERPNext
- [itsUP](https://github.com/InstruktAI/itsUP): the `itsup` domain, for changing container-host deployments through GitOps

Work in progress is on the [public project board](https://github.com/orgs/InstruktAI/projects/3).

---

## Development

One Cargo workspace ([`Cargo.toml`](Cargo.toml)), Rust 2024, MSRV 1.94.1, `unsafe` code forbidden, one binary.

```sh
make hooks          # once per clone: pre-commit runs the checks the staged files need
make commit-checks  # every commit check over every file, as CI runs it
make ratchet        # lower the suppression baseline after removing a suppression
make check          # lint, the whole test suite, coverage and the audit by hand
```

- Commit checks use the `pre-commit` framework at the version pinned in [`scripts/test-tools.env`](scripts/test-tools.env) (`uv tool install pre-commit==<version>`). [`.pre-commit-config.yaml`](.pre-commit-config.yaml) maps each check to its files, and in CI a pull request runs the checks and Rust packages its changed files reach, a todo's own pull request (`<slug>/work`) runs the fast ones and leaves the test shards to integration, while a push to `main` reuses matching pull-request verification or runs the full checks without it.
- `make hooks` installs the pinned `ruff` and `mypy` hooks into `~/.cache/pre-commit` and needs network access. A commit made before that, or after a pinned tool changes, installs what it needs itself.
- Command-line integration tests run the compiled binary against temporary application roots and temporary git repositories ([`crates/instrukt-cli/tests/common`](crates/instrukt-cli/tests/common)). A write fence over your live home fails any test in which instrukt would write there.
- Tests that exchange messages need the pinned `nats-server` on `PATH`. `scripts/install-nats-server.sh <folder>` puts it in a folder; leave that folder off your own `PATH`, since `instrukt install` uses a `nats-server` it finds there.

---

## Contributing

Outside pull requests are treated as proposals that a project owner may adopt into a tracked todo or decline, with no promise of review or merge. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for the outside-contribution bar and [`.github/pull_request_template.md`](.github/pull_request_template.md) for the required pull-request headings and evidence expectations.

---

## Licence

Instrukt is source-available under the [Functional Source License](LICENSE.md) (FSL-1.1-ALv2). You may use, change and run it for anything except offering a competing product or service. Each release becomes available under Apache 2.0 two years after it is released.
