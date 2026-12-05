---
source_sha256: f3a49a1e05471a3f72a52920673f92429233b0c900e2b06b571e6e30a16f7373
model: gpt-6.2-astra
---
- preconditions = delivery portfolio and applicable baseline policies loaded; any design handoff (design-spec, art, HTML prototypes) and named reference repo available.
### 0. Adopt before build
- MUST before harvesting/scaffolding run `general/procedure/technical-coordinator` ladder: existing SaaS/tools over MCP, self-hosted OSS over MCP before custom software; enter Step 1 only if custom build selected (`general/principle/grounding`).
### 1. Harvest before asking
- MUST read handoff, reference repo and supplied content; present derivable answers as assumptions to veto, never open questions.
### 2. Reference-parity audit
- MUST for named reference enumerate every capability (routes, i18n, SEO plumbing, forms, integrations, tests, CI) in adopt/adapt/drop matrix; parity default, explicit human sign-off per drop. Attach to brief; verify line-by-line before done.
### 3. Classify workload
- MUST classify against delivery portfolio table; propose flavor and delivery target with one line of reasoning.
### 4. Run question rounds
- MUST ask closed human-owned questions once up front with proposed defaults (taste/business/brand); each answer unlocks/kills branch. Execute unlocked branches fully without further questions; never ask what handoff/reference/baseline answers.
- identity/content = harvest product, audience, emotional register from design spec; establish first-person speakers/surfaces vs system voice elsewhere, copy vetoes/tone, suppliers of copy/translations/photos; legal pages needed -> localized slugs, formal-instrument voice, footer links.
- languages = multilingual yes/no; yes -> languages, default, untranslatable brand terms, full i18n baseline.
- reach = canonical bare/www host (other 301s), propose meta description drafts in human's brand voice, photo vs generated social brand card, analytics and consent implications, light only vs light+dark.
- interaction = forms, service/email/API destination, post-send experience; form vs direct messaging/mail/social. Booking yes/no; yes -> availability source, request vs instant, fixed/variable duration, price visibility, full scheduling branch. Auth/payments/dashboards -> revisit app classification.
- operations = confirm portfolio hosting target, registrar/DNS plan; MUST inventory existing DNS records before any nameserver change; mail routing and SPF/DMARC for email domains. Enumerate all allowed origins for third-party keys (bare, www, previews, localhost); owner-readable README and operational config table.
- MUST rerun step 3 and re-present brief on invalidated classification; unanswered question -> record assumption in brief and proceed.
### 5. Present brief
- MUST present classification, parity matrix if applicable, answers, assumptions and activated branches as definition-of-done contract; baseline items delivered scope, never questions. Approval -> normal prepare/PRD machinery; deliver baseline defaults silently.
### 6. Create project then scaffold
- MUST create folder and git repo then run `instrukt init` there: `instrukt.yaml` takes `project` slug from folder, `docs/project/` with `index.yaml`, hook sections, and when sdlc published locally `docs/project/schema.yaml` copied from sdlc schema; never overwrites.
- MUST aim flavor's own generator at existing folder; wire gates/buttons and CI before feature work. Python -> `sdlc/procedure/scaffolding/python`; Rust -> `sdlc/procedure/scaffolding/rust`; TypeScript -> `sdlc/procedure/scaffolding/typescript` plus platform snippet `sdlc/procedure/scaffolding/typescript-platforms/astro` | `sdlc/procedure/scaffolding/typescript-platforms/next-js` | `sdlc/procedure/scaffolding/typescript-platforms/node-js` | `sdlc/procedure/scaffolding/typescript-platforms/vite` | `sdlc/procedure/scaffolding/typescript-platforms/hono`.
- MUST for sites follow `sdlc/procedure/setup-visual-regression`; bootstrap live substrate via `sdlc/procedure/verification-bootstrap` (`sdlc/policy/live-verification`); finish every flavor by documenting project quality commands for procedures.
