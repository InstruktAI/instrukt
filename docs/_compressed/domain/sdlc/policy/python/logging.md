---
source_sha256: 92d9bb56c2ed2f5712522fdf336abd610789e56eadb180ae6a1d9cca27e22a42
model: gpt-6.2-astra
---
- scope = Python services/scripts emitting logs; Python owns logger, configuration, file location and level environment wiring.
- MUST follow `sdlc/policy/observability` for levels, observation-record admissibility, fields, never-log, identifier integrity and boundary coverage.
- MUST 1. Configure PyPI `instruktai-python-logger`, module `instrukt_ai_logging`, exactly once at process start with `configure_logging(...)`: `from instrukt_ai_logging import configure_logging` -> `configure_logging("myapp")`.
- log root = controlled only by `XDG_STATE_HOME`, no per-invocation override; single primary file/service `$XDG_STATE_HOME/instrukt-ai/{app}/{app}.log`, unset -> `~/.local/state/instrukt-ai/{app}/{app}.log`.
- NEVER persist session-scoped | scratchpad directory in `XDG_STATE_HOME` or any log-path env var in shared file (`.env`, service plist, checked-in config) -- later processes including production daemons inherit disappearing destination.
- MUST 2. Use shared logger and structured logfmt-style `key=value` pairs; prefer pairs over interpolated strings: `from instrukt_ai_logging import get_logger` -> `logger = get_logger(__name__)` -> `logger.info("job_started", job_id=job_id, user_id=user_id)`.
- MUST remove direct `print` and temporary `logging` probes from production diagnostics | convert to shared logger at contract-assigned level.
- MUST 3. Set `{ENV_PREFIX}_LOG_LEVEL` for app-prefix loggers and third-party filters as needed; `{ENV_PREFIX}_THIRD_PARTY_LOG_LEVEL` controls everything else. When comma-separated `{ENV_PREFIX}_THIRD_PARTY_LOGGERS` set, only matching third-party prefixes use configured level; force others to WARNING+.
- example = `export MYAPP_LOG_LEVEL=DEBUG`, `export MYAPP_THIRD_PARTY_LOG_LEVEL=WARNING`; spotlight -> `export MYAPP_THIRD_PARTY_LOG_LEVEL=INFO`, `export MYAPP_THIRD_PARTY_LOGGERS="httpcore,httpx"`.
- MUST tune levels and filters for noise; missing logs usually indicate misconfiguration or filtering.
- exceptions = none; required deviation -> document rationale and obtain explicit approval.
