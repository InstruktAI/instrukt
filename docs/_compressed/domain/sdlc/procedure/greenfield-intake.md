---
source_sha256: 653a0bb4d026d863ce9ff97aa31391fe9068b021754df610c3f4a27f8a8ade69
model: gemini-4-neon
---
- preconditions = delivery portfolio and applicable baseline policies loaded; any settled marketing strategy (`project/<slug>/concept/marketing-strategy` or living workspace), design handoff (design-spec, art, HTML prototypes) and named reference repo available.
### 0. Adopt before build
- MUST before harvesting/scaffolding run `general/procedure/technical-coordinator` ladder: existing SaaS/tools over MCP, self-hosted OSS over MCP before custom software; continue only if custom build selected (`general/principle/grounding`).
- MUST for public-facing custom builds (website, landing surface, public-facing product) lacking settled positioning, audience bindings or voice run positioning and strategy via `marketing` domain before scaffolding and carry settled decisions into brief; internal tools, backend services and process-only apps skip directly to Step 1.
### 1. Harvest before asking
- MUST read any settled marketing strategy (`project/<slug>/concept/marketing-strategy`), non-authoritative living workspace notes, design handoff, reference repo and supplied content; present derivable answers as assumptions to veto, never open questions.
### 2. Reference-parity audit
- MUST for named reference enumerate every capability (routes, i18n, SEO plumbing, forms, integrations, tests, CI) in adopt/adapt/drop matrix; parity default, explicit human sign-off per drop. Attach to brief; verify line-by-line before done.
### 3. Classify workload
- MUST classify against delivery portfolio table; propose flavor and delivery target with one line of reasoning.
### 4. Run question rounds
- MUST ask closed human-owned questions once up front with proposed defaults (taste/business/brand); each answer unlocks/kills branch. Execute unlocked branches fully without further questions; never ask what handoff/reference/baseline answers.
- identity/content = product identity and users (what it is, who uses it, core purpose, emotional register; for public-facing projects harvest positioning, audience bindings and voice from settled `marketing-strategy` or living-workspace decisions, establishing via `marketing` domain first when absent); voice law, copy vetoes and tone rules (who speaks first person on which surfaces, system voice elsewhere, client-specific copy vetoes and tone rules; harvest from `marketing-strategy` when project passed through `marketing`, ask here for internal tools and process-only apps that skip `marketing`); suppliers of copy/translations/photos; legal pages needed -> localized slugs, formal-instrument voice, footer links.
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
- MUST for sites follow `sdlc/procedure/setup-visual-regression`; bootstrap live substrate via `sdlc/procedure/verification-bootstrap` (`sdlc/policy/live-verification`); finish every flavor by documenting project quality commands for procedures; when pre-build positioning for a public-facing project settled in a living workspace, extract those settled decisions into the new project once `instrukt init` creates it, following `general/procedure/living-workspace` extraction and the `marketing` domain's positioning procedure.
