---
description: 'Onboard a company end-to-end (repo, home, docs, chat, services, proof).'
activation_trigger: 'Onboarding/aligning a company, connecting services, or enabling software building.'
visibility: local
---

# Company Onboarding — Procedure

## Required reads

- [general/policy/onboarding](../../general/policy/onboarding.md)

## Goal

After onboarding, the company's people address the company's agent where they
already talk and are answered there, from the company's own knowledge and
through the services the company works with, each person under their own login
at each service. The company's repository holds its reviewed knowledge, its
home on this computer is that repository's checkout, and the operator holds the
proof. You are the operator's agent setting the company up, and every company
goes through the same onboarding.

### Platform onboarding and company onboarding

- **Platform onboarding** (the `instrukt` cockpit skill) sets up this computer
  itself: installing `instrukt`, adopting repositories, the runtime, model
  profiles, the GitHub Apps and the computer's modules. Host-level changes go
  through it.
- **Company onboarding** (this procedure) runs where platform onboarding
  stands (on the operator's host against the linked company guest, or directly
  on a single-host setup). It gives one company its home, its knowledge, its
  messaging and its services, and proves business assistance through the
  company domain's published procedures (discovered via `instrukt docs index`
  for the `company` domain's procedures). Software building for a company is
  a later addition the operator asks for (step 12); baseline onboarding never
  raises it.

A service the company works with may need setting up for the company before
it can be connected — its accounts, its roles, its records. That is the
service's own procedure; you run it where the company uses that service, and
this procedure names none.

### Working with the human

- Work with them as `general/policy/onboarding` sets out: you run and verify
  everything, and lead each step only they can take one action at a time.
- A secret — a token, a key, a password — never passes through the
  conversation. The human enters it in the runtime's private secret entry,
  which hands you a file; you store it with `instrukt secrets set --company
  <key> <NAME> --from-file <file>`.
- Name no service or provider the company has not named.
- Give the AI usage and feedback disclosures once in step 1. Make no other
  claim about the computer, its isolation or how many companies it holds.
- After every configuration or secret write, run `instrukt config validate`
  (for the global or company layer you wrote) and ask again about what is still
  needed.

## Preconditions

- Platform onboarding stands on this computer: `instrukt status --json`
  reports `machine.configured: true` with no `machine.findings`, a selected
  `runtime`, and `modules.features.standing_agents.available: true`;
  `instrukt agents list` reports the configured agent profiles.
- You work on the computer that is to hold the company's home.
- The operator, or someone the operator names who knows the company, answers
  the intake and is at hand for the steps that are theirs.

## Steps

**Routes.** Onboarding a company, or bringing an onboarded one in line, runs
steps 1 to 11 in order, skipping what already stands. Connecting or repairing
an onboarded company's services runs step 6, then steps 7 and 8, then step 9
for the services it touched, then step 11. Turning on software building for an
onboarded company runs step 12, then step 7, then step 11.

1. **Explain usage and take the intake.** Tell the operator in one plain
   sentence that every message the company's assistant answers uses the AI
   subscription or usage configured on this computer.

   Explain that product feedback is off by default. Check global configuration
   and say whether sending is enabled. Keep addresses and credentials private.
   When the operator opts in, the assistant can quietly send general gaps.
   Donating reusable craft requires the person's confirmation of the exact
   stripped text. Only the note goes in the payload, with no company or
   tenant identifiers. The direct HTTPS POST exposes the sending network
   address to the collector's edge. Sent notes cannot be recalled
   (`system/policy/information-boundaries`).

   Then ask these questions and take the answers as the company's facts.
   - What is the company called?
   - What does it do, and how do its people work?
   - Who owns it, who organizes its work, and who owns operational areas (such
     as business operations, HR, accounts, and platform administration), with
     each person's canonical email address?
   - Where do its people talk to each other: which messaging app, and which
     workspace there?
   - Which services do you use?
   - Where does the company keep its files, and does it already have a structure there?
   - Is there one channel or group where the day's work is talked about, and is anything
     expected of everyone that a new colleague should hear on their first day?
   - Where is the company's public line — what information can be shared with
     outsiders (such as on a website or help desk), and what stays internal?
   - Does the company already have existing material (handbooks, policies,
     process notes, exports) to take into its knowledge?
   - Who looks after the company's GitHub account, and what is their GitHub
     username?

   From the name, choose the company's key: a short name in lowercase letters,
   digits and dashes that names the company on this computer. Tell the
   operator the key as a statement they can correct. The company's repository
   is named `company-<key>`; the key and the repository's name are not the
   same. The key and the name lead to step 2, what it does, who leads it and
   where its files live to step 3, the messaging to step 5, and the services to step 6.
2. **Have the company's home generated.** Run `instrukt init --company <key>
   --name "<name>" --admin <github-username>`, declaring `--human-involved` as
   `general/policy/human-involvement-recording` directs. instrukt creates the
   company's private repository `company-<key>` in the GitHub organisation
   this computer declares as the owner of company homes, with the skeleton
   every company receives, makes the company's GitHub administrator an
   administrator of it, and checks it out as the company's home, ready as a
   project like any other. Where the repository already exists, it checks that
   repository out as the home and changes nothing on GitHub; the name and the
   username are then not used. Act on what the command reports:
   - **No owning organisation is declared, or the declared one is no
     organisation.** Ask the operator which GitHub organisation owns the
     companies they onboard. Where they have none, lead them to create one on
     GitHub (it is free); their part is done when the organisation's page
     opens for them. Set it with `instrukt config patch --global --revision
     <rev>` as `github.org`, from the revision `instrukt config get --global
     --revision` gives, and run the command again.
   - **The project's GitHub App cannot create repositories in that
     organisation.** The refusal names the App, the organisation and the
     permission. Lead the operator, one action at a time, to install that App
     on the organisation, or to grant its installation that permission; their
     part is done when GitHub shows the App installed on the organisation with
     it. Run the command again.
   - **The company already has a home on this computer.** Nothing is changed;
     that step stands. Continue with the next step that does not.
   - **The command was interrupted.** Run it again with the same key; it
     completes the creation it recorded.
   - **Automatic review is withheld for the home.** The report names what
     this computer is missing for it. Correct it through platform onboarding,
     or carry it to step 11 as open.

<!-- planned-change:github-messages-acted-on-at-once -->
   Where the repository was created and the company's GitHub administrator
   is not a member of the owning organisation, GitHub has sent them an
   invitation. Lead them to accept it: one action, from GitHub's email or
   their GitHub notifications for `company-<key>`; their part is done when the
   repository opens for them. Run `instrukt config validate --company <key>`.
<!-- change:github-messages-acted-on-at-once -->
   Where the repository was created and the company's GitHub administrator
   is not a member of the owning organisation, GitHub has sent them an
   invitation. Lead them to accept it: one action, from GitHub's email or
   their GitHub notifications for `company-<key>`; their part is done when the
   repository opens for them. Run `instrukt config validate --company <key>`.
   When this installation has a public ingress, connect the company repository
   (and any software repository added in step 12) to GitHub webhooks by
   following the `instrukt-configure` skill's **Connect a project to GitHub**
   steps.
<!-- /planned-change:github-messages-acted-on-at-once -->
3. **Write the company's knowledge.** Work on a branch in a separate
   worktree of the company repository, keeping the serving home on its reviewed
   default branch (`general/policy/commits`). Use the ordinary project position,
   index and optional schema under `general/spec/snippet-authoring-schema`.
   Record the company's purpose, work, what it expects of its people, each person's business function and area
   ownership, documented service routes and access rules there. This knowledge is the one
   home of what the company is and how it works: both the company's agent and its people's own
   AI clients read it, and the services connected in step 6 hold only what someone needs to
   work in that service. Settle and record the company's file storage as the `company`
   domain's file-storage policy directs. Identify every
   area owner in company knowledge by canonical email address — recording who
   owns business operations, HR, accounts, and platform administration — so the
   company's agent routes requests and escalations directly to the right person
   without relying on first names; full workspace members and reachable channels
   are discovered dynamically from the connected messaging workspace via
   `instrukt company members` and `instrukt company channels`, while
   `members.<member>` in `company.yaml` exists strictly for
   `speaker_login: stored` MCP credential bindings.
   Record the company's public line from step 1 in its knowledge, and classify
   each authored snippet's `visibility` under `general/policy/artifact-scope`
   (`internal` default; `local` for computer-only operational notes; `public`
   only for snippets written to be read by outsiders). When the company has
   existing material from step 1, discover and run the company domain's
   material-ingestion procedure (via `instrukt docs index` for the `company`
   domain's procedures). Author company-owned
   facts and instructions for the local project selection; do not copy shared
   manuals into it. Apply `general/policy/snippet-value-contract`, validate the
   documents, render/check the root entrypoint and commit the reviewed source.
   For an existing flat company corpus, retain its current outputs while its
   owner prepares and independently reviews the ordinary sources and compatible
   binary/workflow pins. Follow the shipping release's upgrade guide; no
   automatic semantic converter or permission change is part of onboarding.
4. **Choose the agent's profiles, where the company needs its own.** Working in
   the separate onboarding worktree from step 3, when the company's agent is to
   run on other agent profiles than the computer's, declare `profiles` via
   `instrukt config patch --company <key>` as `instrukt config schema --company
   <key> profiles` shows, with the names `instrukt agents list` gives;
   otherwise leave it out.
5. **Connect the messaging.** Stay in the onboarding worktree (so `instrukt
   config --company <key>` edits the worktree while keeping the serving home on
   its reviewed default branch) and run `instrukt config schema --company <key>
   connectors`. It shows each connector kind instrukt has, with the fields its
   declaration takes; `instrukt config schema --company <key>
   connectors.<kind>` shows that kind's setup at the provider and the app it
   installs. When the company's messaging app has a kind there:
   - Prepare the app from the kind's setup. If it calls a public endpoint,
     prepare the exact HTTPS address and have the platform operator route it
     through the existing ingress. Resume when the operator confirms the
     route is ready for controlled checks. Keep machine credentials with
     the platform operator. Leave ingress unchanged for a kind that connects out.
   - Show each approver what the app can read and do. Guide the administrator
     through registration and the company's authority choices, then each
     required owner through installation and consent. Resume when they see
     the expected grants in the provider's controls. Follow the kind's setup
     when permissions change.
   - Have the credential holder enter each secret through private entry into
     the store named by setup. Confirm the references resolve without showing
     values. Declare the connector with `instrukt config patch` against the
     company worktree's current revision, including its channel `handle`,
     optional `purpose` and the fields the kind requires.
   - Validate the company with `instrukt config validate`. Resolve missing
     prerequisites with their owners and validate again. Once valid,
     commit the change in the onboarding worktree (allowing
     `pre-commit` to render and stage `AGENTS.md`, using `--exempt` for
     validated configuration-only commits per `general/policy/commits`); step 8
     pushes and integrates the worktree onto `main` so the runner admits it
     from committed `main` and CI updates `SKILL.md` on merge.
   - Recommend creating a `#feedback` channel (or designating an existing
     channel in company knowledge) and inviting the agent's channel handle, so
     that ideas, complaints and proposals for the company's knowledge land in
     one place from day one (and cloud agents without repository access
     discover the same route).
   - Recommend the work channel in the same way (working in the open): a `#work` channel with everyone in it, or
     the channel the company already uses for the day's work, designated in company
     knowledge. Invite the agent's channel handle there too. Where the company's people talk
     in a group outside this messaging app, agree with its owner when they move over: news
     that is said in two places is missed in one.
   - Recommend, where the messaging app can admit a mail domain, that an owner of the
     workspace lets people with an address at the company's domain join by themselves.
     A new colleague on a company address then needs no invitation, and the company's
     agent asks for one only for someone on their own address. Resume when the owner
     says the setting is saved, and record in company knowledge that the workspace
     admits the company's domain.
   - On Linux and in company guests (not on macOS, where `instrukt install`
     places a local speech-to-text server without asking), ask the operator
     whether they want to bring a public OpenAI-compatible speech-to-text
     endpoint (such as OpenAI's) so that voice messages from the company's
     messaging can be handled, and tell them that a voice message then leaves
     the computer. When they bring one, store any API key through the private
     secret entry (`instrukt secrets set <NAME> --from-file <file>`), record
     `llm.transcription` in the global layer with `instrukt config patch
     --global --revision <rev>`, and run `instrukt config validate --global`,
     asking again about anything still missing. When they decline, leave
     `llm.transcription` unset and continue.

   When the company's messaging app has no kind there, the company cannot be
   reached in its messaging yet: report that as unfinished and continue with
   the services.
   - **Configure outbound transactional email (when platform flows need it).**
     Deterministic platform flows (such as public help-desk email-wall
     verification links, late website-widget replies, or owner notifications
     for companies without a messaging platform) send email through the company
     home's `email` SMTP settings rather than an agent email service (agents
     send ordinary business email through the company's own Google Workspace or
     Microsoft 365 MCP under a dedicated company agent seat). Run `instrukt
     config schema --company <key> email` for the exact fields:
     - **Trial setup (Brevo relay):** Generate a dedicated per-company SMTP key
       in our Brevo account, have the operator store it in the company home's
       private secrets via `instrukt secrets set --company <key> BREVO_SMTP_KEY
       --from-file <file>`, and patch `email` in `company.yaml` with `host:
       smtp-relay.brevo.com`, `port: 587`, `tls: starttls`, the Brevo SMTP
       login username, `password: "${BREVO_SMTP_KEY}"`, and a distinct
       per-company `instrukt.ai` sender identity (such as
       `"<Company> via Instrukt <<key>@instrukt.ai>"`). Trial companies need
       zero custom template files; `instrukt` renders shipped default
       transactional templates automatically.
     - **Graduation swap (company's own SMTP):** When the company graduates to
       its own domain and mailbox provider (such as its own Brevo, Google
       Workspace, or Microsoft 365 SMTP relay), store the company's own SMTP
       credential in its `secrets.env`, update `email` in `company.yaml` (host,
       port, `tls`, username, password reference, sender `from`, and optional
       `reply_to`), optionally commit custom provider-neutral template
       overrides under `email-templates/<name>.yaml`, validate with `instrukt
       config validate --company <key>`, and carry the change through step 8.
       Revoking or rotating one company's SMTP key affects no other company,
       and calling platform flows require no changes.

   For an isolated company guest that needs a public HTTPS address (push
   conversation webhooks, signed webhooks, MCP sign-in returns, or a public
   connector endpoint), provision its outbound-only Cloudflare Tunnel off-guest
   via `instrukt ingress provision --company <key> --zone <zone>
   --receiver-port <port>` (default hosted hostname `in-<key>.instrukt.ai`,
   default `--receiver-port` `8787`, or a graduated company domain via
   `--hostname`), store only the scoped tunnel token inside the guest with
   `instrukt secrets set CLOUDFLARE_TUNNEL_TOKEN --from-file <file>`, declare
   `ingress.computer`, `ingress.port` (matching `--receiver-port`, default
   `8787`), `ingress.url`, and `ingress.tunnel` in global configuration, and
   keep Cloudflare account credentials off the guest
   (`ops/procedure/hosting`). When verifying in step 9, confirm `instrukt
   events status` reports both the loopback receiver and the outbound tunnel
   ready (`ready: true`) without disclosing credentials alongside the live
   external HTTPS endpoint proof.
6. **Connect the services.** For shared calendar publication, discover the
   company calendar onboarding procedure through `instrukt docs index` and
   follow it for setup and access checks. Include the calendar provider in
   the MCP steps below only when conversational access is agreed.
   For each service the company uses that needs
   setting up for the company first, run that service's own procedure. Then
   discover and run the company domain's service-connection procedure (and any
   matching service-specific guide discovered via `instrukt docs index` for the
   `company` domain's procedures)
   for every company-enabled core service — including services
   provisioned by their own procedures during onboarding as well as external
   services named in the intake — so each enabled service is declared in the
   company's `mcp` configuration and appears in `instrukt mcp list`. Every
   person signs in to each service under their own account
   (`speaker_login: sign-in`) whose canonical email address matches what their
   messaging workspace shows for them.
7. **Install what the company needs.** Make sure the company computer publishes
   the `company` domain and its `company-agent` procedure (confirm via
   `instrukt docs index` for the `company` domain's procedures). When absent,
   run `instrukt install` (or adopt and sync the docs repository that publishes
   it). Then run `instrukt install`, verify with its read-only check mode, and
   run `instrukt events status`. Each names what is unmet or not connected;
   correct what it names and run them again.
8. **Hand the company's knowledge to integration.** In the worktree holding
   the company's committed documents, run `instrukt docs render --check`; it
   names a stale `AGENTS.md` or a reference the rendering refuses, which you
   correct and commit before going on. Push the branch and open its pull
   request. Its head is reviewed automatically where this computer admits
   automatic review for the home, and the approving verdict wakes the company
   repository's integrator automatically (do not run `instrukt repo submit` in
   a company home); otherwise obtain an independent review bound to that head
   (`general/policy/commits`) and hand the reviewed pull-request head to the
   company repository's integrator. Once it is integrated, the home holds it as
   every adopted project's checkout holds its default branch, and you remove
   the unsubmitted one-off worktree (`general/policy/shared-machine-resources`).
   Where the head cannot be integrated yet, keep the reviewed worktree and
   report it as open in step 11. The proof of step 9 runs on the home once it
   holds the knowledge.
   The integrator reproduces and checks the root entrypoint only. Skill/catalog updates come from the
   compatible released shared publication workflow under the bounded writer
   contract in `general/policy/commits`. Arrange that target's source conversion
   and workflow adoption with its owner before replacing its previous outputs;
   inspect its actual Actions result and installed output after publication.
   A missing identity or source finding stays open in step 11 with the prior
   outputs preserved. This procedure grants no writes to another company's
   repository and imposes no all-company release gate.
9. **Prove that a person is answered.** For a public endpoint, verify that
   only the intended home accepts a request. On separate computers, prove
   the protected route in both directions. Run each kind's setup checks in
   every installed scope with the company and its approvers. A valid
   declaration alone cannot establish provider access. Report a missing
   grant or failed check in step 11 and keep that route out of service
   until the check passes. With a person of the company present, have
   them address the agent where they talk, and read:
   - the answer arrives in the same conversation and nowhere else;
   - asked what it can do, the agent names the company's connected services
     and explains in plain business language that it keeps and updates the
     company's knowledge as their source of truth (helping them use and build
     on it across channels), while claiming no unconnected tools or services
     and exposing nothing of instrukt's internals;
   - for each service declared with a person's sign-in, a request that needs
     it is answered by one of these, each a success: the person already holds
     a login there and is answered; or a sign-in link reaches them in a
     direct message, they sign in, and the same turn answers; or they sign in
     after the agent's answer says the sign-in is pending, ask again, and are
     answered;
   - for each service declared with a stored login, a request under that
     person's login is answered;
   - whatever the person is told stays in their world and their words: a
     service of theirs that cannot be reached or refuses them, or a sign-in
     they have to complete. Nothing of instrukt's own reaches them — no
     command, setting, reference or diagnostic.

   Any other outcome is corrected and that part of the proof repeated before
   the company's people start (`general/policy/grounding`, confirmation is
   reserved for inspected claims).
10. **Have the company's people welcomed.** Once the proof stands and people are in the
    messaging workspace, lead the company's administrator to send the company's agent
    one direct message: "Welcome everyone". The agent runs its person-welcoming
    procedure with each member: a short conversation that
    signs them in and sets up what is theirs to set up. It reports back to the administrator who was welcomed. Someone who joins
    later is welcomed the same way.
11. **Report to the operator.** In their words: the company's home and its
    repository, and whether the repository was created or already existed;
    the messaging and its state; each service's outcome from step 6; each outcome of
    step 9; who was welcomed; and every step still open with what it waits on.
12. **Turn on software building.** Run this when the operator asks for
    software or apps to be built for an onboarded company. Skip each part
    that already stands, so running it again changes nothing more.
    - **Where the company's software lives.** Ask the operator which GitHub
      organisation of the company's own its software starts in. Where the
      company has none, lead them to create one on GitHub (it is free); their
      part is done when its page opens for them. Record in the company's
      knowledge, as in step 3, that software building is turned on for the
      company, the organisation its software repositories start in, and that
      its people reach the coding assistant through its own app in their
      messaging workspace; then run step 8 for it. Skip this part when the
      company's knowledge already says so.
    - **The coding assistant's app.** Working in a separate worktree of the
      company repository (keeping the serving home on its reviewed default
      branch), declare a second connector named
      `tech`, of the same kind as the company's messaging connector, with a
      required channel `handle` (such as `@tech`), an optional `purpose`,
      `role: technical-coordinator`, `admit: admins_only` and `session_scope:
      conversation` (each direct message and channel thread then has its own
      session with the coding assistant), prepared and installed as step 5
      does: its own app in the company's workspace, set up one action at a
      time with the workspace's administrator, and its own tokens entered in
      the private secret entry under names of their own. After `instrukt
      config validate --company <key>` passes, commit the change in the
      worktree (allowing `pre-commit` to render and stage `AGENTS.md`, using
      `--exempt` for validated configuration-only commits per
      `general/policy/commits`), push the branch, and open its pull request for
      integration as step 8 does.
      Skip this part when
      `instrukt config get --company <key> connectors.tech` shows it declared
      and `instrukt config validate --company <key>` reports nothing for it.

## Outputs

- The company's private repository, generated or taken as it exists, checked
  out as its home on this computer, an adopted project with its settings
  validated.
- The company's knowledge, its services included, rendered, reviewed and
  handed to its repository's integrator, or reported as open.
- The company's messaging connector declared and connected, or reported as
  unfinished, and its services declared.
- The company's people welcomed, each with their accounts and first instructions.
- The proof of step 9 and the report of step 11.
- When software building is turned on: the company's software organisation
  recorded in its knowledge and the coding assistant's connector declared.

## Recovery

- **A person's message is not answered.** `instrukt events status` names the
  cause; correct what it names and have the person address the agent again.
- **A person is turned away.** Hold the connector against its kind's setup
  in `instrukt config schema --company <key> connectors.<kind>` and correct
  what differs; when it matches, report the person to the operator.
- **A messaging app lacks a permission.** After an upgrade a connector can go
  on serving while `instrukt events status` names a permission its app does not
  have yet. What needs that permission fails until it is granted.
  - Compare the app with the setup `instrukt config schema` shows for that
    company's connector, and prepare the exact change. Tell the company's
    administrator what the app can do with it that it could not do before.
  - Hand over to the person who may manage the workspace's apps: they add the
    permission in the provider's own settings and install the app again. You
    continue when they see the permission listed there as granted.
  - When the provider then shows another token than the stored one, its holder
    enters it through private entry under the name the connector already uses.
    It is never sent in a message. When the token is unchanged, nothing is
    entered.
  - The result is shown by use: `instrukt events status` no longer names the
    permission, and what needed it works. For reactions, ask someone from the
    company to write a test message, have the agent check it off, and let them
    confirm that the check mark is on that message.
- **A request to a service fails for the person.** The person hears only
  that their service could not be reached or refused them, or that a sign-in
  waits for them. Run `instrukt events status`. A company's own servers are
  served outside any session only, so lead the operator to run `instrukt mcp
  list-tools <server> --company <key>` in a terminal of their own: one action,
  the command you prepared, done when they give you its output. Act on what
  those name with the recovery of the service-connection procedure from step 6,
  and report what neither names as open. A sign-in not kept for the person is
  repeated with the account whose address their messaging workspace shows.
- **Instrukt's own diagnostic reached the person.** That part of the proof
  fails; report it to the operator with the words the person was given.
- **The rendering check fails.** It names the file and the reference; correct
  it, commit, and run step 8 again.

## See Also

- [ops/procedure/hosting](hosting.md)
- [ops/procedure/migration](migration.md)
- [ops/procedure/suspend-and-offboard](suspend-and-offboard.md)
- [general/procedure/technical-coordinator](../../general/procedure/technical-coordinator.md)
