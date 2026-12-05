---
source_sha256: fa671b49a9f4d43fea7bd65efa32a9ed3f992a02bb4e7381acc5c5e600931a60
model: gpt-6.2-astra
---
- scope = all TypeScript production diagnostics, including frontend, commands, services and tooling.
- MUST use declared structured logger with context in fields; NEVER preformat via template literals or string concatenation when logger accepts fields separately.
- NEVER use `console.log`, `console.warn`, `console.error` or temporary console probes for production diagnostics.
- MUST route user-visible command/application output through declared presenter or output abstraction; NEVER use diagnostic logger for it.
- MUST follow `sdlc/policy/observability` for levels, sensitive data, identifier integrity and boundary coverage.
- enforcement = reviewers reject direct console diagnostics and preformatted field context; project TypeScript linter enforces direct-console restrictions where native rules can express them.
