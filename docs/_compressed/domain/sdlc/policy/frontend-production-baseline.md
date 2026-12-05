---
source_sha256: 454ddf8b862f29f01fa381f6d8d08c22b57ac4476e1cc99d152fc4f50774a645
model: gpt-6.2-sol
---
- MUST silently deliver every applicable item without human request; greenfield intake asks only procedure's intake-owned questions.
## i18n (multi-language only)
- MUST use one source-of-truth catalog, other locales mirror shape exactly, type derived from source so missing key fails build; every reader-facing string in catalogs, never inline components.
- MUST localize slugs for every route, bidirectional path helpers, thin per-locale route wrappers around shared pages.
- MUST every page carry `canonical` + `hreflang` alternates (+ `x-default`).
- MUST language switcher use live pathname (pushState-safe); URL wins/updates stored preference; stored/browser preference redirects only bare root on arrival.
- MUST render dates/times/currency per locale through `Intl`, never hand-format.
## SEO/sharing (always)
- MUST decide one canonical host at intake; other host 301s preserving path/query.
- MUST localized per-page titles/meta descriptions; Open Graph + Twitter card meta every page; social image (1200x630).
- MUST generate sitemap from route tree; `robots.txt` points at it; favicon brand mark legible at 16px.
## Forms (always)
- MUST semantic HTML5: real `<form>`, `type="submit"` button (Enter submits), every user-data input `name`, correct `autocomplete` token and `type`/`inputmode`, real bound `<label>`, non-submit buttons inside form `type="button"`; working browser autofill = acceptance criterion, absence defect even if rendering correct.
- MUST specific per-field validation messages (never generic required message for malformed email), visibly mark required and say optional.
- MUST multi-step forms put step in URL, persist answers (localStorage) with graceful degradation, completion routable page not component memory.
- MUST date fields pair typed autofill-capable input with calendar picker with year/month dropdowns.
## Client state (always)
- MUST put every navigation state in URL; localStorage enhancement only with graceful degradation; back/forward never strand or duplicate state.
## Time/scheduling (when present)
- MUST derive slots from durations fitting availability windows; explicit choice control for variable durations.
- MUST page time prev/next with no hard forward cap; live data deterministic fallback/error states.
- MUST referrer-restrict client API keys enumerating EVERY origin: bare domain, www, preview domains, localhost dev ports.
## Quality gates (always, before feature work)
- MUST snapshot every page x theme against committed baselines; re-baseline in same commit as intended change (commit = approval).
- MUST walk built sitemap for visual URL set x themes (locales included), never hand-maintain route table; dropped sitemap page surfaces as vanished snapshot.
- MUST deterministic visuals: block external hosts in-test, disable animations, fix viewport/device scale.
- visual suite = local instrument, platform-keyed baselines; smoke suite = CI deploy gate: every page 200, stylesheet applied, zero console/page errors.
- MUST CI/CD from day one: deploy on push after gates.
## Accessibility (always)
- MUST semantic landmarks/heading order, image alt text, ARIA on interactive chrome, keyboard operation, visible focus.
## Standard buttons (always)
- MUST expose manager-agnostic `package.json` scripts: dev, build, preview, lint, format, typecheck, test, test:visual, test:visual:update, test:smoke; shadcn:add and shadcn:remove when shadcn in play.
- MUST five-line Makefile shim map button contract (`sdlc/policy/ci-pipeline-conventions`) onto scripts: `lint:`/`format:`/`test:` delegate package scripts, `e2e:` heavy suites -- documented checks/shared CI identical across repos.
- MUST vendor component libraries through CLI pinned as devDependency, driven by scripts; never hand-reconstruct registry components.
- scope = every frontend delivery (greenfield or major rework), skip i18n if single-language, scheduling if absent, all else always; exception = human explicitly labeled throwaway prototypes.
- MUST intake present baseline as silently delivered scope; missing applicable plan item = violation; build/commit reviewers treat absence as defect.
- MUST verify visual/smoke suites and script buttons before first deploy; missing suite remediation = `sdlc/procedure/setup-visual-regression`.
