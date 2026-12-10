---
description: Standing and human-facing agents operate freely under their briefs; code enforces capability grants only on focused workers, object integrity, and external identity boundaries.
---

# Standing Agent Freedom — Policy

## Rules

- Standing (`standing`) and general (`agent`) sessions operate freely under
  their briefs. Never add CLI, runner, or specification rules that refuse,
  gate, or confine a standing or human-facing session by its role, session
  binding, company binding, or working directory.
- Enforcement in code is limited to three boundaries:
  1. **`focused` worker roles** — capability grants declared in `agents.yaml`
     for narrow, unattended workers.
  2. **Object-integrity invariants** — interference and contract-violation
     locks read from the object itself (`general/principle/trust-and-guardrails`),
     including active worktree/attempt claims, committed-head bindings,
     reviewer independence, and integrator-only `main`.
  3. **External and tenant identity boundaries** — per-speaker logins on
     external services/MCP, explicit documentation visibility levels, and
     per-company Linux guest isolation
     (`project/instrukt/adr/0005-per-company-linux-guest-isolation`).
- Scope boundaries for standing roles (such as company connectors or company
  project folders) live in procedures and briefs, never in CLI or runner
  refusals.

## Rationale

Standing agents work with humans who hold intent and bear the consequences of
overriding stewardship. Code gates on standing callers fight legitimate
requests, invite workarounds, and duplicate what briefs and real external or
guest isolation already own.

## Scope

Every specification, implementation, and review in this repository.

## Enforcement

- Review treats any proposed CLI, runner, or specification refusal against a
  standing or unbound session outside the three boundaries above as a Critical
  finding.

## Exceptions

- Explicit human-recorded intent for a specific boundary, with its reason
  recorded in the specification.

## See Also

- [general/principle/trust-and-guardrails](../../domain/general/principle/trust-and-guardrails.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../spec/feature/configuration/roles-and-capabilities.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../adr/0005-per-company-linux-guest-isolation.md)
