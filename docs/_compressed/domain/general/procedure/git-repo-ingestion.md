---
source_sha256: fe8f42c280c2aab259e15f9ff41bd10807206959f93b29bcef84cc1a6439273f
model: gemini-4-neon
---
- goal = answer research objective from source, reuse external checkout and ground in revision read (`general/principle/grounding`).
- preconditions = Git available, repository reference and source lookup question known.

## Steps

1. MUST resolve reference to host, owner and repository; inspect `~/.instrukt/cache/git/<host>/<owner>/<repo>/` before cloning; existing path must be intended repository, report conflicting occupant and preserve it (`general/principle/trust-and-guardrails`).
2. MUST use plain git; clone into fixed location when absent; for existing checkout inspect status and remotes, preserve local changes and report before updating; if clean record HEAD, refresh upstream refs with `git fetch`, update by fast-forward only with `git pull`, record resulting HEAD; read current command contracts for option syntax (`general/policy/command-contract-read`); if HEAD detached select upstream default branch before pulling; preserve revision explicitly needed by research.
3. MUST use native file and search tools on relevant README, docs, examples and implementation; record source paths and revision supporting answer (`general/principle/grounding`).
4. MUST for multi-session research or collaborative notes find or join living workspace via `general/procedure/living-workspace`, link repository and record full commit revision read in workspace source record via `instrukt workspace record` (`general/spec/source-records`), revise topical findings in place and link from entry; quick source lookup -> answer directly (`general/spec/living-workspaces`).
5. MUST deliver answer with source evidence and unresolved gaps.

## Outputs

- output = reusable plain-git checkout in fixed clone cache and source-grounded answer; durable evolving notes in subject's selected workspace.

## Recovery

- MUST on clone or fetch failure report failing operation, check repository identity and network access before retry.
- MUST when local changes or diverged branch prevent fast-forward preserve checkout, report state and resolve with owner; use known revision only if still supports question (`general/principle/trust-and-guardrails`).
- MUST when existing notes no longer match source revisit affected findings against chosen revision and update workspace map (`general/procedure/living-workspace`).
