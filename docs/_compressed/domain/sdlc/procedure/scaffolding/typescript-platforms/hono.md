---
source_sha256: 764d2265fd1b6cacc4020b797cb73bdc096b9f8d1b58e2ec684ae47920109aa4
model: gpt-6.2-astra
---
- scope = public API/functions, lightweight HTTP endpoints on Cloudflare Workers free tier (microsecond starts, no servers); long-running processes or Postgres-class storage point to itsUP.
- MUST check current `npm create hono@latest` templates and Wrangler docs first.
- MUST (1) scaffold with `npm create hono@latest` (cloudflare-workers template).
- MUST (2) use Biome for framework-neutral repo and strict TypeScript per base.
- MUST (3) use Workers free-tier resources as needed: KV for config/cache, D1 for SQLite-class storage, R2 for files, cron triggers for schedules.
- MUST (4) develop locally and deploy via Wrangler; use Wrangler secrets, NEVER commit secrets.
- MUST (5) wire standard buttons (`e2e` exercises deployed-shape endpoints), gates and CI deploy via `deploy-cloudflare` reusable workflow.
- MUST reclassify delivery to itsUP if Workers limits exceeded; keep Hono -- also runs on Node.
