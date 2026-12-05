---
source_sha256: 2be6a15c944f69b5fb82b7ac83897f61b119c11fa19d640ae4a710289e14b68f
model: gpt-6.2-sol
---
- MUST classify workload at intake; blessed flavor and delivery follow classification, never framework choice.
- content site = public pages, SEO, content-first (with | without server moments) -> Astro (optional Cloudflare adapter) -> Cloudflare Pages/Workers.
- full application = auth, payments, dashboards, per-user rendering -> Next.js -> Container on itsUP.
- internal tool UI = SPA behind login, SEO irrelevant -> Vite + React (+ Hono API) -> itsUP | Cloudflare Workers.
- public API / functions = headless HTTP endpoints -> Hono -> Cloudflare Workers.
- systems / daemons = unattended months, no UI, expensive failure -> Rust -> self-hosted (itsUP / native).
- automation / scripts = one-shot | scheduled glue, ML tooling -> Python -> wherever they run.
- Python service with HTTP surface = Python-native ML inference, scientific stack | existing Python library wrapping needing HTTP -> FastAPI -> Container on itsUP.
- MUST use Astro across content spectrum; server adapter turns any route into Worker function; NEVER jump to Next.js for content plus backend.
- MUST reserve Next.js for app-class requirements; NEVER default -- server components, caching, churn cost.
- NEVER use Vite public-facing -- no SEO story; internal tools only.
- NEVER use Rust for websites | one-off scripts -- iteration cost; TypeScript owns web, Python glue.
- MUST use Hono on Workers for public APIs/functions; FastAPI only if Python-native workload needs HTTP, dependencies select it not endpoints; NEVER general API flavor.
- MUST default cloud to Cloudflare free tier (Workers ~100k requests/day, KV, D1 SQLite-class, R2, cron triggers); long-running processes | Postgres-class storage | private infra | native binaries | CPU beyond Worker budget -> itsUP container in row's flavor.
- portfolio = deterministic greenfield classification and reviewer delivery contract.
