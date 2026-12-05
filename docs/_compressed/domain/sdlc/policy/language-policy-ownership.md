---
source_sha256: c2b03f1952acc92e18230f36b926a29abcbd05c00c730bf2f62c7eb806b69abd
model: gpt-6.2-astra
---
- scope = all global sdlc snippets and project-scoped extensions; prose, examples, tables, commands and review instructions directing implementation | verification.
- generic sdlc owner = cross-language principles, outcomes and invariants (immutability, explicit state, structured observability, boundary validation, scenario-bound verification).
- MUST keep generic examples language-neutral; NEVER prescribe language constructs, libraries, runners, markers, filenames, compiler features, checkers or commands in generic contract -- concrete mechanisms have one owner.
- language policy owner = syntax, type constructs, standard-library choices, third-party libraries, package/task runners, file names, test markers, compiler capabilities, checker configuration and exact enforcement commands.
- MUST state language rule once at owner; generic policies and cross-language procedures reference it. Language policy MAY depend on generic contract and explain realization; mechanics stay language-owned.
- MUST place nonportable language-specific project exception | convention in project scope.
- MAY detect language, name applicable policy, route to its commands/conventions; routing coordinator may list supported languages or map manifests to owners. NEVER copy owner behavior.
- MUST author missing language owner | project declaration before prescribing uncovered mechanism -- generic fallback cannot assume ownership.
- agent-executable example = directive; syntax and named tools decide owner as for prose.
- MAY retain concrete generic example only if language incidental, explicitly non-normative and substitution preserves instruction; otherwise move to language owner.
- MUST have authors/reviewers reject wrong-owner directives and require language owner to carry them; changed language file -> load applicable core, testing and tooling policies, cite owning policy in findings; coordinator review verifies routing without copied mechanics.
- MUST judge ownership semantically; NEVER let keyword scanners or prose graders decide.
- MAY name languages, manifests or tools for comparison, support discovery or routing without duplicating behavior; descriptive migration examples may name source/target languages when transition itself is subject.
