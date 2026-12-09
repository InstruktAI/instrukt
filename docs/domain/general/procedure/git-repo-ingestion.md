---
activation_trigger: External repository source is needed locally for analysis, or an existing cached checkout needs reuse or updating.
description: Find and reuse external source in the fixed plain-git clone cache, with durable notes in a living workspace only when warranted.
visibility: internal
---

# Git Repo Ingestion — Procedure

## Goal

Answer the research objective from repository source, reusing the external
checkout and grounding the answer in the revision read
(`general/principle/grounding`).

## Preconditions

- Git is available and the repository reference is known.
- The question the source lookup must answer is known.

## Steps

1. **Find the checkout first.** Resolve the reference into host, owner and
   repository. Inspect its fixed location at
   `~/.instrukt/cache/git/<host>/<owner>/<repo>/` before cloning. An existing
   path must be the intended repository; report a conflicting occupant and
   preserve it (`general/principle/trust-and-guardrails`).
2. **Use plain git.** Clone into that location when absent. For an existing
   checkout, inspect its status and remotes. Preserve local changes and report
   them before updating. For a clean checkout, record HEAD, refresh upstream
   references with `git fetch`, update by fast-forward only with `git pull`,
   and record the resulting HEAD. Read the current command contracts for option
   syntax (`general/policy/command-contract-read`). When HEAD is detached,
   select the upstream default branch before pulling; preserve a revision the
   research explicitly needs.
3. **Read the source directly.** Use native file and search tools against
   README, documentation, examples and the implementation relevant to the
   question. Record source paths and the revision supporting the answer
   (`general/principle/grounding`).
<!-- planned-change:restore-company-analysis -->
4. **Retain evolving knowledge when warranted.** For multi-session research
   or collaborative notes, find or join a living workspace through
   `general/procedure/living-workspace`, linking the repository and revision.
   Revise topical findings in place and link them from the entry document.
   A quick source lookup produces its answer directly
   (`general/spec/living-workspaces`).
<!-- change:restore-company-analysis -->
4. **Retain evolving knowledge when warranted.** For multi-session research
   or collaborative notes, find or join a living workspace through
   `general/procedure/living-workspace`, linking the repository and recording
   the full commit revision read in the workspace's source record through
   `instrukt workspace record` (`general/spec/source-records`). Revise topical
   findings in place and link them from the entry document. A quick source
   lookup produces its answer directly (`general/spec/living-workspaces`).
<!-- /planned-change:restore-company-analysis -->
5. Deliver the answer with its source evidence and any unresolved gaps.

## Outputs

- A reusable plain-git checkout in the fixed clone cache and a source-grounded
  answer; durable evolving notes use the workspace selected for their subject.

## Recovery

- **Clone or fetch fails.** Report the failing operation and check repository
  identity and network access before retrying.
- **Local changes or a diverged branch prevent fast-forward update.** Preserve
  the checkout, report its state and resolve it with its owner. Use the known
  revision only when it still supports the question
  (`general/principle/trust-and-guardrails`).
- **Existing notes no longer match the source.** Revisit the affected topical
  findings against the chosen revision and update their workspace map
  (`general/procedure/living-workspace`).
