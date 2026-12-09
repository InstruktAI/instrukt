---
source_sha256: 612b2861c9a3478b78d28b4a144625ab87a6b9fe05d2feab607b59d13f1383e2
model: claude-fable-5-2
---
- MUST honor repo config and conventions.
- MUST read core and testing policies of each language whose code the task touches before writing it (`sdlc/policy/<language>/core`, `sdlc/policy/<language>/testing`, where language has them); read `sdlc/principle/design-fundamentals` before architectural or structural decision, `sdlc/policy/ci-pipeline-conventions` before adding or changing a pipeline -- rules a change is judged by, not a remembered version.
- MUST shape delivery through preparation design focuses in `sdlc/policy/preparation-artifact-quality` before selecting mechanisms.
- MUST encode invariants explicitly, validate at boundaries, preserve contract fidelity across all call chains.
- MUST keep responsibilities narrow, interfaces explicit.
- MUST put each domain rule in single bounded-context owner and access only via published contract.
- MUST fail fast on contract violations with clear diagnostics.
- MUST keep state ownership explicit and observable.
- PREFER simple readable implementations over cleverness.
- MUST test changes or explicitly justify untested changes.
- MUST avoid hidden side effects, document mutation and I/O explicitly.
- MUST express intent in types, narrow types at boundaries.
- scope = all production code, scripts, automation impacting users or data.
- MUST pass automated lint, typecheck, tests before merge.
- MUST review contract clarity, error handling and test coverage; reject wrong-context behavior, duplicated owner policy in consumer, direct access around owner contract.
- MAY bypass normal breadth for emergency fixes with explicit incident notes and follow-up tasks.
