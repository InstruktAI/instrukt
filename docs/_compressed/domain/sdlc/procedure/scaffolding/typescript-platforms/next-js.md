---
source_sha256: 3485d3d6badc282777878d9b35ff9c6f25e5822ee22b780127f6c47b985f6c54
model: gpt-6.2-astra
---
- scope = full applications only when auth, payments, dashboards or per-user rendering justify complexity; content-first work belongs to Astro.
- MUST check current `create-next-app@latest` options, React Compiler status and App Router guidance first.
- MUST (1) scaffold with `create-next-app@latest`; App Router only.
- MUST (2) keep ESLint + Prettier per base; extend Next.js-managed `tsconfig`.
- MUST (3) enable React Compiler when current Next.js release marks it stable for project needs.
- MUST (4) deliver container on itsUP; add Dockerfile with standalone output and wire repo to `Morriz/itsUP` `reconcile.yml`, `secrets: inherit`, `APP_NAME` set.
- MUST (5) wire applicable frontend baseline branches (SEO, forms, gates, buttons) and CI before feature work.
- MUST reclassify to Astro before writing features if app-class requirements evaporate during intake.
