---
source_sha256: 2c7c0bd419f92037213d902ee208efe2e85278c7ffae4deecc65c30b4119e333
model: gpt-6.2-astra
---
- scope = public SEO-first static content sites with optional server routes; app-class auth, payments or dashboards belong to Next.js.
- MUST check current `npm create astro@latest` options and adapter docs first.
- MUST (1) scaffold via `npm create astro@latest` with strict TypeScript template.
- MUST (2) run `astro check` inside `build` -- types gate every build.
- MUST (3) keep Astro ESLint/Prettier ecosystem per base ruling.
- MUST (4) use vanilla component scripts for interactive chrome; add UI-framework island (`client:only`) only for a flow genuinely needing one, with styling scoped to island.
- MUST (5) add Cloudflare adapter for server moments and server-render individual routes; NEVER switch whole site to SSR.
- MUST (6) use Astro i18n routing with `prefixDefaultLocale: false` for multilingual sites; frontend production baseline owns full i18n contract.
- MUST (7) wire baseline script buttons, sitemap integration, quality gates and CI before feature work; deliver static-first repo deployable to Cloudflare Pages/Workers.
- MUST stop and reclassify against portfolio if requirements keep pushing toward app-class (broad SSR, sessions).
