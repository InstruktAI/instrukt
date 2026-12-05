---
source_sha256: f618535dce528db822f8f4db8a80ee6f9296c0e44261c3e6f16092ae2e58bb3a
model: gpt-6.2-sol
---
- compatibility regime = determined by who consumes shape, not storage location.
## External contracts
- external = independent consumers cannot roll forward atomically (API payloads/contracts, WebSocket events, hook payloads, tool interfaces, multi-version fleet contracts); scope includes all consuming repos/adapters.
- MUST preserve compatibility by default, NEVER break in non-major release; evolve shared shape additively until slowest consumer catches up; readers tolerate unknown fields.
- MUST retire through explicit deprecation window: mark old surface, keep serving throughout window, document before merge what breaks, affected parties, migration path and rollback plan; make compatibility decisions visible in PR/release notes.
- MUST update tests and contract docs in same payload-contract change.
## Owned internal data
- owned = no independent consumer; project wholly owns and can roll forward at will (persisted aggregate state, config docs, artifact bodies, any migrated rather than exposed stored shape).
- MUST migrate stored shape to current contract before any domain code consumes it; domain code knows latest shape only.
- MUST use platform migration mechanism (eager step | lazy migrate-on-read where platform provides upcaster), delete old-shape handling -- no lasting second path.
- NEVER branch domain logic for old owned shapes; compatibility branch = defect; only if forward migration genuinely unavailable and tolerance unavoidable MAY isolate interim debt behind migration boundary, never permanent fork.
- NEVER pin superseded owned shape in tests; assert current contract, golden-fixture test per vN -> vN+1 migration; remove retired-shape tests with dead paths.
## Upgrade steps
- MUST record changes running installation cannot absorb by forward migrations alone (required setting/credential, outside system preparation, conversion needing backup first) in root `UPGRADING.md` under shipping version in execution order.
- MUST reject external contract changes missing compatibility analysis; require migration notes for intentional breaks; tests for unchanged and changed paths when external behavior touched.
- MUST reject old owned-shape branches where forward migration is contract, and tests pinning superseded owned shapes; paradigm-fit and tests review lanes enforce.
- MAY break external contract for emergency security fix only if no safe compatible alternative, with explicit release communication note and immediate migration guidance.
