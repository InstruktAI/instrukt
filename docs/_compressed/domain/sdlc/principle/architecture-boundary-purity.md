---
source_sha256: 45679b924e16224abdf2d85675d93d562d4f51c1eb067ebdc361253e90a8939a
model: gpt-6.2-sol
---
- MUST express core intent in domain terms, never transport/UI terms; translate at edge, keep core interface-agnostic -- portability across adapters/transports, independent evolution.
- MUST place domain policies in core, not adapter-specific conditionals.
- MUST model core types as domain meaning, not presentation formats.
- MUST express errors in domain language and map at boundary.
- strict seams vs translation layers/boilerplate and tempting rapid-prototype shortcuts.
