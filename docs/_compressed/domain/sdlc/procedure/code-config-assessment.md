---
source_sha256: f89a1f23538be93ba5c0c33942fcbc94500bb33b2b6f076813711e86344d0c29
model: gpt-6.3-astra
---
- goal = self-contained working project toolchain, discoverable quality commands; reassessment preserves defensible project choices.
- MUST start at project root, establish current state before changes, read applicable language policies and existing toolchain; project owns commands, instrukt runs none and mandates no tool.
- MUST 1. Find and document install, lint, test and format commands beside tooling in project docs; commands run project-declared/provisioned tools, map each suite to command and caller, in CI projects apply `sdlc/policy/ci-pipeline-conventions` to fast loop and delivery gate. NEVER add `actions` to `instrukt.yaml`, create empty check or invent suite for a name.
- MUST 2. Assess project quality tools/config, preserve deliberate evidenced choices; instrukt owns no quality tooling or blessed template. Fix code/config debt, never disable checks or add suppressions for green; proposed relaxation of quality-defining config requires independent review gate.
- MUST 3. Verify every retained setting/check works, active toolchain delivers each displaced hook/file's intended effect, and git cannot accidentally pick up secrets/generated output.
- MUST 4. Align documented checks with actual source/configured tests; `instrukt config validate` confirms valid `instrukt.yaml`; `instrukt hooks status` confirms instrukt hook sections; preserve adjacent project-owned hook behavior.
- MUST 5. Prove from clean project environment: install succeeds -> unscoped lint succeeds -> test succeeds if development suite configured. Establish expected project-declared tools actually ran from project environment; repeat install when changed declarations require it. CI projects -> measure fast loop against budget, trace delivery checks to blocking gates, identify candidate-only evidence due at integration, confirm results at assigned stage.
- MUST 6. Commit complete coherent assessment only after pre-commit proof green -> route required independent review. Required CI gates integration. Human-owned decision blocking completion -> finish independent work, leave dependent assessment incomplete, report decision and consequence; never treat as approval of technical mechanism.
- final report = install, unscoped lint and applicable test outputs, measured cost and delivery evidence or outstanding CI checks where CI applies, tools actually run and where resolved, material technical decisions, unresolved blockers; passing exit alone insufficient.
- MUST repair declaration | invocation on unprovisionable tool or inert check -> repeat applicable proof; NEVER substitute ambient tool or weaken gate.
