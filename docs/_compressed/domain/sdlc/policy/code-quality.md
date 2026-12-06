---
source_sha256: e30df765c670774edcfa362c1a1153925420ada1705c7220497b091cf865a4e7
model: gpt-6.2-sol
---
- MUST honor repo config and conventions.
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
