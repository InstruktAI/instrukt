---
source_sha256: c902432758b786febdb670cc8d0b71ade9453ba9725ff9af06ed0b54429f9bb7
model: gpt-6.2-astra
---
- functional test = real caller surface (agent, user, peer process), entire chain with real in-process components, assert actual emitted contract.
- MUST enter CLI handler as command dispatches it | HTTP route via real client against app | state machine public driver/step (NEVER internal step) | event bus real envelope published and consumed | TUI screen/widget real update path.
- MUST assert surface output: printed output | emitted event | response payload | persisted artifact.
- MAY fake only process/network boundary: spawned subprocess (git, agent CLI), message broker (redis), outbound HTTP, model/LLM, filesystem location treated as external store; all in-process components real.
- NEVER judge by leading underscore; real entry handler e.g. `_handle_blueprint_affected` driven end-to-end with only subprocess faked is functional.
- unit test disguised as functional = internal non-surface entry with in-process neighbors faked | patched non-boundary collaborators | constructor default, model field shape, config-dict literal assertions (library owns) | return value/passthrough with no real branch | mock echo of supplied data.
- MUST admitted unbound internal interaction exercise real production components on both sides; doubles only outside claimed seam; double providing claimed result leaves interaction untested; complete scenario at real caller surface alone earns binding.
- NEVER scan source/filesystem to enforce structural rule -- forbidden meta-test.
- MUST enforce functional boundary by structural judgment at review as first-class gate; same call shape may be valid at one surface, invalid at another.
- MAY use forbidden directory name | filename pattern only as trivial backstop; NEVER present as enforcement -- false assurance.
- NEVER custom scanner grading functional vs unit per `sdlc/policy/definition-of-done-lanes` enforcement-placement order -- gameable lint-as-type-substitute.
- orchestration glue = handlers, state machines, adapters, projectors composed into behavior; isolated unit with neighbors faked stays green despite broken composition, resists refactoring; where compiler does not enforce unit correctness per language testing policy, agent-authored unit tests grade own code -> green-theater.
