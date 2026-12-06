---
source_sha256: 9d697677e780fef3ac171cfa0d0166455aef3801324f605826a47e4b48617043
model: gpt-6.2-astra
---
- scope = framework-neutral Node.js glue services and CLIs; prefer Hono for public HTTP APIs, Rust for long-running unattended daemons.
- MUST check current Node LTS and native TypeScript execution status first.
- MUST (1) use native ESM throughout and strict TypeScript per base.
- MUST (2) use Biome alone for lint and format in framework-neutral repo.
- MUST (3) run development with `tsx` or native Node type-stripping when stable.
- MUST (4) ship proper exit codes and `--help` for CLIs; typed env/config and structured logging for services.
- MUST (5) wire standard buttons and CI.
- MUST reclassify public API to Hono or daemon to Rust before further growth.
