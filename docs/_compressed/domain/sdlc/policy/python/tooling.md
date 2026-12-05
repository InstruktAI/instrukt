---
source_sha256: 976559457e32a6e10100bb286e64775042dc5406b92ad5f47f14a09c9f2b9f9d
model: gpt-6.2-sol
---
1.
- MUST invoke Python project tools via `uv run` in uv-managed repos -- project dependency environment, not caller or ambient PATH.
2.
- MUST default to `uv run <tool> ...` unless tool docs or project config require otherwise.
3.
- NEVER invoke bare `pytest`, `mypy`, `pyright`, `ruff` or project scripts from source, hooks, jobs or quality wrappers.
4.
- NEVER default to `sys.executable -m <tool>` for project quality tools -- caller interpreter != project environment.
5.
- MAY documented commands, hooks and Make targets select targets, flags, order; MUST leave tool versions and executable resolution to uv-managed project environment.
6.
- MUST document reason at wrapper site AND relevant project tooling policy before excepting a tool that cannot run via `uv run <tool>`.
- defaults = `uv run pytest ...`, `uv run mypy ...`, `uv run pyright ...`, `uv run ruff ...`.
- scope = Python project tools in uv-managed repos invoked by source, hooks, jobs, Make targets, CI commands, agent instructions.
- MUST reviewers reject new bare tool invocations and new `sys.executable -m <tool>` quality-tool invocations absent documented exception.
- exceptions = none by default.
