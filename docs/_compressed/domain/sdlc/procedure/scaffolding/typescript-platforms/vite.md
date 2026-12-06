---
source_sha256: 0402b7a5502dd21cf3bec5cdbea114108a486be81e02cccede9da5cb9784fbcc
model: gpt-6.2-astra
---
- scope = internal tool UI, React SPA behind login; NEVER choose Vite for public-facing work -- no SEO support. Public content belongs to Astro, public apps to Next.js.
- MUST check current `npm create vite@latest` templates and Biome hooks-rule coverage first.
- MUST (1) scaffold via `npm create vite@latest --template react-ts`.
- MUST (2) use Biome alone for framework-neutral lint/format, enable `useExhaustiveDependencies` and `useHookAtTopLevel`.
- MUST (3) pair Hono service in its own flavor when API needed; NEVER grow bespoke backend inside SPA.
- MUST (4) wire standard buttons and CI; apply visual/smoke gates when meaningful page shapes warrant protection.
- MUST stop and reclassify against portfolio if SEO or public access required.
