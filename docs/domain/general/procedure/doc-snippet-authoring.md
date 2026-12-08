---
activation_trigger: 'Creating, changing, or retiring a snippet under `docs/system/`, `docs/domain/`, or `docs/project/` (incl. companions); not README/website prose.'
description: 'Check readiness/authority, then author or retire snippets.'
visibility: public
---

# Snippet Authoring — Procedure

## Required reads

- [general/policy/agent-facing-text](../policy/agent-facing-text.md)
- [general/policy/documentation-discipline](../policy/documentation-discipline.md)
- [general/policy/snippet-value-contract](../policy/snippet-value-contract.md)

## Goal

Establish authority and convergence before materializing documentation, then
create, update, or retire a snippet that meets the value contract, conforms to
schema, and loads specialized authoring rules only on demand (`general/principle/priming`).

## Preconditions

- For taxonomy snippets: target position and folder determined (step 1); run `instrukt docs schema <folder>` for exact section requirements, and read `general/spec/snippet-authoring-schema` on demand when creating a new position/domain, editing `index.yaml`/`schema.yaml`, or adding launch-root/subscription frontmatter.
- For company home knowledge: company repository available for branch or worktree authoring (Step 18).
- Authoring authority established in Step 0.

## Steps

For taxonomy snippets, authoring reads and edits the snippet's source file in the repository. `instrukt docs get` is for knowledge: it renders the snippet, filters pending content, and resolves references, so its output is not the file you are changing. Before committing taxonomy snippets, run `instrukt docs validate` on the authored docs. Sync refuses committed docs with findings and retains the previous publication; no pre-commit hook is installed.

0.  **Establish authoring authority, then earn the snippet.** Load this procedure
    when a snippet first enters consideration, before drafting its shape. A
    bounded dispatched brief or an original explicit authoring request supplies
    authority for its scope. Finding a bounded documentation-only fix to an
    existing snippet supplies authority to make it at once in a short-lived
    one-off worktree (`sdlc/policy/todo-creation-discipline`, Fix bounded
    findings in context); a company's agent reports instead, and a fix whose
    correctness is contested goes to the lifecycle. When the current human conversation began as
    exploration or design, authoring starts only after every active participant
    agrees the outcome and the human releases it for materialization. Silence,
    unilateral confidence, partial agreement, and automated checkpoint or
    approval output supply none. Until the gate opens, keep forming work in
    conversation or a non-authoritative scratchpad and stop before editing
    Git-tracked documentation on shared `main`.

    Once authorized, name the specific future-agent question this snippet
    answers and confirm it is not already answered by a one-minute source read,
    an already-loaded global policy or principle, the project's README, or an
    existing snippet. If you cannot name the question, or any of those already
    answers it, do not write the snippet — either skip it, or add a one-line
    entry under "See also" of an existing snippet pointing to the upstream
    source. Apply `general/policy/snippet-value-contract` rigorously: the default
    is **skip unless justified**, not "produce when applicable."

    **Pre-materialization sparring on high-consequence directive changes.** In a
    human-present authoring session, the author judges whether a directive
    change is consequential enough to be challenged before it is materialized
    from the scratchpad: it removes or relaxes a control, redirects what many
    agents do, or rests on a design nobody outside the conversation has tested.
    A change to the process layer (`sdlc/policy/process-change-authority`),
<!-- planned-change:system-bootstrap-and-on-demand-general -->
    directive text in `docs/general/` or `docs/domain/`, and promotion into an
<!-- change:system-bootstrap-and-on-demand-general -->
    directive text in `docs/system/` or `docs/domain/`, and promotion into an
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
    always-on set (`general/policy/documentation-discipline`) are where that
    is likely. A correction, a clarification, a rewording that keeps the rule,
    and a design that has already converged with an independent peer need no
    sparring. Where the author judges it warranted, consult one complementary
    peer (selected through `~/.instrukt/agents.yaml` under
    `general/procedure/orchestration` and invoked via
    `general/procedure/ai-to-ai-operations`) first. Use two exchanges: first
    send the problem, evidence and corpus pointers so the peer forms its own
    reading (`sdlc/policy/peer-invocation`); then send the draft and rejected
    alternatives to test for duplication, contradictions, layer bleed and
    unintended consequences. Direct the peer in its brief to inspect the cited
    sources, report its independent analysis and challenges in its reply, and
    return its findings to you. The peer is consulted, not a gating participant or a
    separate approval lane (`sdlc/policy/process-change-authority`): hold and
    ground any disagreement on evidence (`general/procedure/brainstorming`), and
    decide on evidence. This sparring does not replace post-commit independent
    review (`sdlc/procedure/lifecycle/work/review-commits`), which runs in a
    fresh session from coordinates only. Dispatched sessions never invoke a peer
    (`sdlc/policy/peer-invocation`).

<!-- planned-change:system-bootstrap-and-on-demand-general -->
1.  **Place the file at the correct path.** The path determines `id`/`type`/`scope`/`domain` (publication derives them; never author them in frontmatter). Choose the position first (`general/policy/artifact-scope`): `docs/general/` for what every agent on every computer needs, `docs/domain/<x>/` for one domain's body of knowledge, `docs/project/` for this project's own knowledge. Choose the folder whose overview the snippet belongs under. When creating a new domain, read `general/spec/snippet-authoring-schema` first (name it after what it is about, never `general` or `project`). In a project whose domain specs follow `sdlc/spec/domain-spec`, list a new design snippet in the owning domain spec or cross-cutting context map in the same change.
<!-- change:system-bootstrap-and-on-demand-general -->
1.  **Place the file at the correct path.** The path determines `id`/`type`/`scope`/`domain` (publication derives them; never author them in frontmatter). Choose the position first (`general/policy/artifact-scope`): `docs/system/` for minimal always-on bootstrap policies every session must hold before loading any domain, `docs/domain/<x>/` for an on-demand domain's body of knowledge (including `docs/domain/general/` for shared operating doctrine), `docs/project/` for this project's own knowledge. Choose the folder whose overview the snippet belongs under. When creating a new domain, read `general/spec/snippet-authoring-schema` first (name it after what it is about, never `system` or `project`). In a project whose domain specs follow `sdlc/spec/domain-spec`, list a new design snippet in the owning domain spec or cross-cutting context map in the same change.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
2.  **Author top-down for the reader's role.** Broader context points to narrower details, not the reverse. Name the role of the reader this snippet's load path reaches, and write the reality wanted from that role (`general/policy/agent-facing-text`). When writing an onboarding procedure, require `general/policy/onboarding` under `## Required reads` and name the result that returns each human handoff to the agent.
3.  **Add frontmatter.** Author `description` (required, one line) and `visibility` (when needed); never author `id`/`type`/`scope`/`domain`. Embed no repository-local identity: use semantic placeholders for computer, user, host, path, and topology values and direct readers to runtime discovery. Repository privacy is reviewed semantically, never by a prose scanner. Read `general/spec/snippet-authoring-schema` when adding specialized frontmatter (ADR fields, `delivered_by` for a brand-new pending snippet, `binding_reservations`, or launch-root fields).
4.  **Write H1 title with the taxonomy's type suffix.**
5.  **Required reads follow the folder and skill boundary.** Require the folder's overview when one exists (and this snippet is not it). Add a further read only when specific to this snippet and outside the overview's closure, naming it by id (`general/policy/referencing-doc-snippets`). In `## Required reads` and `## See Also`, write a same-repository reference as `- [<id>](<relative path>)` with exact id text and working-tree relative target; write another repository's reference as a plain id and a domain read as a bare domain name. Put shared prerequisites in the folder's overview (splitting the overview if readers need parts separately; never subtract).
    For any body selected for skill publication, establish its self-contained reference boundary before adding prerequisites or citations (`general/policy/referencing-doc-snippets`): inspect the complete declared authored body — every declared layer, the selected source documents, their transitive prerequisites, and the rendered selection — and retain its complete specialized instructions inside that skill rather than importing external collections or merely stripping an outside link without supplying the knowledge.
6.  **Match section schema.** Run `instrukt docs schema <folder>` for the target folder and author the sections it names for the snippet's type, starting from its skeleton.
7.  **Use subordinate headings cleanly.** Organize content inside valid H2 sections with `###` headings when they improve readability; do not flatten useful structure just to avoid internal headings.
8.  **Resolve rejected headings by downgrading first.** If validation rejects a heading, first ask whether it should be downgraded under an existing schema section rather than deleted or flattened.
9.  **Change a published snippet at its source.** What `instrukt docs get` prints is a published copy. Find the source via `instrukt docs index --domain <x>` (which prints the source checkout, published commit, and remote) or `instrukt docs get <id>` (which names the source file), edit that source checkout, and commit there.
10. **Commit to publish.** Authoring a working tree publishes nothing. Git hooks publish the committed state of `main` after commit, merge, rebase, or checkout, and `instrukt sync` republishes it. This step grants neither authoring nor commit authority.
11. **Curate `index.yaml` and project extension points on demand.** Leave a new snippet out of `index.yaml` by default so it stays discoverable on demand via `instrukt docs index`, `## See Also`, or a caller's `## Required reads`. Whenever adding or changing an `index.yaml` entry (`expanded`, `listed`, `agents`) or declaring/filling a project extension point, read `general/procedure/index-curation` and `general/spec/snippet-authoring-schema` first.
12. **Earn `activation_trigger` cues on demand.** Add an `activation_trigger` only when an agent must self-recognize the procedure from user intent or a situation it meets — never for procedures reached only through a workflow, dispatcher, or another procedure. Apply `general/procedure/index-curation` before adding or widening any trigger.
13. **Author pending changes or edit live parents with sibling companions safely.** Before editing any live parent `<stem>.md`, glob its stem (`ls docs/.../<stem>.*`) to check for sibling pending companions (`<stem>.<slug>.md`): mirror parent edits into any non-empty companion or coordinate ownership, and never write into a zero-byte retirement companion. Whenever authoring a **brand-new pending snippet** (`delivered_by` in frontmatter) or changing, aligning, ordering, or retiring pending carriers for a tracked repository todo (never overwriting live contracts ahead of delivery), read `general/procedure/pending-snippet-carriers` first.
14. **Every rule reaches its reason in one hop.** Every normative rule traces to its reason (naming the protected invariant or prevented failure, never restating the rule): `principle` and `policy` carry it in `Rationale` or one inline clause; `concept` in `Why`; `adr` in its decision-record sections; `procedure`, `spec`, and `design` carry no reasoning section and reach their reason solely by citing a `principle`, `policy`, or `adr` (`general/policy/snippet-value-contract`). A new why-less rule is a review finding; existing rules retrofit progressively on touch.
15. **ADR discipline (decision capture).** Specs, procedures, and principles describe current state with no reasoning logs. Default is no ADR; consult `general/policy/adr-discipline` before writing one.
16. **Every edit meets the value contract.** Step 0 decides whether a snippet earns existence; this step governs every changed region (including pending blocks). Hold each changed region against `general/policy/snippet-value-contract` (replace values/paths/examples/rules owned elsewhere with the owner's name or id; omit consumer restatement) and verify every citation in the edited file (`general/policy/referencing-doc-snippets`).
17. **Compose launch-root procedures on demand.** Whenever authoring or changing a procedure with launch-root frontmatter (`role`, `subscriptions`) or factoring large routes into sub-procedures, read `general/procedure/procedure-composition` and `general/spec/snippet-authoring-schema` first.
18. **Company home knowledge.** A company repository's knowledge is its ordinary project position selected by id in `docs/project/index.yaml`, validated by `instrukt docs validate` (`general/spec/snippet-authoring-schema`), and subject to Step 5's self-contained skill boundary. When authoring company home knowledge or company-facing shared instructions, read `general/principle/agent-boundaries` and keep company knowledge inside company business facts, operating policies, and documented company-side routes with zero platform leakage. Author routine knowledge updates on a separate branch or worktree (keeping the serving company home checkout on the reviewed default branch) and route through independent review before integration (`general/policy/commits`, `general/policy/documentation-discipline`).

**Compressed units of the sources you change.** A source selected by its position's compression scope carries a compressed unit (`general/spec/snippet-authoring-schema`). Renew every stale or missing unit and remove every orphaned unit in the same worktree using `general/procedure/compressed-unit-authoring` before commit review (`instrukt docs units`, using target-slug mode in `<slug>/work` for pending todo docs — see its built-in help for exact flags).

## Outputs

- New or updated snippet with valid structure, citations, and current compressed units.

## Recovery

- If `instrukt docs validate` or `instrukt docs units` reports findings, fix them and rerun both commands.
