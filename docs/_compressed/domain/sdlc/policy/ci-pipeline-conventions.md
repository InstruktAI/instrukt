---
source_sha256: 75349e0129848548c2076be50b39a4ac1423723e8133f6895cd08931c3b20816
model: gpt-6.2-astra
---
- scope = all CI repos, all flavors; required CI checks gate merge.
- MUST expose fast, every-change Makefile agent loop `lint`, `format`, `test`, `install`; document commands in project docs, procedures run them.
- MUST keep `make test` the fast in-process functional suite; NEVER separate `test-functional`. MAY add private targets (`test-agents`, `coverage`).
- MUST expose delivery lane `make e2e` wherever heavy verification or delivery gate exists (every deployed site/service); exercise built/deployed shape through real interfaces, heavy suites gate delivery; CI only routine caller. Pure libraries/scripts MAY omit.
- MUST compose repo-blind fast job `make lint test`, gate job `make e2e`, deploy after both; deployed repo missing target or CI invocation fails review.
- MUST frontend Makefile delegate thinly to `package.json` scripts -- single cross-language interface. Site smoke suite implements `e2e`; visual snapshots local only, platform-keyed baselines, never CI tier.
- MUST look in organisation's shared workflows repository before writing pipeline logic; generic CI lives there, public button-contract reference `InstruktAI/workflows`.
- MUST within organisation compose generic jobs at released version; local plumbing owns triggers, permissions, inputs, secrets. MAY run project jobs alongside/after shared jobs.
- PREFER unchanged shared workflow; improve upstream for all consumers. MAY diverge locally for justified need (urgent fix, experiment, upstream-bound improvement); declare reason and way back.
- project-owned YAML = project-domain knowledge (own deployment target, unique release process); shared workflows repo owns its own YAML outright.
- MUST aim for caller compatibility; incompatible change -> new release for deliberate adoption; only shared repo's release process moves release reference.
- MUST across organisations pin workflows/actions to reviewed full commit, review each update (automated review permitted); shared repo pins all third-party actions likewise -- pin holds transitively.
- PREFER pinned upstream; MAY fork for behavior outside upstream scope, internal-only CI policy or independence from upstream existence; deliberately maintain fork as own shared repo. Contribution fork -> return to pinned upstream once landed.
- MUST pass only job-required secrets/permissions, never all by default. Security lane judges cross-organisation references/secrets/permissions; paradigm-fit existing-path check judges composition/divergence (`sdlc/policy/definition-of-done-lanes`).
- MUST download pinned outside tool/server/package once via pipeline-native cache step keyed on pin, only on cache miss; repeated per-run downloads or machinery beyond that one step fail review.
